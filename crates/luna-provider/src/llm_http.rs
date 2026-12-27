//! 随包推理引擎（`llama-server`，ADR-143）的 HTTP 流式 LLM Provider（TDD-01 §3.2、TDD-03 §3）。
//!
//! 请求打到引擎的 `/v1/chat/completions`（SSE 流），发它认的扩展字段（关思考、要用量、输出
//! 预算）；地址与钥匙每次请求现问（[`LocalEngineSource`]，引擎进程可能刚换了端口）。云端
//! 推理走原生推理面（[`crate::cloud_llm`]），不经这里。
//!
//! **错误分类**（按「用户能不能据此行动」划线）：非 2xx 响应解析上游 JSON 错误体——
//! `404` + "not found" 归 [`JobError::ModelMissing`]（去装或换模型，不可重试）；
//! `429` 归 [`JobError::RateLimited`]（遵从 `Retry-After`）；其余归 [`JobError::Upstream`]
//!（保留上游消息，5xx 可重试）。随包引擎特有的错误形状先经 `local_engine` 归一。

use crate::local_engine::{
    classify_engine_failure, refused_for_memory, LocalEngineSource, LOCAL_LLM_PROVIDER_ID,
    LOCAL_LLM_REALTIME_PROVIDER_ID,
};
use crate::sse::{SseDecoder, SsePayload};
use crate::{HeuristicTokenCounter, TokenCount, TokenCounter};
use async_stream::stream;
use async_trait::async_trait;
use futures::StreamExt;
use luna_core::{
    build_chat_messages, AIProvider, CancelToken, Capability, CapabilitySet, Job, JobError,
    JobEvent, JobEventStream, JobKind, JobOptions, JobOrigin, JobResult, ModelId, OpenAiMessage,
    PartialPayload, ProviderDescriptor, ProviderHealth, ProviderId, ProviderLocation,
    ResultPayload, Timestamp, Timings, Usage, UsageEstimate,
};
use serde_json::Value;
use std::sync::Arc;

/// 从一个 OpenAI 流式 chunk 的 JSON 里取出本次 `delta.content`（无内容返回 `None`）。
#[must_use]
pub fn parse_delta(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    value
        .get("choices")?
        .get(0)?
        .get("delta")?
        .get("content")?
        .as_str()
        .filter(|s| !s.is_empty())
        .map(ToString::to_string)
}

/// 从一个 OpenAI 流式 chunk 里取出对方**自报**的 token 用量（`prompt_tokens` /
/// `completion_tokens`）。没有这个字段返回 `None`。
///
/// # 为什么是「解析自报」而不是「客户端估算」
///
/// [`luna_core::Usage`] 的字段是 `Option`，**`None` 本身就表示「不知道」**。用一个按
/// 字符数猜出来的数字填上，是把未知伪装成已知——而它会和本机档那些**实测**值
/// （随包引擎流末自报的用量）落进「活动 · 用量」的同一列，从此没人分得清
/// 哪个数字可以拿去对账。这正是用量计量里最常见的一类事故：表上一个数、账单上另一个数，
/// 而没有任何地方记录过它们的来源不同。
///
/// 故本函数只取对方给的真实数字。**不发 `stream_options.include_usage` 去索要**：
/// 那是标准字段没错，但对面是用户自填的任意 OpenAI 兼容服务，多一个字段就多一种
/// 400 的可能——为一个用量数字去赌用户的翻译能不能用，不划算。对方肯给就记，不给就
/// 如实留空。
#[must_use]
pub fn parse_openai_usage(json: &str) -> Option<(Option<u32>, Option<u32>)> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    let usage = value.get("usage")?;
    let tokens_in = count_field(usage, "prompt_tokens");
    let tokens_out = count_field(usage, "completion_tokens");
    (tokens_in.is_some() || tokens_out.is_some()).then_some((tokens_in, tokens_out))
}

/// 随包引擎流里一帧除正文 / 用量之外的事实。
#[derive(Debug, Clone, PartialEq, Eq)]
enum EngineFrame {
    /// 流中错误帧（原样交给错误分类）。
    Error(String),
    /// 带 `finish_reason` 的收尾帧；`truncated` = 输出预算触顶（`length`）。
    Finished { truncated: bool },
    /// 其余。
    Other,
}

fn parse_engine_frame(json: &str) -> EngineFrame {
    let Ok(value) = serde_json::from_str::<Value>(json) else {
        return EngineFrame::Other;
    };
    if value.get("error").is_some() {
        return EngineFrame::Error(json.to_owned());
    }
    match value
        .get("choices")
        .and_then(|c| c.get(0))
        .and_then(|c| c.get("finish_reason"))
        .and_then(Value::as_str)
    {
        Some(reason) => EngineFrame::Finished {
            truncated: reason == "length",
        },
        None => EngineFrame::Other,
    }
}

/// 取一个非负整数计数字段；缺失、类型不符或溢出 `u32` 一律当作"没有"。
///
/// 宁可报 `None` 也不截断：一个被 `as u32` 截断的用量数字比没有数字更糟——它看起来
/// 是真的，却在对账时对不上，而且没有任何地方会因此报错。
fn count_field(value: &Value, key: &str) -> Option<u32> {
    u32::try_from(value.get(key)?.as_u64()?).ok()
}

/// 翻译与打标签没另给温度时用 0：引擎默认的随机采样（0.7–0.8）让同一句每次译法不同，
/// 本机模型评测里意思错的句数也随之忽多忽少（ADR-193 ④，2026-12-17）。整理知识库的判断
/// （归入主题、体检、记忆去重）同理：同一份材料每次判得不一样，用户就没法信这个结论。
fn with_task_temperature(job: &Job) -> JobOptions {
    let mut options = job.options.clone();
    if matches!(
        job.kind,
        JobKind::Translate { .. } | JobKind::ExtractTags { .. }
    ) || matches!(job.origin, JobOrigin::Ingest | JobOrigin::Checkup)
    {
        options.temperature.get_or_insert(0.0);
    }
    options
}

#[must_use]
fn build_request_body(
    config: &LlmHttpConfig,
    messages: &[OpenAiMessage],
    options: &JobOptions,
) -> Value {
    // 上下文窗**不能**逐请求给：它在引擎加载时由内存预检定下（preset `ctx-size`），超窗即被
    // 如实拒绝。
    {
        {
            let mut body = serde_json::json!({
                "model": config.model,
                "messages": messages,
                "stream": true,
                "stream_options": { "include_usage": true },
                // Qwen3 / 3.5 的模板默认先想后答：不关的话正文为空、全进 `reasoning_content`
                // （P3 预探实测：0.8B 吐了一句 "Okay," 就因预算耗尽收尾）。不认这个参数的
                // 模板会忽略它。
                "chat_template_kwargs": { "enable_thinking": false },
            });
            if let Some(budget) = options.output_budget {
                body["max_tokens"] = budget.into();
            }
            if let Some(temperature) = options.temperature {
                body["temperature"] = temperature.into();
            }
            body
        }
    }
}

/// 引擎的流式对话端点 URL（`base` 已含 `/v1`）。
#[must_use]
fn endpoint_url(base: &str) -> String {
    format!("{}/chat/completions", base.trim_end_matches('/'))
}

/// 从上游错误体提取人类可读消息（兼容两种形态：OpenAI `{"error":{"message":..}}` 与
/// 裸字符串 `{"error":"..."}`）；解析失败回退截断原文。
#[must_use]
fn upstream_error_message(body: &str) -> String {
    let parsed = serde_json::from_str::<Value>(body).ok().and_then(|value| {
        let err = value.get("error")?;
        err.as_str()
            .map(ToString::to_string)
            .or_else(|| err.get("message")?.as_str().map(ToString::to_string))
    });
    let mut message = parsed.unwrap_or_else(|| body.to_string());
    message.truncate(500);
    message
}

/// 把随包引擎的非 2xx 响应归类为结构化错误。
///
/// 分类的意义在于**用户能不能据此行动**：
/// - `404` + "not found" → 模型未安装（去装或换模型，不可重试）；
/// - `429` → 限流（带 `Retry-After` 时按它退避）；
/// - 其余保留上游消息（5xx 可重试）。
///
/// 本通道只连随包引擎（ADR-155）：钥匙是进程内生成的，没有用户凭据会被拒，也没有额度
/// 可言——401/402 不在这里分类，落到 `Upstream` 如实上报。
#[must_use]
#[cfg(test)]
fn classify_http_failure(provider: &ProviderId, model: &str, status: u16, body: &str) -> JobError {
    classify_http_failure_with_retry(provider, model, status, body, None)
}

fn classify_http_failure_with_retry(
    provider: &ProviderId,
    model: &str,
    status: u16,
    body: &str,
    retry_after_secs: Option<u64>,
) -> JobError {
    let message = upstream_error_message(body);
    if status == 404 && message.contains("not found") {
        return JobError::ModelMissing {
            model: ModelId::from(model),
            hint: format!("模型 {model} 未安装：请到「设置 › AI」下载，或换一个模型"),
        };
    }
    if status == 429 {
        return JobError::RateLimited {
            provider: provider.clone(),
            retry_after_secs,
        };
    }
    JobError::Upstream {
        provider: provider.clone(),
        code: Some(status.to_string()),
        message,
    }
}

/// RFC 9110 `Retry-After` → 从现在起至少等待多少秒。
///
/// 两种合法 wire 形状都接受：整数秒与 HTTP-date。日期已过时归 0；非法值如实归 `None`，
/// 由调用方的既有退避策略兜底，不编一个等待时长。
fn retry_after_secs_at(
    headers: &reqwest::header::HeaderMap,
    now: std::time::SystemTime,
) -> Option<u64> {
    let raw = headers
        .get(reqwest::header::RETRY_AFTER)?
        .to_str()
        .ok()?
        .trim();
    if let Ok(seconds) = raw.parse::<u64>() {
        return Some(seconds);
    }
    let at = httpdate::parse_http_date(raw).ok()?;
    Some(at.duration_since(now).unwrap_or_default().as_secs())
}

pub(crate) fn retry_after_secs(headers: &reqwest::header::HeaderMap) -> Option<u64> {
    retry_after_secs_at(headers, std::time::SystemTime::now())
}

/// LLM HTTP Provider 配置。
#[derive(Clone)]
pub struct LlmHttpConfig {
    /// 稳定 id（默认档 / 实时档各一）。
    pub provider_id: ProviderId,
    /// 展示名。
    pub display_name: String,
    /// 随包引擎（地址与钥匙每次请求现问）。
    pub engine: Arc<dyn LocalEngineSource>,
    /// preset 节名 = 目录条目 id。
    pub model: String,
    /// 仅接受任务显式定向；实时档为 true，默认档为 false。
    pub explicit_only: bool,
}

/// 引擎此刻的 `(基址含 /v1, 钥匙)`；没起、正在起、熔断时为 `None`（= 此刻连不上）。
/// 对话与嵌入共用这一处。
#[must_use]
pub fn engine_base(source: &dyn LocalEngineSource) -> Option<(String, String)> {
    source.endpoint().map(|e| {
        (
            format!("{}/v1", e.base_url.trim_end_matches('/')),
            e.api_key,
        )
    })
}

impl LlmHttpConfig {
    /// 随包推理引擎**默认 / 质量档**（ADR-143）。`model` 是 preset 节名（目录条目 id）。
    #[must_use]
    pub fn local_engine(source: Arc<dyn LocalEngineSource>, model: impl Into<String>) -> Self {
        Self::local_engine_with_id(LOCAL_LLM_PROVIDER_ID, source, model)
    }

    /// 随包推理引擎**实时档**：只承接实时字幕 / 录音翻译等翻译的显式定向。
    #[must_use]
    pub fn local_engine_realtime(
        source: Arc<dyn LocalEngineSource>,
        model: impl Into<String>,
    ) -> Self {
        Self::local_engine_with_id(LOCAL_LLM_REALTIME_PROVIDER_ID, source, model)
    }

    /// 随包推理引擎里任务表给某类任务限定的那个模型（ADR-193 ③）。
    #[must_use]
    pub fn local_engine_for_task(
        task: luna_core::ComputeTask,
        source: Arc<dyn LocalEngineSource>,
        model: impl Into<String>,
    ) -> Self {
        Self::local_engine_with_id(
            crate::local_engine::local_task_provider_id(task).as_str(),
            source,
            model,
        )
    }

    fn local_engine_with_id(
        id: &str,
        source: Arc<dyn LocalEngineSource>,
        model: impl Into<String>,
    ) -> Self {
        Self {
            provider_id: ProviderId::from(id),
            display_name: "本机推理引擎".into(),
            engine: source,
            model: model.into(),
            explicit_only: id != LOCAL_LLM_PROVIDER_ID,
        }
    }
}

/// OpenAI 兼容 LLM Provider（流式）。
pub struct LlmHttpProvider {
    config: LlmHttpConfig,
    client: reqwest::Client,
    /// 失败计数熔断（TDD-01 §3.1）。`Arc` 是因为 `execute` 把它移进返回的流里。
    breaker: std::sync::Arc<crate::breaker::Breaker>,
}

/// 连接建立超时：引擎失联应尽快归 `ProviderUnavailable`（读超时不设——流式长生成合法）。
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

impl LlmHttpProvider {
    /// 用配置构造。
    #[must_use]
    pub fn new(config: LlmHttpConfig) -> Self {
        Self {
            config,
            breaker: std::sync::Arc::new(crate::breaker::Breaker::new()),
            client: reqwest::Client::builder()
                .connect_timeout(CONNECT_TIMEOUT)
                .build()
                .expect("reqwest client 构造失败（TLS 后端初始化异常）"),
        }
    }
}

impl TokenCounter for LlmHttpProvider {
    fn count_chat_tokens(&self, messages: &[luna_core::ChatMessage]) -> TokenCount {
        // Phase 5 MVP：未登记 tokenizer 的模型走保守启发式；精确 tokenizer 后续替换同一接缝。
        HeuristicTokenCounter::new().count_chat_tokens(messages)
    }
}

fn net_err(provider: &ProviderId, e: &reqwest::Error) -> JobError {
    if e.is_timeout() {
        JobError::Timeout
    } else if e.is_connect() {
        JobError::ProviderUnavailable {
            provider: provider.clone(),
        }
    } else {
        JobError::Upstream {
            provider: provider.clone(),
            code: e.status().map(|s| s.as_u16().to_string()),
            message: e.to_string(),
        }
    }
}

#[async_trait]
impl AIProvider for LlmHttpProvider {
    fn id(&self) -> ProviderId {
        self.config.provider_id.clone()
    }

    fn descriptor(&self) -> ProviderDescriptor {
        ProviderDescriptor {
            id: self.config.provider_id.clone(),
            display_name: self.config.display_name.clone(),
            model: Some(self.config.model.clone()),
            location: ProviderLocation::LocalService,
            license_summary: None,
        }
    }

    fn capabilities(&self) -> CapabilitySet {
        CapabilitySet {
            capabilities: [
                Capability::Translate,
                Capability::Refine,
                Capability::Summarize,
                Capability::Chat,
                Capability::Custom,
            ]
            .into_iter()
            .collect(),
            streaming: true,
            location: ProviderLocation::LocalService,
            explicit_only: self.config.explicit_only,
        }
    }

    async fn health(&self) -> ProviderHealth {
        // **不主动探活**——那对云端点意味着一次自发的云网络行为，会当场推翻 ADR-037 的
        // 运行期不变量，且没有任何用户动作能解释那次请求。可用性由真实请求暴露，连不上
        // 累计到阈值才拒绝派活（`breaker` 顶注写明了「什么算失败」的边界）。
        self.breaker.health()
    }

    async fn execute(&self, job: Job, cancel: CancelToken) -> JobEventStream {
        let client = self.client.clone();
        let config = self.config.clone();
        let breaker = std::sync::Arc::clone(&self.breaker);
        let job_id = job.id;
        // 提示词目录是进程级产品配置（`luna_core::prompt::registry`）：本机这一档没有把版本
        // 上报到任何账本的去处（对面不是我们的服务端），故只取消息。
        let messages = build_chat_messages(luna_core::prompt::registry(), &job).messages;
        let options = with_task_temperature(&job);

        Box::pin(stream! {
            yield JobEvent::Started;

            // 熔断打开时**不再去连**——这就是熔断存在的意义，也是它今天唯一的消费者。
            //
            // 端点挂掉时，此前每一次翻译 / 对话都要各等一次连接超时（5 s）才失败；现在连续
            // 三次连不上之后的一个退避周期内立即失败。给用户的结论与真实不可达完全一致
            // （端点确实连不上），修复动作也一致，故**不为「还有 N 秒自动重试」改 wire**：
            // 那是内部退避细节，用户重试一次即可，不值得动一个跨前后端的错误契约。
            if !breaker.health().is_ready() {
                yield JobEvent::Failed(JobError::ProviderUnavailable {
                    provider: config.provider_id.clone(),
                });
                return;
            }

            if messages.is_empty() {
                yield JobEvent::Failed(JobError::InvalidInput(
                    "LLM provider 不支持该 Job 类型".to_string(),
                ));
                return;
            }

            // 先问收不收：唯一的模型被拒时引擎根本没在跑，先取地址会把它说成「连不上」。
            if !config.engine.admit(&config.model).await {
                yield JobEvent::Failed(refused_for_memory(&config.model));
                return;
            }
            // 随包引擎没就绪（没起、正在起、熔断）= 此刻连不上；不计入熔断——这一刻
            // 根本没有发出任何字节，引擎自己的监管层已在处理它。
            let Some((base, api_key)) = engine_base(config.engine.as_ref()) else {
                yield JobEvent::Failed(JobError::ProviderUnavailable {
                    provider: config.provider_id.clone(),
                });
                return;
            };
            // 请求在途期间计一个，引擎据此不在这时卸模型。
            let _hold = config.engine.hold();
            let url = endpoint_url(&base);
            let body = build_request_body(&config, &messages, &options);
            let request = client.post(&url).json(&body).bearer_auth(&api_key);
            let response = match request.send().await {
                Ok(r) => {
                    // 抵达了端点——哪怕它随后返回 4xx/5xx，端点本身是活的。
                    breaker.record_reachable();
                    r
                }
                Err(e) => {
                    let failure = net_err(&config.provider_id, &e);
                    // 只有「没能抵达」才计入熔断：额度用尽 / 未登录 / 模型不存在都走
                    // `classify_http_failure`，那些恰恰证明端点是活的，且各自有用户必须
                    // 知道且能处理的动作——计入熔断会让他修好之后还得莫名再等一个退避周期。
                    if matches!(failure, JobError::Timeout | JobError::ProviderUnavailable { .. }) {
                        breaker.record_unreachable();
                    } else {
                        breaker.record_reachable();
                    }
                    yield JobEvent::Failed(failure);
                    return;
                }
            };

            if !response.status().is_success() {
                let status = response.status().as_u16();
                let retry_after = retry_after_secs(response.headers());
                let body = response.text().await.unwrap_or_default();
                let engine_failure =
                    classify_engine_failure(&config.provider_id, &config.model, status, &body);
                yield JobEvent::Failed(engine_failure.unwrap_or_else(|| {
                    classify_http_failure_with_retry(
                        &config.provider_id,
                        &config.model,
                        status,
                        &body,
                        retry_after,
                    )
                }));
                return;
            }

            let mut sse = SseDecoder::new();
            let mut accumulated = String::new();
            // 用量：只记**对方自报的实测值**（OpenAI 兼容流的 `usage` 帧；随包引擎靠
            // `stream_options.include_usage` 必给）。对方不给就留空——`Option` 本就表示「不知道」，
            // 而按字符数猜一个填进去会和实测值混在同一列里，从此分不清哪个能拿去对账。
            // 客户端估算已在评估后否决，理由见 `parse_openai_usage` 与 TDD-14 §3 修订注。
            let mut usage = Usage::default();
            // 只有随包引擎这一档如实给出 `finish_reason`：`length` = 输出预算触顶。
            let mut output_truncated = None;
            let mut bytes = response.bytes_stream();

            'outer: loop {
                if cancel.is_cancelled() {
                    yield JobEvent::Cancelled;
                    return;
                }
                let chunk = tokio::select! {
                    chunk = bytes.next() => chunk,
                    () = tokio::time::sleep(std::time::Duration::from_millis(50)) => continue,
                };
                let Some(chunk) = chunk else {
                    break;
                };
                let chunk = match chunk {
                    Ok(c) => c,
                    Err(e) => {
                        yield JobEvent::Failed(net_err(&config.provider_id, &e));
                        return;
                    }
                };
                {
                    {
                        for payload in sse.push(&chunk) {
                            match payload {
                                SsePayload::Done => break 'outer,
                                // OpenAI 兼容流一律匿名 `data:`，故不看事件名。
                                SsePayload::Data { json, .. } => {
                                    {
                                        match parse_engine_frame(&json) {
                                            EngineFrame::Error(failure) => {
                                                yield JobEvent::Failed(
                                                    classify_engine_failure(
                                                        &config.provider_id,
                                                        &config.model,
                                                        500,
                                                        &failure,
                                                    )
                                                    .unwrap_or_else(|| JobError::Upstream {
                                                        provider: config.provider_id.clone(),
                                                        code: None,
                                                        message: upstream_error_message(&failure),
                                                    }),
                                                );
                                                return;
                                            }
                                            // 给了 `max_tokens` 时触顶的是调用方的额度；没给时
                                            // 是引擎加载窗用完了——那只能换模型或缩短输入。
                                            EngineFrame::Finished { truncated: true } => {
                                                output_truncated = Some(if options.output_budget.is_some() {
                                                    luna_core::TruncatedBy::Caller
                                                } else {
                                                    luna_core::TruncatedBy::Upstream
                                                });
                                            }
                                            EngineFrame::Finished { truncated: false } => {}
                                            EngineFrame::Other => {}
                                        }
                                    }
                                    // 用量帧与内容帧不互斥：带 `usage` 的那一帧通常
                                    // `choices` 为空，但没有哪条规矩禁止两者同帧，故都试。
                                    if let Some((tokens_in, tokens_out)) = parse_openai_usage(&json) {
                                        usage = Usage { tokens_in, tokens_out, ..Usage::default() };
                                    }
                                    if let Some(token) = parse_delta(&json) {
                                        accumulated.push_str(&token);
                                        yield JobEvent::Partial(PartialPayload::Token(token));
                                    }
                                }
                            }
                        }
                    }
                }
            }

            yield JobEvent::Finished(JobResult {
                job_id,
                provider_id: config.provider_id.clone(),
                model_id: Some(ModelId::from(config.model.as_str())),
                payload: ResultPayload::Text(accumulated),
                usage,
                timings: Timings::default(),
                output_truncated,
                finished_at: Timestamp::ZERO,
            });
        })
    }

    fn estimate(&self, _job: &Job) -> Option<UsageEstimate> {
        None // Phase 2：费用估算接 TokenCounter + 定价表后实现
    }
}

#[cfg(test)]
mod tests {

    /// 熔断打开时**必须短路**——不短路等于这个熔断器不存在。
    ///
    /// 端点挂掉时，此前每一次翻译 / 对话都各等一次连接超时（5 s）；这条钉住的是「连续
    /// 三次连不上之后立即失败」。用一个必然连不上的地址走真实路径，前三次各等一次超时，
    /// 第四次必须**立刻**回来。
    #[tokio::test]
    async fn an_open_breaker_fails_fast_instead_of_dialing_again() {
        use luna_core::CancelToken;

        // 本机回环 + 无人监听的端口：内核立刻回 ECONNREFUSED。刻意不用 TEST-NET 那类
        // 黑洞地址——那会让这条用例真的等满三次连接超时（实测 16 s），把一条本该毫秒级的
        // 断言变成 CI 里最慢的那个。
        let provider = LlmHttpProvider::new(LlmHttpConfig::local_engine(
            Arc::new(FixedEngine("http://127.0.0.1:1")),
            "m",
        ));
        // 用 Translate 而不是空 Chat：空消息会在发请求**之前**被判 InvalidInput，
        // 那样这条用例根本走不到网络，熔断自然不会动——一条永远绿的假断言。
        let job = || {
            Job::new(
                JobKind::Translate {
                    text: TextRef::Inline("hello".into()),
                    source: None,
                    target: Lang::from("zh"),
                    instruction: None,
                    template: None,
                },
                JobOrigin::PopupTranslate,
            )
        };

        for _ in 0..3 {
            let mut stream = provider.execute(job(), CancelToken::new()).await;
            while stream.next().await.is_some() {}
        }
        assert!(
            !provider.health().await.is_ready(),
            "三次连不上之后应已熔断"
        );

        let started = std::time::Instant::now();
        let mut stream = provider.execute(job(), CancelToken::new()).await;
        let mut failed = false;
        while let Some(event) = stream.next().await {
            if matches!(
                event,
                JobEvent::Failed(JobError::ProviderUnavailable { .. })
            ) {
                failed = true;
            }
        }
        assert!(failed, "熔断态下应以 ProviderUnavailable 收场");
        assert!(
            started.elapsed() < CONNECT_TIMEOUT,
            "熔断打开后仍在拨号——用户每次都白等一次连接超时"
        );
    }

    /// **只有「没能抵达端点」才计入熔断**。
    ///
    /// 引擎明确回答了的那些——限流、模型不存在、上游 5xx——统统证明端点
    /// 是活的，且各自有用户必须知道且能处理的动作。把它们计入熔断的后果是：用户加完额度
    /// 回来，还要莫名再等一个退避周期，而这段时间里他得到的错误是「服务不可用」，
    /// 指向一个完全错误的修复方向。
    #[test]
    fn only_unreachability_counts_toward_the_breaker() {
        let provider = ProviderId::from(LOCAL_LLM_PROVIDER_ID);
        // 端点答复了（HTTP 层面成功抵达）的三种失败，都不该被当成不可达。
        for failure in [
            classify_http_failure(&provider, "m", 429, "busy"),
            classify_http_failure(&provider, "m", 404, "model not found"),
            classify_http_failure(&provider, "m", 500, "upstream boom"),
        ] {
            assert!(
                !matches!(
                    failure,
                    JobError::Timeout | JobError::ProviderUnavailable { .. }
                ),
                "{failure:?} 会被计入熔断——端点其实是活的，用户修好后还得再等一个退避周期"
            );
        }
    }

    use super::*;

    use luna_core::{JobOrigin, Lang, TextRef};

    fn user(content: &str) -> OpenAiMessage {
        OpenAiMessage {
            role: "user".into(),
            content: content.into(),
        }
    }

    #[test]
    fn parse_delta_extracts_content() {
        let chunk = r#"{"choices":[{"delta":{"content":"你好"}}]}"#;
        assert_eq!(parse_delta(chunk), Some("你好".to_string()));
    }

    #[test]
    fn parse_delta_handles_role_only_and_empty() {
        assert_eq!(
            parse_delta(r#"{"choices":[{"delta":{"role":"assistant"}}]}"#),
            None
        );
        assert_eq!(
            parse_delta(r#"{"choices":[{"delta":{"content":""}}]}"#),
            None
        );
        assert_eq!(parse_delta("not json"), None);
    }

    #[test]
    fn parse_delta_ignores_reasoning_tokens() {
        assert_eq!(
            parse_delta(r#"{"choices":[{"delta":{"reasoning":"hidden thoughts"}}]}"#),
            None
        );
    }

    struct NoEngine;

    impl LocalEngineSource for NoEngine {
        fn endpoint(&self) -> Option<crate::LocalEngineEndpoint> {
            None
        }
    }

    /// 就绪在一个固定地址上的「引擎」（打到本机假服务 / 无人监听的端口）。
    struct FixedEngine(&'static str);

    impl LocalEngineSource for FixedEngine {
        fn endpoint(&self) -> Option<crate::LocalEngineEndpoint> {
            Some(crate::LocalEngineEndpoint {
                base_url: self.0.to_owned(),
                api_key: "test-key".to_owned(),
            })
        }
    }

    #[test]
    fn local_engine_body_disables_thinking_and_asks_for_usage() {
        // Qwen3 / 3.5 模板默认先想后答：不关思考则正文为空、全进 `reasoning_content`。
        let config = LlmHttpConfig::local_engine(Arc::new(NoEngine), "chat");
        let body = build_request_body(&config, &[user("你好")], &JobOptions::default());
        assert_eq!(body["model"], "chat");
        assert_eq!(body["stream"], true);
        assert_eq!(body["chat_template_kwargs"]["enable_thinking"], false);
        assert_eq!(body["stream_options"]["include_usage"], true);
        // 未要求预算时不下发 max_tokens：其余任务沿用模型默认，不擅自改变既有行为。
        assert!(body.get("max_tokens").is_none());
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn translation_tagging_and_curation_default_to_temperature_zero() {
        let job = |kind| Job::new(kind, luna_core::JobOrigin::SecondPass);
        let translate = job(JobKind::Translate {
            text: luna_core::TextRef::Inline("你好".into()),
            source: None,
            target: luna_core::Lang::from("en"),
            instruction: None,
            template: None,
        });
        assert_eq!(with_task_temperature(&translate).temperature, Some(0.0));
        let mut warm = translate.clone();
        warm.options.temperature = Some(0.5);
        assert_eq!(with_task_temperature(&warm).temperature, Some(0.5));
        let chat = job(JobKind::Summarize {
            text: luna_core::TextRef::Inline("长文".into()),
            style: luna_core::SummaryStyle::Bullets,
            instruction: None,
        });
        assert_eq!(with_task_temperature(&chat).temperature, None);
        for origin in [JobOrigin::Ingest, JobOrigin::Checkup] {
            let curation = Job::new(chat.kind.clone(), origin);
            assert_eq!(with_task_temperature(&curation).temperature, Some(0.0));
        }
    }

    #[test]
    fn output_budget_and_temperature_go_to_the_local_engine() {
        let options = JobOptions {
            temperature: Some(0.5),
            output_budget: Some(4_096),
            ..JobOptions::default()
        };
        let local = LlmHttpConfig::local_engine(Arc::new(NoEngine), "chat");
        let body = build_request_body(&local, &[user("长文")], &options);
        assert_eq!(body["max_tokens"], 4_096);
        assert_eq!(body["temperature"], 0.5);
    }

    /// OpenAI 兼容流自报的 `usage` 要取到；没有这个字段则如实为 `None`。
    ///
    /// **`None` 与 `Some((None, None))` 是两件事**：前者是"这一帧没有用量信息"（绝大多数
    /// 内容帧），后者是"有 usage 对象但里面没有能用的数字"。若把前者也当成后者，
    /// 每一个内容帧都会把已经收到的用量**覆盖成空**——那比一开始就不解析更糟。
    #[test]
    fn openai_usage_is_read_when_volunteered() {
        assert_eq!(
            parse_openai_usage(
                r#"{"choices":[],"usage":{"prompt_tokens":31,"completion_tokens":7,"total_tokens":38}}"#
            ),
            Some((Some(31), Some(7)))
        );
        // 普通内容帧没有 usage —— 必须是 None，不能是 Some((None, None))。
        assert_eq!(
            parse_openai_usage(r#"{"choices":[{"delta":{"content":"hi"}}]}"#),
            None
        );
        // 有 usage 对象但数字不可用（类型不符 / 溢出）：同样不产出，避免覆盖已收到的值。
        assert_eq!(
            parse_openai_usage(r#"{"usage":{"prompt_tokens":"31","completion_tokens":null}}"#),
            None
        );
        assert_eq!(parse_openai_usage("not json"), None);
    }

    /// 缺字段 / 类型不符 / 超出 `u32` 一律如实报「没有」，**绝不补一个编出来的数字**。
    ///
    /// 尤其是溢出：`as u32` 截断出来的用量看起来是真的，却在对账时对不上，
    /// 而且没有任何地方会因此报错——比直接留空糟得多。
    #[test]
    fn malformed_counts_report_absent_rather_than_guessing() {
        let cases = [
            r#"{"usage":{"prompt_tokens":"12","completion_tokens":null}}"#,
            r#"{"usage":{"prompt_tokens":-1,"completion_tokens":4294967296}}"#,
            r#"{"usage":{}}"#,
        ];
        for json in cases {
            assert_eq!(parse_openai_usage(json), None, "{json}");
        }
        // 一边可用、一边溢出：可用的那边照取，溢出的那边如实为 None。
        assert_eq!(
            parse_openai_usage(r#"{"usage":{"prompt_tokens":3,"completion_tokens":4294967296}}"#),
            Some((Some(3), None))
        );
    }

    #[test]
    fn missing_model_404_maps_to_model_missing_not_upstream() {
        // 裸字符串错误体。
        let err = classify_http_failure(
            &ProviderId::from(LOCAL_LLM_PROVIDER_ID),
            "qwen2.5:3b",
            404,
            r#"{"error":"model 'qwen2.5:3b' not found"}"#,
        );
        assert_eq!(err.code(), "MODEL_MISSING");
        assert!(!err.is_retriable());

        // OpenAI 兼容错误体（同为 404 not found）。
        let err = classify_http_failure(
            &ProviderId::from(LOCAL_LLM_PROVIDER_ID),
            "qwen2.5:3b",
            404,
            r#"{"error":{"message":"model 'qwen2.5:3b' not found","type":"not_found_error"}}"#,
        );
        assert_eq!(err.code(), "MODEL_MISSING");
    }

    #[test]
    fn rate_limit_is_distinct_and_other_failures_keep_the_parsed_message() {
        let err = classify_http_failure(
            &ProviderId::from(LOCAL_LLM_PROVIDER_ID),
            "m",
            429,
            r#"{"error":{"message":"rate limited"}}"#,
        );
        assert!(matches!(err, JobError::RateLimited { .. }));

        // 非 JSON 错误体回退原文（截断）。
        let err = classify_http_failure(&ProviderId::from(LOCAL_LLM_PROVIDER_ID), "m", 500, "boom");
        match err {
            JobError::Upstream { message, .. } => assert_eq!(message, "boom"),
            other => panic!("应为 Upstream，得到 {other:?}"),
        }
    }
}

#[cfg(test)]
mod rate_limit_tests {
    use super::*;

    fn provider() -> ProviderId {
        ProviderId::from(LOCAL_LLM_PROVIDER_ID)
    }

    /// 429 是可重试的限流，与其余上游错误分开。
    #[test]
    fn plain_429_is_a_distinct_retryable_rate_limit() {
        let err = classify_http_failure(&provider(), "m", 429, r#"{"error":"rate limited"}"#);
        assert!(
            matches!(err, JobError::RateLimited { .. }),
            "429 必须归 RateLimited：{err:?}"
        );
    }

    #[test]
    fn retry_after_accepts_seconds_and_http_date() {
        use reqwest::header::{HeaderMap, HeaderValue, RETRY_AFTER};
        use std::time::{Duration, SystemTime};

        let now = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let mut headers = HeaderMap::new();
        headers.insert(RETRY_AFTER, HeaderValue::from_static("7"));
        assert_eq!(retry_after_secs_at(&headers, now), Some(7));

        let later = now + Duration::from_secs(11);
        headers.insert(
            RETRY_AFTER,
            HeaderValue::from_str(&httpdate::fmt_http_date(later)).unwrap(),
        );
        assert_eq!(retry_after_secs_at(&headers, now), Some(11));

        headers.insert(RETRY_AFTER, HeaderValue::from_static("soon"));
        assert_eq!(retry_after_secs_at(&headers, now), None);
    }
}
