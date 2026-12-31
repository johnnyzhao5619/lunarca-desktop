//! Rust 内存态 ChatSession（TDD-01 §6.5）。

use crate::{JobHandle, JobSink};
use luna_core::{
    ChatMessage, ChatRole, Job, JobError, JobEvent, JobKind, JobOrigin, Priority, ResultPayload,
    RoutingHint,
};
use luna_provider::{TokenBudget, TokenCounter};
use std::sync::Arc;

/// ChatSession 配置。
#[derive(Clone, Default)]
pub struct ChatSessionConfig {
    /// 可选 system prompt（角色预设的渲染结果）。
    pub system_prompt: Option<String>,
    /// 路由偏好。
    pub routing: RoutingHint,
    /// 上下文预算。
    pub token_budget: TokenBudget,
}

/// ChatSession 错误。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChatSessionError {
    /// 用户消息为空。
    EmptyUserMessage,
    /// 无可重新生成的用户轮次。
    NoUserTurn,
}

/// **瞬态上下文**：随请求提交，**不写入 `messages`、不进归档笔记**；每轮由调用方重新给，
/// 这里不缓存（重答时换一批依据 / 去掉某条记忆，正是靠这一点成立）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransientContext<'a> {
    /// 记忆层常驻块（ADR-185 ⑥）：调用方已按输入上限的 10% 装好。
    pub memory: Option<&'a str>,
    /// 依据摘录回答的规则（PRD-16 D3）：整段会话不变，排在历史之前。
    pub instructions: Option<&'a str>,
    /// 各轮的检索材料（ADR-026 ⑤）：`(那条用户消息在 messages 里的下标, 材料)`，发出时拼在它前面。
    /// 前几轮的位置和内容都不动，引擎就能沿用已经算过的前缀，追问只算新增的那一截。
    pub materials: &'a [(usize, String)],
    /// 同一问每次答得一样：不随机采样（ADR-199）。
    pub steady: bool,
}

/// 一次提交前组装好的上下文。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChatContext {
    /// 实际提交给 `JobKind::Chat` 的 messages。
    pub messages: Vec<ChatMessage>,
    /// 是否发生截断。
    pub truncated: bool,
    /// 提交上下文的 token 数。
    pub tokens_in: u32,
    /// 输入预算。
    pub input_limit: u32,
    /// 留在上下文里的第一条历史消息，在会话 `messages` 里的下标。
    pub history_start: usize,
}

/// 历史装不下时，起点按这个条数对齐着往后挪：一次多丢几条，之后几轮的前缀都不变；
/// 每轮只丢刚好放不下的那条，前缀就轮轮作废，本机每次追问都要从头算一遍。
const HISTORY_STEP: usize = 8;

/// ChatSession：唯一事实源为内存 messages，退出不落盘。
pub struct ChatSession {
    messages: Vec<ChatMessage>,
    routing: RoutingHint,
    token_budget: TokenBudget,
    counter: Arc<dyn TokenCounter>,
}

impl ChatSession {
    /// 构造内存会话。
    #[must_use]
    pub fn new(config: ChatSessionConfig, counter: Arc<dyn TokenCounter>) -> Self {
        let mut messages = Vec::new();
        if let Some(system) = config.system_prompt {
            if !system.trim().is_empty() {
                messages.push(ChatMessage::new(ChatRole::System, system));
            }
        }
        Self {
            messages,
            routing: config.routing,
            token_budget: config.token_budget,
            counter,
        }
    }

    /// 当前内存历史。
    #[must_use]
    pub fn messages(&self) -> &[ChatMessage] {
        &self.messages
    }

    /// 更新严格本地路由开关。命令层在每次提交前从设置快照刷新，避免会话长期持有过期策略。
    pub fn set_local_only(&mut self, local_only: bool) {
        self.routing.local_only = local_only;
    }

    /// 测试/导入用：追加既有内存历史，不做持久化。
    pub fn push_history(&mut self, message: ChatMessage) {
        self.messages.push(message);
    }

    /// 停止一次正在运行的 turn。
    pub fn stop(&self, turn: &ChatTurn) {
        turn.stop();
    }

    /// 最近的 `n` 条用户消息，新的在前（命令层拿去做库内检索，PRD-16-005）。
    #[must_use]
    pub fn recent_user_messages(&self, n: usize) -> Vec<&str> {
        self.messages
            .iter()
            .rev()
            .filter(|m| m.role == ChatRole::User)
            .take(n)
            .map(|m| m.content.as_str())
            .collect()
    }

    /// 本会话的输入 token 上限（命令层据此给依据摘录定字符预算）。
    #[must_use]
    pub fn input_limit(&self) -> u32 {
        self.token_budget.input_limit()
    }

    /// 最后一条用户消息的下标；还没有时为 `None`。
    #[must_use]
    pub fn last_user_index(&self) -> Option<usize> {
        self.messages.iter().rposition(|m| m.role == ChatRole::User)
    }

    /// 发送一条用户消息：追加 user → 截断上下文 → 提交 `JobKind::Chat`。
    pub fn send<S: JobSink>(
        &mut self,
        user_input: impl Into<String>,
        transient: TransientContext<'_>,
        sink: &S,
    ) -> Result<ChatTurn, ChatSessionError> {
        let content = user_input.into();
        if content.trim().is_empty() {
            return Err(ChatSessionError::EmptyUserMessage);
        }
        self.messages
            .push(ChatMessage::new(ChatRole::User, content));
        Ok(self.submit_current_context(transient, sink))
    }

    /// 重新生成：丢弃末条 assistant，以同一上下文重发，默认替换旧回复。
    ///
    /// 瞬态上下文**由调用方重新给**而不是缓存——「换个检索范围再答一次」正是重新生成的
    /// 主要用途之一（PRD-16-006 透明行里剔除某篇后重答），缓存住旧摘录会让那个动作失效。
    pub fn regenerate<S: JobSink>(
        &mut self,
        transient: TransientContext<'_>,
        sink: &S,
    ) -> Result<ChatTurn, ChatSessionError> {
        self.drop_last_answer();
        if !self.messages.iter().any(|m| m.role == ChatRole::User) {
            return Err(ChatSessionError::NoUserTurn);
        }
        Ok(self.submit_current_context(transient, sink))
    }

    /// 记下这一问但不提交任务：回答由调用方经 [`Self::absorb`] 给（库里没有依据时，ADR-199 ③）。
    /// `question` 为 `None` = 重答，丢掉最后那条回答，同 [`Self::regenerate`]。
    pub fn skip_model(&mut self, question: Option<String>) {
        match question {
            Some(question) => self
                .messages
                .push(ChatMessage::new(ChatRole::User, question)),
            None => self.drop_last_answer(),
        }
    }

    fn drop_last_answer(&mut self) {
        if matches!(
            self.messages.last().map(|m| m.role),
            Some(ChatRole::Assistant)
        ) {
            self.messages.pop();
        }
    }

    fn submit_current_context<S: JobSink>(
        &self,
        transient: TransientContext<'_>,
        sink: &S,
    ) -> ChatTurn {
        let context = self.build_context(transient);
        let mut job = Job::new(
            JobKind::Chat {
                messages: context.messages.clone(),
                tools: Vec::new(),
            },
            JobOrigin::Chat,
        );
        job.priority = Priority::Interactive;
        job.routing = self.routing.clone();
        job.options.streaming = true;
        job.options.temperature = transient.steady.then_some(0.0);
        let handle = sink.submit(job);
        ChatTurn {
            handle,
            context,
            assistant_buffer: String::new(),
        }
    }

    /// 把一轮 [`ChatTurn::drain_with`] 的结果落账到会话内存历史。
    ///
    /// 纪律与旧 `drain_into_with` 完全一致：失败不落账；完成/取消/流中断时把已产出的
    /// assistant 文本（含部分输出）追加为 assistant 消息，空文本不追加。
    pub fn absorb(&mut self, outcome: &ChatTurnOutcome) {
        if outcome.failed.is_none() && !outcome.assistant.is_empty() {
            push_assistant(self, outcome.assistant.clone());
        }
    }

    /// 组装本轮提交的 messages。
    ///
    /// 开头是不随轮次变的几段 System：预设、记忆、依据规则。System 角色使它们在
    /// [`shrink_to_budget`] 里不被丢弃；这里各是一条，发给引擎前由
    /// `luna_core::build_chat_messages` 按原顺序合成一条打头的 system。
    /// 检索材料跟着它那一轮的用户消息走，只在发出的这份里拼上，会话里存的仍是用户原话。
    ///
    /// 一轮的材料超过半个预算时按字符截断（检索侧已有字符预算，这里只是最后一道兜底，
    /// 绝不让它把用户自己的问题挤掉）。
    fn build_context(&self, transient: TransientContext<'_>) -> ChatContext {
        let input_limit = self.token_budget.input_limit();
        let (system, history) = split_system(&self.messages);
        let offset = self.messages.len() - history.len();
        let tokens = |messages: &[ChatMessage]| self.counter.count_chat_tokens(messages).tokens;

        let mut truncated = false;
        let mut rest = history.to_vec();
        for (at, material) in transient.materials {
            let Some(message) = at.checked_sub(offset).and_then(|i| rest.get_mut(i)) else {
                continue;
            };
            let mut material = material.trim().to_owned();
            let size = tokens(&[ChatMessage::new(ChatRole::User, material.as_str())]);
            if size * 2 > input_limit {
                truncated = true;
                let keep = material.chars().count() * (input_limit as usize / 2) / size as usize;
                material = material.chars().take(keep).collect();
            }
            message.content = format!("{material}\n\n{}", message.content);
        }

        let fixed: Vec<ChatMessage> = [transient.memory, transient.instructions]
            .into_iter()
            .flatten()
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .map(|text| ChatMessage::new(ChatRole::System, text))
            .collect();
        let reserved: u32 = fixed.iter().map(|m| tokens(std::slice::from_ref(m))).sum();
        let history_limit = input_limit.saturating_sub(reserved);

        let mut start = rest.len();
        while start > 0
            && tokens(&join_system_and_rest(system.as_ref(), &rest[start - 1..])) <= history_limit
        {
            start -= 1;
        }
        if start > 0 {
            // 至少留下最近两轮，追问才接得上。
            let stepped = start.next_multiple_of(HISTORY_STEP);
            if stepped + 4 < rest.len() {
                start = stepped;
            }
        }
        while rest.get(start).map(|m| m.role) == Some(ChatRole::Assistant) {
            start += 1;
        }

        let mut messages = join_system_and_rest(system.as_ref(), &rest[start..]);
        truncated |= start > 0;
        // 插在预设 system 之后（无预设时即队首）。
        let at = usize::from(system.is_some());
        messages.splice(at..at, fixed);
        shrink_to_budget(
            &mut messages,
            input_limit,
            self.counter.as_ref(),
            &mut truncated,
        );
        let kept = messages
            .iter()
            .filter(|m| m.role != ChatRole::System)
            .count();
        let tokens_in = tokens(&messages);
        ChatContext {
            messages,
            truncated,
            tokens_in,
            input_limit,
            history_start: self.messages.len() - kept,
        }
    }
}

/// 正在执行的一轮 Chat Job。
pub struct ChatTurn {
    handle: JobHandle,
    context: ChatContext,
    assistant_buffer: String,
}

impl ChatTurn {
    /// 触发取消传播。
    pub fn stop(&self) {
        self.handle.cancel();
    }

    /// 克隆本轮 Job 的取消令牌。
    #[must_use]
    pub fn cancel_token(&self) -> luna_core::CancelToken {
        self.handle.cancel_token()
    }

    /// 本轮提交上下文。
    #[must_use]
    pub fn context(&self) -> &ChatContext {
        &self.context
    }

    /// 消费事件流并把最终 assistant 写回会话内存历史（不观测流式 token）。
    pub async fn drain_into(self, session: &mut ChatSession) -> ChatTurnOutcome {
        self.drain_into_with(session, |_| {}).await
    }

    /// 消费事件流并把最终 assistant 写回会话内存历史，逐 token 回调 `on_token`。
    /// = [`Self::drain_with`] + [`ChatSession::absorb`]（DRY，单一消费循环）。
    pub async fn drain_into_with<F: FnMut(&str)>(
        self,
        session: &mut ChatSession,
        on_token: F,
    ) -> ChatTurnOutcome {
        let outcome = self.drain_with(on_token).await;
        session.absorb(&outcome);
        outcome
    }

    /// 消费事件流，每到达一个流式 token 即回调 `on_token`（供 Tauri 命令把 token 经
    /// `ipc::Channel` 推给前端，落地 PRD-03-002 [P0] 流式输出 / TDD-01 §6.5）。
    ///
    /// **不写回会话**：调用方随后以 [`ChatSession::absorb`] 落账。拆开是为了让命令层在
    /// drain 的全程不持会话锁（会话存储为 `Arc<Mutex<ChatSession>>` 时，其它窗口/视图仍可
    /// 随时 attach 读取历史，TDD-01 §6.5）。
    pub async fn drain_with<F: FnMut(&str)>(mut self, mut on_token: F) -> ChatTurnOutcome {
        let mut outcome = ChatTurnOutcome {
            truncated: self.context.truncated,
            tokens_in: self.context.tokens_in,
            input_limit: self.context.input_limit,
            ..ChatTurnOutcome::default()
        };

        while let Some(event) = self.handle.recv().await {
            match event {
                JobEvent::Partial(luna_core::PartialPayload::Token(token)) => {
                    on_token(&token);
                    self.assistant_buffer.push_str(&token);
                    outcome.assistant.push_str(&token);
                }
                JobEvent::Finished(result) => {
                    let final_text = assistant_text_from_payload(result.payload)
                        .filter(|s| !s.is_empty())
                        .unwrap_or_else(|| self.assistant_buffer.clone());
                    if !final_text.is_empty() {
                        outcome.assistant = final_text;
                    }
                    outcome.finished = true;
                    return outcome;
                }
                JobEvent::Cancelled => {
                    outcome.cancelled = true;
                    return outcome;
                }
                JobEvent::Failed(err) => {
                    outcome.failed = Some(err);
                    return outcome;
                }
                // 对话不消费执行者事件：这条路由到的就是执行者本身。
                // （远程转写才有「路由到的 Provider ≠ 真正干活的那一方」这回事。）
                // 服务端排位同理只属于批式转写这条路（ADR-049 ⑧）：对话走的是交互车道，
                // 那边根本不排队。静默重连窗（ADR-038 ⑧）也只属于实时 ASR：对话是
                // 一次请求一次回答，断了就是断了，没有「接着说」这回事。
                // 本机准入等待（ADR-078 ③）同样与对话无关：它只发给会话池的 Job
                // （流式 ASR 腿 / 实时转译），而对话走的是计算池。
                JobEvent::Queued
                | JobEvent::AdmissionDelayed { .. }
                | JobEvent::Started
                | JobEvent::Progress(_)
                | JobEvent::Usage(_)
                | JobEvent::ExecutedBy(_)
                | JobEvent::RemoteQueued(_)
                | JobEvent::Reconnecting(_)
                | JobEvent::Partial(luna_core::PartialPayload::Asr { .. }) => {}
            }
        }

        if !self.assistant_buffer.is_empty() {
            outcome.assistant = self.assistant_buffer;
        }
        outcome
    }
}

/// 一轮 Chat 的消费结果。
#[derive(Clone, Debug, Default)]
pub struct ChatTurnOutcome {
    /// 是否发生上下文截断。
    pub truncated: bool,
    /// 输入 token 数。
    pub tokens_in: u32,
    /// 输入预算。
    pub input_limit: u32,
    /// 本轮 assistant 文本。
    pub assistant: String,
    /// 是否正常完成。
    pub finished: bool,
    /// 是否取消。
    pub cancelled: bool,
    /// 失败原因。
    pub failed: Option<JobError>,
}

fn split_system(messages: &[ChatMessage]) -> (Option<ChatMessage>, &[ChatMessage]) {
    match messages.first() {
        Some(first) if first.role == ChatRole::System => (Some(first.clone()), &messages[1..]),
        _ => (None, messages),
    }
}

fn join_system_and_rest(system: Option<&ChatMessage>, rest: &[ChatMessage]) -> Vec<ChatMessage> {
    let mut out = Vec::with_capacity(rest.len() + usize::from(system.is_some()));
    if let Some(system) = system {
        out.push(system.clone());
    }
    out.extend_from_slice(rest);
    out
}

fn shrink_to_budget(
    messages: &mut Vec<ChatMessage>,
    input_limit: u32,
    counter: &dyn TokenCounter,
    truncated: &mut bool,
) {
    while counter.count_chat_tokens(messages).tokens > input_limit && !messages.is_empty() {
        if let Some(index) = messages.iter().position(|m| m.role != ChatRole::System) {
            messages.remove(index);
            *truncated = true;
        } else {
            let system = &mut messages[0].content;
            if system.pop().is_none() {
                break;
            }
            *truncated = true;
        }
    }
}

fn assistant_text_from_payload(payload: ResultPayload) -> Option<String> {
    match payload {
        ResultPayload::Text(text) => Some(text),
        ResultPayload::Chat(message) => Some(message.content),
        // 对话拿不到文本的两种载荷：段序列（转写）与向量（嵌入）。都不是回复，返回 None
        // 让调用方走「引擎没给出回复」那条诚实路径，而不是编一个空字符串。
        ResultPayload::Segments(_) | ResultPayload::Embeddings(_) => None,
    }
}

fn push_assistant(session: &mut ChatSession, text: String) {
    session
        .messages
        .push(ChatMessage::new(ChatRole::Assistant, text));
}
