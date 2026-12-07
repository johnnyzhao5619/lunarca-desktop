//! 云端 Speak Provider（语音克隆，ADR-180、TDD-18 §3.2 / §6.3）。
//!
//! ```text
//! GET /inference/v1/speak/stream?voice=…&purpose=preview|twin|assistant   （Upgrade: websocket，Bearer 走请求头）
//!   下行状态：{"state":"preparing"|"ready"|"reconnecting"|"capacity_full", …}
//!   上行：{"speak":{"action_id","utterance_id","segment_no","text","final"}} / {"cancel":{"utterance_id"}}
//!   下行：二进制帧 = 当前在途句的 PCM（s16le 24 kHz 单声道）
//!         {"done":{"utterance_id","characters"}} / {"cancelled":{"utterance_id"}} / {"error":"code","utterance_id"?}
//! ```
//!
//! 实现 [`luna_core::StreamingSpeech`]：编排层先登记拿句柄、再提交 [`JobKind::Speak`]，会话期间经
//! 句柄发「说一段 / 取消一句」、收状态与 PCM。音频不进 `JobEvent`、不经前端（ADR-003、ADR-011）。
//!
//! # 定死的几条
//!
//! 1. **`location: Cloud`，且是 `Capability::Speak` 唯一的宣告者**：客户端没有本机合成，没有兜底腿。
//! 2. **每一次外发都问闸**（[`OutboundGate`]）：握手、每段正文、取消都问；严格本地中途打开即断流。
//! 3. **在途一句断线即判失败、不重发**：首个音频字节之后的重发会说两遍，而服务端已按「已送即计」
//!    计了这一段（TDD-18 §3.6）。只有空闲时的断线才静默重连。
//! 4. **不在途时到达的 PCM 一律丢弃**：取消之后、收到 `cancelled` / `done` 之前到达的二进制帧属于旧句，
//!    编排层按代次再丢一遍；这里先丢掉明确不属于任何在途句的帧。
//! 5. 凭据走请求头不进查询串；正文、PCM 与服务端原文都不进日志。

use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_stream::stream;
use async_trait::async_trait;
use futures::{SinkExt, StreamExt};
use luna_core::{
    AIProvider, CancelToken, Capability, CapabilitySet, Job, JobError, JobEvent, JobEventStream,
    JobKind, JobResult, OutboundGate, ProviderDescriptor, ProviderHealth, ProviderId,
    ProviderLocation, ResultPayload, SpeakErrorCode, SpeakPurpose, SpeakSessionState, SpeakSpeed,
    SpeechCommand, SpeechEvent, SpeechRegistration, StreamId, StreamRegistry, StreamingSpeech,
    Timestamp, Timings, Usage, UsageEstimate,
};
use tokio_tungstenite::tungstenite::Message;

use crate::asr_remote::BearerSource;

/// 本 Provider 的稳定 id。
pub const CLOUD_SPEAK_PROVIDER_ID: &str = "cloud-speak";

/// 空闲断线后静默重连的次数上限（超过即判会话失败，交给编排层提示）。
const MAX_IDLE_RECONNECTS: u32 = 3;

/// 静默重连之间的退避。
const RECONNECT_BACKOFF: Duration = Duration::from_millis(300);

/// 握手被限流时按 `Retry-After` 退避的上限：测试页的会话在等，等太久不如直接告诉用户繁忙。
const MAX_RATE_LIMIT_WAIT: Duration = Duration::from_secs(5);

/// 握手被拒（401）后允许连续换枚凭据的次数（同实时转写的有界刷新）。
const MAX_REAUTH: u32 = 2;

/// 在途一句等不到任何回音的上限（默认值）。服务端对「等值重发一个已结算的段」不回任何帧，
/// 客户端不能一直等：过了这个时长按这一句超时失败（TDD-18 §3.2 段去重）。
///
/// > 假设：10 秒（理由：远长于正常的首音时延与句尾间隔，只兜「再也不会有回音」的那一种）。
pub const DEFAULT_UTTERANCE_TIMEOUT: Duration = Duration::from_secs(10);

/// 取消令牌与命令通道的轮询间隔。
const POLL: Duration = Duration::from_millis(20);

/// 配置。
pub struct CloudSpeakConfig {
    /// Lunarca 服务端基址。
    pub api_base: String,
    /// 设备令牌来源（只认设备令牌：API Key 会被服务端回 `key_scope`）。
    pub bearer: Arc<dyn BearerSource>,
    /// 外发闸。
    pub gate: Arc<dyn OutboundGate>,
    /// 在途一句等不到回音的上限（一般取 [`DEFAULT_UTTERANCE_TIMEOUT`]）。
    pub utterance_timeout: Duration,
}

struct SpeechEntry {
    command_rx: std::sync::mpsc::Receiver<SpeechCommand>,
    event_tx: std::sync::mpsc::Sender<SpeechEvent>,
}

/// 云端 Speak Provider。
pub struct CloudSpeakProvider {
    config: CloudSpeakConfig,
    registry: StreamRegistry<SpeechEntry>,
}

impl CloudSpeakProvider {
    /// 构造。
    #[must_use]
    pub fn new(config: CloudSpeakConfig) -> Self {
        Self {
            config,
            registry: StreamRegistry::new(),
        }
    }

    /// 连的是哪台服务器（装配据此判断能不能沿用这个实例）。
    #[must_use]
    pub fn api_base(&self) -> &str {
        &self.config.api_base
    }
}

impl StreamingSpeech for CloudSpeakProvider {
    fn register_speech(&self, id: StreamId) -> SpeechRegistration {
        let (command_tx, command_rx) = std::sync::mpsc::channel();
        let (event_tx, event_rx) = std::sync::mpsc::channel();
        let release = self.registry.register(
            id,
            SpeechEntry {
                command_rx,
                event_tx,
            },
        );
        SpeechRegistration {
            command_tx,
            event_rx,
            release,
        }
    }
}

/// 下行文本帧的意思（纯解析，便于逐形状测试）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Downlink {
    State(SpeakSessionState),
    Done {
        utterance_id: String,
        characters: u32,
    },
    Cancelled {
        utterance_id: String,
    },
    Error {
        code: SpeakErrorCode,
        utterance_id: Option<String>,
    },
    /// 认不出的帧：忽略（服务端可以在同版本内多发说明性字段）。
    Unknown,
}

pub(crate) fn parse_downlink(text: &str) -> Downlink {
    let Ok(value) = serde_json::from_str::<serde_json::Value>(text) else {
        return Downlink::Unknown;
    };
    if let Some(state) = value.get("state").and_then(serde_json::Value::as_str) {
        return match state {
            "preparing" => Downlink::State(SpeakSessionState::Preparing),
            "ready" => Downlink::State(SpeakSessionState::Ready),
            "reconnecting" => Downlink::State(SpeakSessionState::Reconnecting),
            "capacity_full" => Downlink::State(SpeakSessionState::CapacityFull),
            _ => Downlink::Unknown,
        };
    }
    if let Some(done) = value.get("done") {
        let utterance_id = done.get("utterance_id").and_then(serde_json::Value::as_str);
        let characters = done
            .get("characters")
            .and_then(serde_json::Value::as_u64)
            .and_then(|n| u32::try_from(n).ok());
        return match (utterance_id, characters) {
            (Some(id), Some(characters)) => Downlink::Done {
                utterance_id: id.to_owned(),
                characters,
            },
            _ => Downlink::Unknown,
        };
    }
    if let Some(cancelled) = value.get("cancelled") {
        return cancelled
            .get("utterance_id")
            .and_then(serde_json::Value::as_str)
            .map_or(Downlink::Unknown, |id| Downlink::Cancelled {
                utterance_id: id.to_owned(),
            });
    }
    if let Some(code) = value.get("error").and_then(serde_json::Value::as_str) {
        return Downlink::Error {
            code: SpeakErrorCode::parse(code),
            utterance_id: value
                .get("utterance_id")
                .and_then(serde_json::Value::as_str)
                .map(ToOwned::to_owned),
        };
    }
    Downlink::Unknown
}

/// 上行帧。
pub(crate) fn uplink(command: &SpeechCommand) -> String {
    match command {
        SpeechCommand::Speak {
            action_id,
            utterance_id,
            segment_no,
            text,
            is_final,
        } => serde_json::json!({ "speak": {
            "action_id": action_id,
            "utterance_id": utterance_id,
            "segment_no": segment_no,
            "text": text,
            "final": is_final,
        }})
        .to_string(),
        SpeechCommand::Cancel { utterance_id } => {
            serde_json::json!({ "cancel": { "utterance_id": utterance_id } }).to_string()
        }
    }
}

/// 握手地址（协议 v23）：只带声线与 `purpose`，合成模型由服务端按声线所属供应商定。声线来自服务端
/// 下发的 ID：只放安全字符，防止配置或缓存里的异常值往请求行里注入。语速是默认值时不带 `speed`。
pub(crate) fn speak_url(
    base: &str,
    voice: &str,
    purpose: SpeakPurpose,
    speed: SpeakSpeed,
) -> Option<String> {
    let safe = !voice.is_empty()
        && voice.len() <= 128
        && voice
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !safe {
        return None;
    }
    let base = base.trim_end_matches('/');
    let origin = if let Some(rest) = base.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = base.strip_prefix("http://") {
        format!("ws://{rest}")
    } else {
        base.to_owned()
    };
    let speed = speed
        .query_value()
        .map_or_else(String::new, |value| format!("&speed={value}"));
    Some(format!(
        "{origin}/inference/v1/speak/stream?voice={voice}&purpose={}{speed}",
        purpose.as_str()
    ))
}

fn build_request(
    url: &str,
    token: &str,
) -> Result<tokio_tungstenite::tungstenite::handshake::client::Request, JobError> {
    use tokio_tungstenite::tungstenite::client::IntoClientRequest;
    let mut request = url
        .into_client_request()
        .map_err(|e| JobError::InvalidInput(format!("服务端地址无效：{e}")))?;
    let value = format!("Bearer {token}")
        .parse()
        .map_err(|_| JobError::InvalidInput("凭据含非法字符".into()))?;
    request.headers_mut().insert("Authorization", value);
    Ok(request)
}

fn is_unauthorized_handshake(err: &tokio_tungstenite::tungstenite::Error) -> bool {
    matches!(
        err,
        tokio_tungstenite::tungstenite::Error::Http(resp)
            if resp.status() == tokio_tungstenite::tungstenite::http::StatusCode::UNAUTHORIZED
    )
}

/// 握手被拒时服务端的稳定码（403 `key_scope` / `capability_not_allowed` / `account_frozen` 等）。
fn handshake_error_code(err: &tokio_tungstenite::tungstenite::Error) -> Option<SpeakErrorCode> {
    let tokio_tungstenite::tungstenite::Error::Http(resp) = err else {
        return None;
    };
    resp.body()
        .as_deref()
        .and_then(|body| serde_json::from_slice::<serde_json::Value>(body).ok())
        .and_then(|body| {
            body.get("error")
                .and_then(serde_json::Value::as_str)
                .map(SpeakErrorCode::parse)
        })
}

fn provider_id() -> ProviderId {
    ProviderId::from(CLOUD_SPEAK_PROVIDER_ID)
}

fn unauthorized() -> JobError {
    JobError::Unauthorized {
        provider: provider_id(),
    }
}

/// 会话结束于服务端不可达 / 断线（编排层按「服务暂不可用」提示）。
fn unavailable() -> JobError {
    JobError::ProviderUnavailable {
        provider: provider_id(),
    }
}

/// 握手被限流（429 `rate_limited`，TDD-16 §6）：暂时性的，按 `Retry-After` 退避后重连；返回建议
/// 等待的秒数（没给为 `None`）。
fn handshake_rate_limited(err: &tokio_tungstenite::tungstenite::Error) -> Option<Option<u64>> {
    let tokio_tungstenite::tungstenite::Error::Http(resp) = err else {
        return None;
    };
    if resp.status().as_u16() != 429 {
        return None;
    }
    Some(
        resp.headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok()),
    )
}

/// 限流退避：服务端建议的等待（封顶 [`MAX_RATE_LIMIT_WAIT`]），没给就用常规退避。
fn rate_limit_wait(retry_after_secs: Option<u64>) -> Duration {
    retry_after_secs
        .map_or(RECONNECT_BACKOFF, Duration::from_secs)
        .clamp(RECONNECT_BACKOFF, MAX_RATE_LIMIT_WAIT)
}

/// 握手被拒的 HTTP 状态是不是 4xx（客户端侧的最终拒绝：参数、权限、部署没开 Speak）。限流（429）
/// 不在此列，见 [`handshake_rate_limited`]。
fn handshake_client_error(err: &tokio_tungstenite::tungstenite::Error) -> Option<SpeakErrorCode> {
    let tokio_tungstenite::tungstenite::Error::Http(resp) = err else {
        return None;
    };
    if !resp.status().is_client_error() || resp.status().as_u16() == 429 {
        return None;
    }
    Some(
        handshake_error_code(err).unwrap_or(match resp.status().as_u16() {
            // 部署开关关着：没有这个端点。
            404 => SpeakErrorCode::RouteLaneEmpty,
            400 => SpeakErrorCode::InvalidInput,
            _ => SpeakErrorCode::Unknown,
        }),
    )
}

/// 会话级错误码 → Job 终态。逐句的细节已经由 [`SpeechEvent::Error`] 交给编排层按本应用文案处理，
/// 这里只给 Job 一个稳定终态。
fn job_error_for(code: SpeakErrorCode) -> JobError {
    match code {
        SpeakErrorCode::Unauthorized => unauthorized(),
        SpeakErrorCode::QuotaExceeded => JobError::QuotaExhausted {
            dimension: Some("tts_characters".to_owned()),
        },
        _ => JobError::Upstream {
            provider: provider_id(),
            code: Some(code.as_str().to_owned()),
            message: String::new(),
        },
    }
}

/// 收到 `speak_busy` 之后怎么办。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum BusyAction {
    /// 先取消服务端还在途的上一句（知道的话），再把这一句已发的段原样重发一次。
    Retry {
        cancel: Option<String>,
        resend: Vec<SpeechCommand>,
    },
    /// 重试过仍忙：这一句判失败（句级错误，会话不结束）。
    Fail(Option<String>),
}

/// 在途句的追踪：哪一句在途（PCM 归它）、它已发的段（忙时重发）、被它顶掉而服务端可能还在途的
/// 上一句、最近一次活动（超时）。
#[derive(Debug, Default)]
pub(crate) struct Flight {
    current: Option<String>,
    frames: Vec<SpeechCommand>,
    previous: Option<String>,
    busy_retried: bool,
    final_sent: bool,
    last_activity: Option<std::time::Instant>,
}

impl Flight {
    #[cfg(test)]
    fn current(&self) -> Option<&str> {
        self.current.as_deref()
    }

    /// 发出一条命令。
    pub(crate) fn on_send(&mut self, command: &SpeechCommand, now: std::time::Instant) {
        if let SpeechCommand::Speak {
            utterance_id,
            is_final,
            ..
        } = command
        {
            if self.current.as_deref() != Some(utterance_id.as_str()) {
                self.previous = self.current.take();
                self.frames.clear();
                self.busy_retried = false;
                self.final_sent = false;
                self.current = Some(utterance_id.clone());
            }
            self.frames.push(command.clone());
            self.final_sent |= *is_final;
        }
        self.last_activity = Some(now);
    }

    /// 收到一帧音频，返回它属于哪一句。
    ///
    /// 音频帧不带句 ID。服务端在一句的终帧（done / cancelled / 句级错误）之前不接受下一句
    /// （TDD-18 §3.2），而同一条连接上的帧有序——所以被顶掉的上一句还没收到终帧时到达的音频必属
    /// 上一句，丢掉，不能当新句播出。
    pub(crate) fn on_audio(&mut self, now: std::time::Instant) -> Option<String> {
        if self.previous.is_some() {
            return None;
        }
        if self.current.is_some() {
            self.last_activity = Some(now);
        }
        self.current.clone()
    }

    /// 某一句结束（done / cancelled / 句级错误）。
    pub(crate) fn finish(&mut self, utterance_id: &str) {
        if self.current.as_deref() == Some(utterance_id) {
            self.current = None;
            self.frames.clear();
        }
        if self.previous.as_deref() == Some(utterance_id) {
            self.previous = None;
        }
    }

    /// 断线或发送失败：在途句作废。
    pub(crate) fn drop_current(&mut self) -> Option<String> {
        self.frames.clear();
        self.previous = None;
        self.current.take()
    }

    /// 服务端说另一句还在途（`speak_busy`，不带句 ID、不结束会话）。
    pub(crate) fn on_busy(&mut self) -> BusyAction {
        if self.current.is_some() && !self.busy_retried {
            self.busy_retried = true;
            // 上一句留到它的终帧到达才清：取消之后、`cancelled` 之前还可能有它的残余音频。
            return BusyAction::Retry {
                cancel: self.previous.clone(),
                resend: self.frames.clone(),
            };
        }
        self.frames.clear();
        BusyAction::Fail(self.current.take())
    }

    /// 封口之后等了太久没有任何回音：返回超时的那一句。
    pub(crate) fn timed_out(&mut self, now: std::time::Instant, limit: Duration) -> Option<String> {
        let idle = self
            .last_activity
            .is_some_and(|at| now.duration_since(at) >= limit);
        if self.current.is_some() && self.final_sent && idle {
            self.frames.clear();
            // 一直等不到终帧的上一句也一并放下，否则之后的音频会一直被当成它的残余丢掉。
            self.previous = None;
            return self.current.take();
        }
        None
    }
}

/// 命令桥：编排层用标准库通道发命令（它跑在阻塞线程上），这里转进 tokio。
fn bridge_commands(
    rx: std::sync::mpsc::Receiver<SpeechCommand>,
) -> tokio::sync::mpsc::UnboundedReceiver<SpeechCommand> {
    let (tx, out) = tokio::sync::mpsc::unbounded_channel();
    std::thread::Builder::new()
        .name("luna-speak-commands".into())
        .spawn(move || {
            while let Ok(command) = rx.recv() {
                if tx.send(command).is_err() {
                    return;
                }
            }
        })
        .ok();
    out
}

#[async_trait]
impl AIProvider for CloudSpeakProvider {
    fn id(&self) -> ProviderId {
        ProviderId::from(CLOUD_SPEAK_PROVIDER_ID)
    }

    fn descriptor(&self) -> ProviderDescriptor {
        ProviderDescriptor {
            id: ProviderId::from(CLOUD_SPEAK_PROVIDER_ID),
            display_name: "Lunarca 云语音合成".to_owned(),
            model: None,
            location: ProviderLocation::Cloud,
            license_summary: None,
        }
    }

    fn capabilities(&self) -> CapabilitySet {
        CapabilitySet {
            capabilities: [Capability::Speak].into_iter().collect(),
            streaming: true,
            location: ProviderLocation::Cloud,
            explicit_only: false,
        }
    }

    async fn health(&self) -> ProviderHealth {
        // 不主动探活：探一次就是一次云网络行为（ADR-037）。
        ProviderHealth::ready()
    }

    fn estimate(&self, _job: &Job) -> Option<UsageEstimate> {
        None
    }

    #[allow(clippy::too_many_lines)] // 一条会话的建连、收发与重连是同一个状态机，拆开反而要共享一堆可变状态。
    async fn execute(&self, job: Job, cancel: CancelToken) -> JobEventStream {
        let JobKind::Speak {
            stream: stream_id,
            voice,
            purpose,
            speed,
        } = job.kind.clone()
        else {
            return once_failed(JobError::InvalidInput("非 Speak Job".into()));
        };
        let Some(entry) = self.registry.take(stream_id) else {
            return once_failed(JobError::InvalidInput(
                "未登记的 Speak 会话——编排层必须先 register_speech".into(),
            ));
        };
        if !self.config.gate.allows_outbound() {
            return once_failed(JobError::StrictLocalBlocked {
                capability: Capability::Speak,
            });
        }
        let Some(url) = speak_url(&self.config.api_base, &voice, purpose, speed) else {
            return once_failed(JobError::InvalidInput("声线标识非法".into()));
        };
        let Some(mut token) = self.config.bearer.bearer().await else {
            return once_failed(unauthorized());
        };
        let bearer = Arc::clone(&self.config.bearer);
        let gate = Arc::clone(&self.config.gate);
        let utterance_timeout = self.config.utterance_timeout;
        let job_id = job.id;
        let SpeechEntry {
            command_rx,
            event_tx,
        } = entry;
        let mut commands = bridge_commands(command_rx);
        let started = std::time::Instant::now();

        Box::pin(stream! {
            yield JobEvent::Started;
            let emit = |event: SpeechEvent| {
                let _ = event_tx.send(event);
            };
            let mut reauths = 0u32;
            let mut idle_reconnects = 0u32;
            // 本会话合成的字符数（服务端每句 done 报的数），收场时作为 Job 的用量交出。
            let mut characters_total = 0u32;
            let flight = Mutex::new(Flight::default());
            'session: loop {
                if !gate.allows_outbound() {
                    yield JobEvent::Failed(JobError::StrictLocalBlocked { capability: Capability::Speak });
                    return;
                }
                let request = match build_request(&url, &token) {
                    Ok(request) => request,
                    Err(e) => { yield JobEvent::Failed(e); return; }
                };
                let connector = match luna_model_fetch::pinned_tls::native_tls_connector(&url) {
                    Ok(connector) => connector.map(tokio_tungstenite::Connector::NativeTls),
                    Err(_) => {
                        yield JobEvent::Failed(unavailable());
                        return;
                    }
                };
                let socket = match tokio_tungstenite::connect_async_tls_with_config(
                    request, None, false, connector,
                ).await {
                    Ok((socket, _)) => socket,
                    Err(err) if is_unauthorized_handshake(&err) && reauths < MAX_REAUTH => {
                        reauths += 1;
                        match bearer.refresh(&token).await {
                            Some(next) => { token = next; continue 'session; }
                            None => { yield JobEvent::Failed(unauthorized()); return; }
                        }
                    }
                    Err(err) => {
                        // 限流是暂时的：按服务端建议退避后重连；重连额度用尽才报。
                        if let Some(retry_after_secs) = handshake_rate_limited(&err) {
                            if idle_reconnects < MAX_IDLE_RECONNECTS {
                                idle_reconnects += 1;
                                emit(SpeechEvent::State(SpeakSessionState::Reconnecting));
                                tokio::time::sleep(rate_limit_wait(retry_after_secs)).await;
                                continue 'session;
                            }
                            emit(SpeechEvent::Error { code: SpeakErrorCode::RateLimited, utterance_id: None });
                            yield JobEvent::Failed(JobError::RateLimited { provider: provider_id(), retry_after_secs });
                            return;
                        }
                        // 4xx（参数、key_scope、撤权、冻结、部署没开）是最终拒绝：重连多少次都一样。
                        if let Some(code) = handshake_client_error(&err) {
                            emit(SpeechEvent::Error { code, utterance_id: None });
                            yield JobEvent::Failed(job_error_for(code));
                            return;
                        }
                        if idle_reconnects < MAX_IDLE_RECONNECTS {
                            idle_reconnects += 1;
                            emit(SpeechEvent::State(SpeakSessionState::Reconnecting));
                            tokio::time::sleep(RECONNECT_BACKOFF).await;
                            continue 'session;
                        }
                        emit(SpeechEvent::Error { code: SpeakErrorCode::UpstreamFailed, utterance_id: None });
                        yield JobEvent::Failed(unavailable());
                        return;
                    }
                };
                let (mut tx, mut rx) = socket.split();
                let mut ticker = tokio::time::interval(POLL);
                loop {
                    tokio::select! {
                        frame = rx.next() => match frame {
                            Some(Ok(Message::Text(text))) => match parse_downlink(&text) {
                                Downlink::State(state) => {
                                    if state == SpeakSessionState::Ready {
                                        idle_reconnects = 0;
                                        reauths = 0;
                                    }
                                    emit(SpeechEvent::State(state));
                                }
                                Downlink::Done { utterance_id, characters } => {
                                    flight.lock().expect("flight poisoned").finish(&utterance_id);
                                    characters_total = characters_total.saturating_add(characters);
                                    emit(SpeechEvent::Done { utterance_id, characters });
                                }
                                Downlink::Cancelled { utterance_id } => {
                                    flight.lock().expect("flight poisoned").finish(&utterance_id);
                                    emit(SpeechEvent::Cancelled { utterance_id });
                                }
                                // 另一句还在途（服务端不带句 ID、不结束会话）：先取消上一句再重发这一句，
                                // 重试过仍忙才让这一句失败。
                                Downlink::Error { code: SpeakErrorCode::SpeakBusy, utterance_id: None } => {
                                    let action = flight.lock().expect("flight poisoned").on_busy();
                                    match action {
                                        BusyAction::Retry { cancel, resend } => {
                                            let mut frames: Vec<SpeechCommand> = cancel
                                                .map(|utterance_id| SpeechCommand::Cancel { utterance_id })
                                                .into_iter()
                                                .collect();
                                            frames.extend(resend);
                                            for frame in frames {
                                                if !gate.allows_outbound() {
                                                    let _ = tx.close().await;
                                                    yield JobEvent::Failed(JobError::StrictLocalBlocked { capability: Capability::Speak });
                                                    return;
                                                }
                                                if tx.send(Message::Text(uplink(&frame))).await.is_err() {
                                                    break;
                                                }
                                            }
                                        }
                                        BusyAction::Fail(utterance_id) => {
                                            if let Some(utterance_id) = utterance_id {
                                                emit(SpeechEvent::Error {
                                                    code: SpeakErrorCode::SpeakBusy,
                                                    utterance_id: Some(utterance_id),
                                                });
                                            }
                                        }
                                    }
                                }
                                Downlink::Error { code: SpeakErrorCode::Unauthorized, .. }
                                    if reauths < MAX_REAUTH =>
                                {
                                    // 设备令牌失效：与实时转写同一语义，换枚令牌重连。
                                    reauths += 1;
                                    let _ = tx.close().await;
                                    match bearer.refresh(&token).await {
                                        Some(next) => { token = next; continue 'session; }
                                        None => { yield JobEvent::Failed(unauthorized()); return; }
                                    }
                                }
                                Downlink::Error { code, utterance_id } => {
                                    let sentence = utterance_id.is_some();
                                    if let Some(id) = utterance_id.as_deref() {
                                        flight.lock().expect("flight poisoned").finish(id);
                                    }
                                    emit(SpeechEvent::Error { code, utterance_id });
                                    // 句级错误只结束那一句；会话级错误（声线不可用、撤权、冻结……）结束会话。
                                    if !sentence {
                                        let _ = tx.close().await;
                                        yield JobEvent::Failed(job_error_for(code));
                                        return;
                                    }
                                }
                                Downlink::Unknown => {}
                            },
                            Some(Ok(Message::Binary(pcm))) => {
                                let current = flight.lock().expect("flight poisoned").on_audio(std::time::Instant::now());
                                if let Some(utterance_id) = current {
                                    emit(SpeechEvent::Audio { utterance_id, pcm: pcm.to_vec() });
                                }
                            }
                            Some(Ok(_)) => {}
                            // 断线：在途一句判失败、不重发；空闲则静默重连。
                            Some(Err(_)) | None => {
                                let dropped = flight.lock().expect("flight poisoned").drop_current();
                                if let Some(utterance_id) = dropped {
                                    emit(SpeechEvent::Error {
                                        code: SpeakErrorCode::UpstreamFailed,
                                        utterance_id: Some(utterance_id),
                                    });
                                }
                                if idle_reconnects < MAX_IDLE_RECONNECTS {
                                    idle_reconnects += 1;
                                    emit(SpeechEvent::State(SpeakSessionState::Reconnecting));
                                    tokio::time::sleep(RECONNECT_BACKOFF).await;
                                    continue 'session;
                                }
                                yield JobEvent::Failed(unavailable());
                                return;
                            }
                        },
                        command = commands.recv() => match command {
                            Some(command) => {
                                // 每一次外发都问闸：严格本地中途打开即断流。
                                if !gate.allows_outbound() {
                                    let _ = tx.close().await;
                                    yield JobEvent::Failed(JobError::StrictLocalBlocked { capability: Capability::Speak });
                                    return;
                                }
                                flight.lock().expect("flight poisoned").on_send(&command, std::time::Instant::now());
                                if tx.send(Message::Text(uplink(&command))).await.is_err() {
                                    let dropped = flight.lock().expect("flight poisoned").drop_current();
                                    if let Some(utterance_id) = dropped {
                                        emit(SpeechEvent::Error {
                                            code: SpeakErrorCode::UpstreamFailed,
                                            utterance_id: Some(utterance_id),
                                        });
                                    }
                                }
                            }
                            // 编排层丢掉命令端 = 会话结束：关连接、只交用量。
                            None => {
                                let _ = tx.close().await;
                                break 'session;
                            }
                        },
                        _ = ticker.tick() => {
                            if cancel.is_cancelled() {
                                let _ = tx.close().await;
                                yield JobEvent::Cancelled;
                                return;
                            }
                            let expired = flight
                                .lock()
                                .expect("flight poisoned")
                                .timed_out(std::time::Instant::now(), utterance_timeout);
                            if let Some(utterance_id) = expired {
                                emit(SpeechEvent::Error {
                                    code: SpeakErrorCode::UpstreamTimeout,
                                    utterance_id: Some(utterance_id),
                                });
                            }
                        }
                    }
                }
            }
            yield JobEvent::Finished(JobResult {
                job_id,
                provider_id: ProviderId::from(CLOUD_SPEAK_PROVIDER_ID),
                model_id: None,
                payload: ResultPayload::Text(String::new()),
                usage: Usage {
                    characters: Some(characters_total),
                    ..Usage::default()
                },
                timings: Timings {
                    queued_ms: 0,
                    first_token_ms: None,
                    total_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
                },
                output_truncated: None,
                finished_at: Timestamp::ZERO,
            });
        })
    }
}

fn once_failed(error: JobError) -> JobEventStream {
    Box::pin(futures::stream::once(
        async move { JobEvent::Failed(error) },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn speak_frame(utterance: &str, segment: u32, is_final: bool) -> SpeechCommand {
        SpeechCommand::Speak {
            action_id: "a".into(),
            utterance_id: utterance.into(),
            segment_no: segment,
            text: "x".into(),
            is_final,
        }
    }

    #[test]
    fn busy_retries_once_by_cancelling_the_previous_sentence_then_fails_the_current_one() {
        let now = std::time::Instant::now();
        let mut flight = Flight::default();
        flight.on_send(&speak_frame("u1", 1, true), now);
        // 本机已经算 u1 说完，服务端还没 done：接着发 u2。
        flight.on_send(&speak_frame("u2", 1, false), now);
        flight.on_send(&speak_frame("u2", 2, true), now);
        assert_eq!(
            flight.on_busy(),
            BusyAction::Retry {
                cancel: Some("u1".into()),
                resend: vec![speak_frame("u2", 1, false), speak_frame("u2", 2, true)],
            }
        );
        assert_eq!(flight.current(), Some("u2"));
        assert_eq!(
            flight.on_audio(now),
            None,
            "u1 的终帧之前到的音频属于 u1：丢掉，不当 u2 播"
        );
        flight.finish("u1");
        assert_eq!(flight.on_audio(now), Some("u2".into()));
        assert_eq!(flight.on_busy(), BusyAction::Fail(Some("u2".into())));
        assert_eq!(flight.current(), None);
    }

    /// 限流退避：按 `Retry-After`，不短于常规退避、不长于上限；没给就用常规退避。
    #[test]
    fn rate_limit_waits_follow_retry_after_within_bounds() {
        assert_eq!(rate_limit_wait(None), RECONNECT_BACKOFF);
        assert_eq!(rate_limit_wait(Some(0)), RECONNECT_BACKOFF);
        assert_eq!(rate_limit_wait(Some(2)), Duration::from_secs(2));
        assert_eq!(rate_limit_wait(Some(600)), MAX_RATE_LIMIT_WAIT);
    }

    #[test]
    fn a_sealed_sentence_with_no_answer_times_out_but_an_open_or_active_one_does_not() {
        let t0 = std::time::Instant::now();
        let limit = Duration::from_secs(10);
        let mut flight = Flight::default();
        flight.on_send(&speak_frame("u1", 1, false), t0);
        assert_eq!(
            flight.timed_out(t0 + limit * 2, limit),
            None,
            "没封口的句不判超时"
        );
        flight.on_send(&speak_frame("u1", 2, true), t0);
        assert_eq!(flight.on_audio(t0 + limit), Some("u1".into()));
        assert_eq!(
            flight.timed_out(t0 + limit + limit / 2, limit),
            None,
            "有音频就续命"
        );
        assert_eq!(flight.timed_out(t0 + limit * 2, limit), Some("u1".into()));
        assert_eq!(flight.current(), None);
    }

    #[test]
    fn finishing_the_previous_sentence_keeps_the_current_one() {
        let now = std::time::Instant::now();
        let mut flight = Flight::default();
        flight.on_send(&speak_frame("u1", 1, true), now);
        flight.on_send(&speak_frame("u2", 1, true), now);
        flight.finish("u1");
        assert_eq!(flight.current(), Some("u2"));
        assert_eq!(
            flight.on_busy(),
            BusyAction::Retry {
                cancel: None,
                resend: vec![speak_frame("u2", 1, true)],
            },
            "上一句已结束，就不必再取消"
        );
    }

    #[test]
    fn downlink_frames_parse_every_shape_of_the_protocol() {
        assert_eq!(
            parse_downlink(
                r#"{"state":"ready","executed_by":{},"format":"pcm_s16le","sample_rate":24000,"channels":1}"#
            ),
            Downlink::State(SpeakSessionState::Ready)
        );
        for (wire, state) in [
            ("preparing", SpeakSessionState::Preparing),
            ("reconnecting", SpeakSessionState::Reconnecting),
            ("capacity_full", SpeakSessionState::CapacityFull),
        ] {
            assert_eq!(
                parse_downlink(&format!(r#"{{"state":"{wire}"}}"#)),
                Downlink::State(state)
            );
        }
        assert_eq!(
            parse_downlink(r#"{"done":{"utterance_id":"u1","characters":42}}"#),
            Downlink::Done {
                utterance_id: "u1".into(),
                characters: 42
            }
        );
        assert_eq!(
            parse_downlink(r#"{"cancelled":{"utterance_id":"u1"}}"#),
            Downlink::Cancelled {
                utterance_id: "u1".into()
            }
        );
        assert_eq!(
            parse_downlink(r#"{"error":"segment_gap","utterance_id":"u2"}"#),
            Downlink::Error {
                code: SpeakErrorCode::SegmentGap,
                utterance_id: Some("u2".into())
            }
        );
        assert_eq!(
            parse_downlink(r#"{"error":"voice_unavailable"}"#),
            Downlink::Error {
                code: SpeakErrorCode::VoiceUnavailable,
                utterance_id: None
            }
        );
        assert_eq!(parse_downlink("not json"), Downlink::Unknown);
        assert_eq!(parse_downlink(r#"{"state":"weird"}"#), Downlink::Unknown);
    }

    #[test]
    fn uplink_frames_match_the_protocol() {
        let speak: serde_json::Value = serde_json::from_str(&uplink(&SpeechCommand::Speak {
            action_id: "a".into(),
            utterance_id: "u".into(),
            segment_no: 1,
            text: "Hello.".into(),
            is_final: true,
        }))
        .unwrap();
        assert_eq!(
            speak,
            serde_json::json!({"speak":{"action_id":"a","utterance_id":"u","segment_no":1,"text":"Hello.","final":true}})
        );
        let cancel: serde_json::Value = serde_json::from_str(&uplink(&SpeechCommand::Cancel {
            utterance_id: "u".into(),
        }))
        .unwrap();
        assert_eq!(cancel, serde_json::json!({"cancel":{"utterance_id":"u"}}));
    }

    #[test]
    fn the_handshake_url_carries_only_voice_and_purpose_and_never_odd_characters() {
        let normal = SpeakSpeed::DEFAULT;
        assert_eq!(
            speak_url("https://api.example/", "v-1", SpeakPurpose::Preview, normal).as_deref(),
            Some("wss://api.example/inference/v1/speak/stream?voice=v-1&purpose=preview")
        );
        assert_eq!(
            speak_url("http://127.0.0.1:9", "v", SpeakPurpose::Twin, normal).as_deref(),
            Some("ws://127.0.0.1:9/inference/v1/speak/stream?voice=v&purpose=twin")
        );
        for bad in ["v&x=1", "", "v/x", "a?b"] {
            assert_eq!(
                speak_url("https://a", bad, SpeakPurpose::Preview, normal),
                None
            );
        }
    }

    #[test]
    fn a_non_default_speed_rides_on_the_handshake() {
        let slow = SpeakSpeed::from_percent(90).unwrap();
        assert_eq!(
            speak_url("https://a", "v", SpeakPurpose::Preview, slow).as_deref(),
            Some("wss://a/inference/v1/speak/stream?voice=v&purpose=preview&speed=0.90")
        );
    }
}
