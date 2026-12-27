//! 能力提示词的**唯一组装点**（ADR-050）与服务端原生推理面的请求体（TDD-14 §3.3）。
//!
//! 纯逻辑、零 IO：桌面的两个 Provider（随包引擎、Lunarca 服务端）与网页版（TDD-17 §5.8）都从这里取
//! 消息与请求体，同一个 Job 在两端发出的字节一致——两端各写一份，提示词或字段一改就会悄悄分叉。

use crate::job::{Job, JobKind, TextRef};
use crate::prompt::{PromptRegistry, PromptScope};
use crate::{Capability, ChatRole, ComputeTask};
use serde::Serialize;

/// 一条 OpenAI 风格消息。
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OpenAiMessage {
    /// `system` / `user` / `assistant`。
    pub role: String,
    /// 内容。
    pub content: String,
}

fn sys(content: impl Into<String>) -> OpenAiMessage {
    OpenAiMessage {
        role: "system".into(),
        content: content.into(),
    }
}
fn user(content: impl Into<String>) -> OpenAiMessage {
    OpenAiMessage {
        role: "user".into(),
        content: content.into(),
    }
}

fn text_of(t: &TextRef) -> String {
    match t {
        TextRef::Inline(s) => s.clone(),
    }
}

fn role_str(r: ChatRole) -> &'static str {
    match r {
        ChatRole::System => "system",
        ChatRole::User => "user",
        ChatRole::Assistant => "assistant",
    }
}

/// 一次合成的产物：消息 + 本次用的提示词版本。
///
/// 版本与消息**同时产出**，而不是让调用方事后再去问一次注册表：目录可能在两次
/// 调用之间刷新，那时上报的版本就不是真正合成这批消息的那一版——一个永远对不上、
/// 又永远查不出来的账。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AssembledPrompt {
    pub messages: Vec<OpenAiMessage>,
    /// 见 [`crate::prompt`]：`0` = 随包默认，≥1 = 已验签提示词目录版本。
    pub prompt_version: u32,
    /// 这批消息用的是哪一份灰度变体（ADR-050 修订 ④）；`None` = 对照组或随包默认。
    pub prompt_variant: Option<String>,
}

/// 把 Job 合成为 OpenAI chat messages。
///
/// **这是全客户端唯一的能力提示词组装点**（ADR-050）。模板一律来自
/// [`PromptRegistry`]，本函数只负责：决定用哪几条模板、准备变量、拼消息。
/// 空 `messages` = 该 Job 类型不适用本 Provider。
#[must_use]
pub fn build_chat_messages(registry: &PromptRegistry, job: &Job) -> AssembledPrompt {
    // 版本与变体一次取齐（见 `PromptRegistry::stamp`）。
    let crate::PromptStamp {
        version: prompt_version,
        variant: prompt_variant,
    } = registry.stamp();
    // 结构保真约束（服务"替换原文"，TDD-03 §3.3）：翻译/润色都要保留原行/段/列表结构，
    // 故它是共享片段而不是两份措辞必须同步的字面量。
    let structure = registry.render(PromptScope::Common, "structure", &[]);
    let messages = match &job.kind {
        JobKind::Translate {
            text,
            source,
            target,
            instruction,
            ..
        } => {
            // `instruction`（合成后的风格/场景，TDD-03 §3.3）有则附加，无则用通用译文 prompt。
            let style = match instruction {
                Some(s) if !s.is_empty() => registry.render(
                    PromptScope::Translate,
                    "style",
                    &[("instruction", s.as_str())],
                ),
                _ => String::new(),
            };
            // 语言全称（非 BCP-47 代码）：小模型对「into English」远比「into en」敏感，
            // 显式声明源语言并强制「整段输出必须为目标语言」，根治退化为源语改写（TDD-03 §3.3）。
            let source_hint = source
                .as_ref()
                .map(|s| {
                    registry.render(
                        PromptScope::Translate,
                        "source_hint",
                        &[("source_lang", s.display_name())],
                    )
                })
                .unwrap_or_default();
            vec![
                sys(registry.render(
                    PromptScope::Translate,
                    "system",
                    &[
                        ("target_lang", target.display_name()),
                        ("source_hint", &source_hint),
                        ("style", &style),
                        ("structure", &structure),
                    ],
                )),
                user(registry.render(PromptScope::Translate, "user", &[("text", &text_of(text))])),
            ]
        }
        JobKind::Refine { text, instruction } => {
            let rule = instruction.as_ref().map_or_else(
                || registry.render(PromptScope::Refine, "default_rule", &[]),
                |i| i.as_str().to_owned(),
            );
            vec![
                sys(registry.render(
                    PromptScope::Refine,
                    "system",
                    &[("rule", &rule), ("structure", &structure)],
                )),
                user(text_of(text)),
            ]
        }
        JobKind::Summarize {
            text,
            style,
            instruction,
        } => {
            let instruction = instruction
                .as_ref()
                .map(|i| i.as_str())
                .filter(|value| !value.is_empty())
                .unwrap_or("");
            // `Faithful` 档：`instruction` **即完整 system prompt**，绝不外套
            // 「Summarize … concisely / Output only the summary」——蒸馏的「整理稿」要求的是
            // 零压缩的保真改写，套上这层前缀就是给模型两条相反的指令，本地小模型多半听
            // 外层的，于是整理稿被静默做成另一份摘要。与 `ExtractTags`「调用方决策、
            // 引擎只渲染」同一先例。
            //
            // 其余档**维持前缀**：悬浮菜单等调用方传的是 `"Write the summary in zh."` 这类
            // **半句片段**，靠前缀撑起语义——"有 instruction 就整句替换"的一刀切会砸到它们。
            if style.uses_raw_instruction() && !instruction.is_empty() {
                vec![sys(instruction.to_owned()), user(text_of(text))]
            } else {
                vec![
                    sys(registry.render(
                        PromptScope::Summarize,
                        "system",
                        &[("instruction", instruction)],
                    )),
                    user(text_of(text)),
                ]
            }
        }
        JobKind::Chat { messages, .. } => messages
            .iter()
            .map(|m| OpenAiMessage {
                role: role_str(m.role).to_string(),
                content: m.content.clone(),
            })
            .collect(),
        JobKind::ExtractTags { text, instruction } => {
            // 指令 = 完整合成的 system prompt（含既有词表与 JSON 输出契约，TDD-03 §3.3
            // 同哲学：调用方决策、引擎只渲染）。
            vec![sys(instruction.as_str()), user(text_of(text))]
        }
        JobKind::Custom { vars, .. } => {
            // Phase 2：把变量平铺为一条 user 消息；模板渲染在 Phase 3 PromptPreset。
            let body = vars
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect::<Vec<_>>()
                .join("\n");
            vec![user(body)]
        }
        // 本 Provider 不做 ASR（capabilities 不含 Transcribe，Router 不会路由到此）。
        // 非文本 LLM 能力（转写/OCR/细分）不适用本 Provider（各自路由到 whisper / vision-ocr / sherpa-diarize）。
        // 嵌入虽然输入也是文本，但它**不是对话形态**（没有 messages 这回事，端点也不同）：
        // 归 `EmbedHttpProvider`（同一个引擎、另一条端点，ADR-027）。
        JobKind::Transcribe { .. }
        | JobKind::Ocr { .. }
        | JobKind::Diarize { .. }
        | JobKind::Embed { .. }
        | JobKind::Speak { .. } => Vec::new(),
    };
    AssembledPrompt {
        messages: merge_system_messages(with_background(
            messages,
            job.options.background.as_deref(),
        )),
        prompt_version,
        prompt_variant,
    }
}

/// 记忆常驻块排在打头的那几条 system 之后（能力提示词在前，ADR-185 ⑥）；本 Provider 不适用的
/// Job（空消息）不加。
fn with_background(
    mut messages: Vec<OpenAiMessage>,
    background: Option<&str>,
) -> Vec<OpenAiMessage> {
    if let Some(background) = background.filter(|_| !messages.is_empty()) {
        let at = messages.iter().take_while(|m| m.role == "system").count();
        messages.insert(at, sys(background));
    }
    messages
}

/// 所有 system 按原顺序合成**一条**放最前（预设 → 记忆 → 摘录……）。不少本机模型的对话模板
/// 只认打头的那一条 system，第二条直接抛错（Qwen3.5：`System message must be at the
/// beginning`），所以多段系统指令只能在这里合并，不能交给模板。
fn merge_system_messages(messages: Vec<OpenAiMessage>) -> Vec<OpenAiMessage> {
    let (system, rest): (Vec<_>, Vec<_>) = messages.into_iter().partition(|m| m.role == "system");
    if system.is_empty() {
        return rest;
    }
    let joined = system
        .into_iter()
        .map(|m| m.content)
        .collect::<Vec<_>>()
        .join("\n\n");
    std::iter::once(sys(joined)).chain(rest).collect()
}

/// 领域能力 → 服务端 wire 名。
///
/// 逐条写死而不是 `Debug`/`serde` 派生：wire 名是**跨仓契约**，派生出来的名字会跟着
/// Rust 侧改名悄悄变，而服务端那边不会跟着变——表现是某个能力突然被判成
/// 「未知 capability」，且没有任何东西会在改名那一刻变红。
#[must_use]
pub fn wire_capability(capability: Capability) -> &'static str {
    match capability {
        Capability::Transcribe => "transcribe",
        Capability::Translate => "translate",
        Capability::Summarize => "summarize",
        Capability::Refine => "refine",
        Capability::Chat => "chat",
        Capability::Ocr => "ocr",
        Capability::Diarize => "diarize",
        Capability::Embed => "embed",
        Capability::Custom => "custom",
        Capability::Speak => "speak",
    }
}

/// `POST /inference/v1/jobs` 的请求体（TDD-14 §3.3）。字段顺序即 wire 上的顺序。
#[derive(Debug, Serialize)]
pub struct JobRequestBody {
    pub capability: &'static str,
    /// 这次调用要哪一档服务（`realtime` / `batch`，协议 v5 起**必填**，ADR-083 ②）。
    ///
    /// **取自 [`Job::service_class`]，调用点一律不声明**：档位是 Job 形状的函数，
    /// 而让每个提交点自己填的写法本仓已经付过代价——弹窗翻译当初就漏了（ADR-083 ③）。
    ///
    /// **恒发，且服务端无 `serde(default)`**：可选字段会把「调用方没想清楚」静默
    /// 变成「按批量跑」，表现是实时字幕莫名其妙变慢而没有任何东西报错。
    pub service_class: &'static str,
    /// 任务类（协议 26，ADR-193 ④）：只供费用按类拆分，不参与选路与计费。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<ComputeTask>,
    pub messages: Vec<OpenAiMessage>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub max_tokens: Option<u32>,
    /// 本次合成用的能力提示词版本（`0` = 随包默认，≥1 = 已验签目录版本，ADR-050）。
    ///
    /// **纯版本号，绝不是正文**：服务端把它记进用量事件，运营才回答得了
    /// 「换了这一版提示词之后，时延与 token 是变好还是变差」。零留存承诺一个字节
    /// 没动——请求体里本来就有的正文照旧转发即忘，这里多的只是一个整数。
    /// **恒发**（不是 `skip_serializing_if`）：可选字段会让服务端同时处理「没带」
    /// 与「带了 0」两种情况，而两者的正确处理完全一致。
    pub prompt_version: u32,
    /// 本次合成用的灰度变体 id（ADR-050 修订 ④）；`null` = 对照组或随包默认。
    ///
    /// **只是一个 id**（服务端按 `[A-Za-z0-9_.-]{1,64}` 收，不合形状直接丢），不是
    /// 正文；与 `prompt_version` 同一条纪律、同一个去处（账本）。恒发，理由同上。
    pub prompt_variant: Option<String>,
}

impl JobRequestBody {
    /// 由 Job 与它的合成产物定请求体：能力、档位、任务类与输出预算都从 Job 读，不由调用点声明。
    #[must_use]
    pub fn new(job: &Job, assembled: AssembledPrompt) -> Self {
        Self {
            capability: wire_capability(job.kind.capability()),
            service_class: job.service_class().as_str(),
            task: job.routing.task,
            messages: assembled.messages,
            // 输出预算：不给足的话，长改写会被腰斩在半句话上且不报错（同 `JobOptions` 的注释）。
            max_tokens: job.options.output_budget,
            prompt_version: assembled.prompt_version,
            prompt_variant: assembled.prompt_variant,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{JobOrigin, Lang, SummaryStyle};

    /// 组装用例一律各建各的随包注册表——**不碰进程级单例**，否则并行跑的用例
    /// 会互相看见对方装的覆盖，红起来还没法复现。
    fn bundled() -> PromptRegistry {
        PromptRegistry::bundled()
    }

    /// **组装点唯一**的行为面守护：换一份提示词目录，四能力的 system 提示词
    /// 全部改口，且 `prompt_version` 随之改变。任何一条还从别处取字面量的能力，
    /// 都会在这里露馅（源码面的零残留由 `check-prompt-registry-single-source.py` 管）。
    #[test]
    fn every_capability_reads_its_system_prompt_from_the_registry() {
        use crate::{CapabilityPromptSet, REQUIRED_TEMPLATES};

        let registry = bundled();
        // 在随包基础上，把三条 system 模板换成可识别的哨兵（其余照抄，保证齐备）。
        let sets: Vec<CapabilityPromptSet> = REQUIRED_TEMPLATES
            .iter()
            .map(|(scope, keys)| CapabilityPromptSet {
                scope: *scope,
                locale: None,
                templates: keys
                    .iter()
                    .map(|(key, _)| {
                        let body = if *key == "system" {
                            format!("SENTINEL-{}", scope.as_str())
                        } else {
                            registry.template(*scope, key).expect("随包必须有这条模板")
                        };
                        ((*key).to_owned(), body)
                    })
                    .collect(),
            })
            .collect();
        registry
            .install_overlay(42, Some("terse".to_owned()), sets)
            .expect("齐备覆盖应被接受");

        let cases = [
            (
                JobKind::Translate {
                    text: TextRef::Inline("hi".into()),
                    source: None,
                    target: Lang::from("zh"),
                    instruction: None,
                    template: None,
                },
                "SENTINEL-translate",
            ),
            (
                JobKind::Summarize {
                    text: TextRef::Inline("hi".into()),
                    style: SummaryStyle::Bullets,
                    instruction: None,
                },
                "SENTINEL-summarize",
            ),
            (
                JobKind::Refine {
                    text: TextRef::Inline("hi".into()),
                    instruction: None,
                },
                "SENTINEL-refine",
            ),
        ];
        for (kind, sentinel) in cases {
            let assembled =
                build_chat_messages(&registry, &Job::new(kind, JobOrigin::FloatingMenu));
            assert_eq!(assembled.messages[0].role, "system");
            assert_eq!(
                assembled.messages[0].content, sentinel,
                "这条能力的 system 提示词没走注册表——它还在从代码里取字面量"
            );
            assert_eq!(assembled.prompt_version, 42, "上报版本必须是合成时那一版");
            assert_eq!(
                assembled.prompt_variant.as_deref(),
                Some("terse"),
                "变体与版本必须同一次取齐，账本按两个键归因"
            );
        }

        // 对话能力的 system 提示词来自角色预设（同一注册表的 chat 域），故在此一并钉住。
        let roles = crate::builtin_chat_presets(&registry);
        assert!(
            roles
                .iter()
                .all(|p| p.system_prompt.as_deref().is_some_and(|s| !s.is_empty())),
            "对话角色预设必须从注册表取到 system 提示词"
        );
    }

    #[test]
    fn job_memory_joins_the_capability_prompt_as_one_leading_system() {
        let registry = bundled();
        let refine = |memory: Option<&str>| {
            let mut job = Job::new(
                JobKind::Refine {
                    text: TextRef::Inline("原文".into()),
                    instruction: Some(crate::Instruction::raw("按要求改写")),
                },
                JobOrigin::FloatingMenu,
            );
            job.options.background = memory.map(str::to_owned);
            build_chat_messages(&registry, &job).messages
        };
        let plain = refine(None);
        let with = refine(Some("MEMORY-BLOCK"));
        assert_eq!(with.iter().filter(|m| m.role == "system").count(), 1);
        assert_eq!(
            with[0].content,
            format!("{}\n\nMEMORY-BLOCK", plain[0].content)
        );
        assert_eq!(with[1..], plain[1..]);
        assert!(!plain[0].content.contains("MEMORY-BLOCK"));
    }

    #[test]
    fn chat_sends_exactly_one_leading_system_for_every_combination() {
        use crate::{ChatMessage, ChatRole};
        let msg = |role, text: &str| ChatMessage::new(role, text);
        let history = [
            msg(ChatRole::User, "q1"),
            msg(ChatRole::Assistant, "a1"),
            msg(ChatRole::User, "q2"),
        ];
        // 预设 / 记忆 / 摘录三段 system 的全部组合（对话会话按这个顺序插在历史之前）。
        for mask in 0u8..8 {
            let blocks: Vec<&str> = [(1, "preset"), (2, "memory"), (4, "grounding")]
                .into_iter()
                .filter(|(bit, _)| mask & bit != 0)
                .map(|(_, text)| text)
                .collect();
            let mut messages: Vec<ChatMessage> =
                blocks.iter().map(|t| msg(ChatRole::System, t)).collect();
            messages.extend(history.iter().cloned());
            let job = Job::new(
                JobKind::Chat {
                    messages,
                    tools: Vec::new(),
                },
                JobOrigin::Chat,
            );
            let sent = build_chat_messages(&bundled(), &job).messages;
            let systems = sent.iter().filter(|m| m.role == "system").count();
            assert_eq!(systems, usize::from(!blocks.is_empty()), "mask {mask}");
            if !blocks.is_empty() {
                assert_eq!(sent[0].content, blocks.join("\n\n"), "mask {mask}");
            }
            let tail: Vec<&str> = sent
                .iter()
                .skip(usize::from(!blocks.is_empty()))
                .map(|m| m.content.as_str())
                .collect();
            assert_eq!(tail, ["q1", "a1", "q2"], "mask {mask}");
        }
    }

    #[test]
    fn a_system_message_behind_the_history_moves_to_the_front() {
        use crate::{ChatMessage, ChatRole};
        let job = Job::new(
            JobKind::Chat {
                messages: vec![
                    ChatMessage::new(ChatRole::System, "a"),
                    ChatMessage::new(ChatRole::User, "q"),
                    ChatMessage::new(ChatRole::System, "b"),
                ],
                tools: Vec::new(),
            },
            JobOrigin::Chat,
        );
        let sent = build_chat_messages(&bundled(), &job).messages;
        let roles: Vec<&str> = sent.iter().map(|m| m.role.as_str()).collect();
        assert_eq!(roles, ["system", "user"]);
        assert_eq!(sent[0].content, "a\n\nb");
    }

    #[test]
    fn translate_job_builds_system_plus_user() {
        let job = Job::new(
            JobKind::Translate {
                text: TextRef::Inline("hello".into()),
                source: None,
                target: Lang::from("zh"),
                instruction: None,
                template: None,
            },
            JobOrigin::PopupTranslate,
        );
        let msgs = build_chat_messages(&bundled(), &job).messages;
        assert_eq!(msgs.len(), 2);
        assert_eq!(msgs[0].role, "system");
        // 语言全称（非 BCP-47 代码），且强制整段输出为目标语言。
        assert!(msgs[0].content.contains("Chinese"));
        assert!(msgs[0].content.contains("MUST be written in Chinese"));
        assert_eq!(msgs[1].role, "user");
        assert!(msgs[1].content.contains("hello"));
    }

    #[test]
    fn translate_job_appends_synthesized_instruction() {
        // A1：合成的风格指令落入 Translate.instruction，provider 渲染时附加。
        let job = Job::new(
            JobKind::Translate {
                text: TextRef::Inline("hello".into()),
                source: None,
                target: Lang::from("zh"),
                instruction: Some(crate::Instruction::raw("Slack casual tone")),
                template: None,
            },
            JobOrigin::PopupTranslate,
        );
        let msgs = build_chat_messages(&bundled(), &job).messages;
        assert!(msgs[0].content.contains("Slack casual tone"));
        assert!(msgs[0].content.contains("Chinese"));
    }

    #[test]
    fn translate_job_declares_source_language_when_known() {
        let job = Job::new(
            JobKind::Translate {
                text: TextRef::Inline("你好".into()),
                source: Some(Lang::from("zh")),
                target: Lang::from("en"),
                instruction: None,
                template: None,
            },
            JobOrigin::Recording,
        );
        let msgs = build_chat_messages(&bundled(), &job).messages;
        assert!(msgs[0].content.contains("into English"));
        assert!(msgs[0].content.contains("source text is in Chinese"));
    }

    #[test]
    fn translate_job_treats_questions_as_text_not_chat_turns() {
        let job = Job::new(
            JobKind::Translate {
                text: TextRef::Inline("how are you".into()),
                source: Some(Lang::from("en")),
                target: Lang::from("zh"),
                instruction: None,
                template: None,
            },
            JobOrigin::PopupTranslate,
        );

        let msgs = build_chat_messages(&bundled(), &job).messages;
        assert!(
            msgs[0].content.contains("Do not answer questions"),
            "translate prompt must prevent small chat models from replying to short question-like input"
        );
        assert!(
            msgs[1].content.contains("Text to translate"),
            "translate input must be task-wrapped instead of sent as a raw chat turn"
        );
        assert!(
            msgs[1].content.contains("how are you"),
            "wrapped translate input must preserve the original text"
        );
        assert_ne!(msgs[1], user("how are you"));
    }

    #[test]
    fn summarize_job_appends_language_instruction() {
        let job = Job::new(
            JobKind::Summarize {
                text: TextRef::Inline("hello".into()),
                style: crate::SummaryStyle::Bullets,
                instruction: Some(crate::Instruction::raw("Write the summary in zh.")),
            },
            JobOrigin::FloatingMenu,
        );

        let msgs = build_chat_messages(&bundled(), &job).messages;
        assert!(msgs[0].content.contains("Write the summary in zh."));
        assert!(msgs[0].content.contains("Output only the summary"));
    }

    #[test]
    fn transcribe_job_yields_no_messages() {
        let job = Job::new(
            JobKind::Transcribe {
                audio: crate::AudioRef::Stream(crate::StreamId::new()),
                lang_hint: None,
                initial_prompt: None,
            },
            JobOrigin::Recording,
        );
        assert!(build_chat_messages(&bundled(), &job).messages.is_empty());
    }

    #[test]
    fn faithful_summarize_uses_the_instruction_verbatim_as_system_prompt() {
        // 整理稿（忠实改写）与「Summarize … concisely」正面相冲：外层前缀一旦套上，
        // 本地小模型多半听外层的，整理稿被静默做成另一份摘要。本测试锁住 Faithful 档
        // 的 system prompt **恰好等于** instruction。
        // 用例自造一句（不抄注册表里的整理稿模板——抄进用例等于允许它被抄回实现里，
        // 单一事实源门禁按整句指纹判红）。
        let instruction = "Turn this part of a transcript into clean Chinese prose. \
                           This is a rewrite, NOT a summary.";
        let job = Job::new(
            JobKind::Summarize {
                text: TextRef::Inline("原文".into()),
                style: SummaryStyle::Faithful,
                instruction: Some(crate::Instruction::raw(instruction)),
            },
            JobOrigin::Distill,
        );
        let messages = build_chat_messages(&bundled(), &job).messages;
        assert_eq!(messages[0].role, "system");
        assert_eq!(messages[0].content, instruction);
        assert!(!messages[0].content.contains("concisely"));
        assert!(!messages[0].content.contains("Output only the summary"));

        // 其余档维持前缀：悬浮菜单传的是"Write the summary in zh."这类半句片段，
        // 靠前缀撑起语义——一刀切替换会砸到它们。
        let brief = Job::new(
            JobKind::Summarize {
                text: TextRef::Inline("原文".into()),
                style: SummaryStyle::Bullets,
                instruction: Some(crate::Instruction::raw("Write the summary in zh.")),
            },
            JobOrigin::FloatingMenu,
        );
        let registry = bundled();
        let brief_messages = build_chat_messages(&registry, &brief).messages;
        // 期望值从注册表现取——把模板抄进用例里，等于允许它也被抄回实现里。
        let prefix = registry
            .template(crate::PromptScope::Summarize, "system")
            .expect("随包有摘要 system 模板");
        let prefix = prefix.split("{instruction}").next().unwrap().to_owned();
        assert!(brief_messages[0].content.starts_with(prefix.trim_end()));
        assert!(brief_messages[0]
            .content
            .contains("Write the summary in zh."));
    }
}
