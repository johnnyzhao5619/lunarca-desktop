//! 运行方式（ADR-193）：一项文本任务此刻先去本机还是云端、能不能外发。
//!
//! 输入有四样——用户选的档、服务端下发的任务表、账户这一期的额度状态、套餐开没开「云端 /
//! 自定义」——答案只有 [`ComputePolicy::placement`] 一处。路由与「这项任务此刻在不在服务端」的
//! 界面判据读同一个函数；各写一份，屏幕说的与字节去向就会分叉。

use crate::{Capability, JobOrigin};
use serde::{Deserialize, Serialize};

/// 一次推理属于哪类任务。线上取值与服务端 `ip_domain::ComputeTask` 逐字一致。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeTask {
    /// 短翻译、润色：用户选了一小段、等着就地出结果。
    Quick,
    /// 停录后的二次翻译。
    SecondPass,
    /// 自动打标签。
    Tagging,
    /// 其余：对话、总结、实时转译、整篇翻译。
    Interactive,
}

impl ComputeTask {
    /// 全部取值（供遍历与守护测试）。
    pub const ALL: [Self; 4] = [
        Self::Quick,
        Self::SecondPass,
        Self::Tagging,
        Self::Interactive,
    ];

    /// 线上取值（跨仓契约，逐条写死）。
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Quick => "quick",
            Self::SecondPass => "second_pass",
            Self::Tagging => "tagging",
            Self::Interactive => "interactive",
        }
    }

    /// 任务归类：来源 × 能力 × 输入长度。
    ///
    /// 只按来源分不够：[`JobOrigin::FloatingMenu`] 同时承载整篇总结、表格填列与创作发布，
    /// 所以「短任务」还要求能力是翻译或措辞、输入是短的。
    ///
    /// **`JobOrigin` 穷尽 match、不写 `_ =>`**：新增来源必须在这里显式归类。
    #[must_use]
    pub fn of(
        capability: Capability,
        origin: JobOrigin,
        input_chars: usize,
        quick_max_chars: usize,
    ) -> Self {
        let short_text = matches!(capability, Capability::Translate | Capability::Refine)
            && input_chars <= quick_max_chars;
        match origin {
            JobOrigin::PopupTranslate
            | JobOrigin::FloatingMenu
            | JobOrigin::VoiceInput
            | JobOrigin::VoiceClone
                if short_text =>
            {
                Self::Quick
            }
            JobOrigin::SecondPass => Self::SecondPass,
            JobOrigin::GraphTags => Self::Tagging,
            JobOrigin::PopupTranslate
            | JobOrigin::FloatingMenu
            | JobOrigin::VoiceInput
            // 实时转译要跟上语速，且与本机转写抢内存。
            | JobOrigin::Recording
            | JobOrigin::Batch
            | JobOrigin::Cli
            | JobOrigin::SelfCheck
            | JobOrigin::Chat
            | JobOrigin::Screenshot
            | JobOrigin::Distill
            | JobOrigin::Settle
            | JobOrigin::Ingest
            | JobOrigin::Embed
            | JobOrigin::Checkup
            | JobOrigin::VoiceClone => Self::Interactive,
        }
    }
}

/// 走任务表的那几种能力（文本生成）；其余能力各有自己的去向判据。
#[must_use]
pub const fn is_text_task(capability: Capability) -> bool {
    matches!(
        capability,
        Capability::Translate
            | Capability::Refine
            | Capability::Chat
            | Capability::Summarize
            | Capability::Custom
    )
}

/// 先走哪边。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComputeSide {
    /// 本机。
    Local,
    /// 云端。
    Cloud,
}

/// 任务表里的一行。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPlacement {
    /// 平时先走哪边。
    pub prefer: ComputeSide,
    /// 账户这一期用过 80% 之后先走哪边。
    pub after_80: ComputeSide,
    /// 这类任务在本机由哪些模型做（目录条目 id，按先后取第一个已装的）。缺省 = 已装的哪个都行；
    /// 给了而一个都没装（含空列表）时，云端额度用完就等恢复，不交给别的本机模型（ADR-193 ③）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub local_models: Option<Vec<String>>,
}

/// 四类任务各一行。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskPlacements {
    /// [`ComputeTask::Quick`]。
    pub quick: TaskPlacement,
    /// [`ComputeTask::SecondPass`]。
    pub second_pass: TaskPlacement,
    /// [`ComputeTask::Tagging`]。
    pub tagging: TaskPlacement,
    /// [`ComputeTask::Interactive`]。
    pub interactive: TaskPlacement,
}

/// 任务表（权益 `compute.policy`，运营在控制台改）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TaskTable {
    /// 不超过这么多字的翻译与措辞算短任务。
    pub quick_max_chars: u32,
    /// 逐类的分配。
    pub tasks: TaskPlacements,
}

impl TaskTable {
    /// 一类任务的那一行。
    #[must_use]
    pub const fn row(&self, task: ComputeTask) -> &TaskPlacement {
        match task {
            ComputeTask::Quick => &self.tasks.quick,
            ComputeTask::SecondPass => &self.tasks.second_pass,
            ComputeTask::Tagging => &self.tasks.tagging,
            ComputeTask::Interactive => &self.tasks.interactive,
        }
    }
}

impl Default for TaskTable {
    /// 取不到下发的那份时用它，与服务端 `cp_domain::ComputePolicy::default` 同值。
    /// 1,000 字取自本机对话模型上下文窗的下限 4,096 token：等长输出加提示词放得下。
    fn default() -> Self {
        let always = |side, local_models: Option<&[&str]>| TaskPlacement {
            prefer: side,
            after_80: side,
            local_models: local_models.map(|ids| ids.iter().map(|id| (*id).to_owned()).collect()),
        };
        // 本机做二次翻译只有 Qwen3.5 4B 过线，打标签都没过（2026-12-17 评测，ADR-193 ④）。
        Self {
            quick_max_chars: 1_000,
            tasks: TaskPlacements {
                quick: always(ComputeSide::Local, None),
                second_pass: always(ComputeSide::Cloud, Some(&["qwen3.5-4b-q4_k_m-gguf"])),
                tagging: always(ComputeSide::Cloud, Some(&[])),
                interactive: always(ComputeSide::Cloud, None),
            },
        }
    }
}

/// 用户选的运行方式。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComputeMode {
    /// 内容不发往云端。与「严格本地模式」不同——那是隐私闸（拦一切出站），这是算力偏好。
    Local,
    /// 按任务表在两边分配。
    #[default]
    Auto,
    /// 都由云端做，断网时本机接手。按套餐开放。
    Cloud,
    /// 按任务类各选一边。按套餐开放。
    Custom,
}

impl ComputeMode {
    /// 设置里的取值。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Local => "local",
            Self::Auto => "auto",
            Self::Cloud => "cloud",
            Self::Custom => "custom",
        }
    }

    /// 认不出的值落到「本机」而不是「自动」：读不懂用户的选择时，不能让内容开始外发。
    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "auto" => Self::Auto,
            "cloud" => Self::Cloud,
            "custom" => Self::Custom,
            _ => Self::Local,
        }
    }
}

/// 「自定义」里一类任务的选择。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CustomChoice {
    /// 跟「自动」一样按任务表。
    #[default]
    Auto,
    /// 只在本机。
    Local,
    /// 先走云端。
    Cloud,
}

impl CustomChoice {
    /// 认不出的值同样落到「本机」，理由见 [`ComputeMode::parse`]。
    #[must_use]
    pub fn parse(value: &str) -> Self {
        match value {
            "auto" => Self::Auto,
            "cloud" => Self::Cloud,
            _ => Self::Local,
        }
    }
}

/// 「自定义」的三格。后台那两类合成一格「录音整理」：分开只会多一个没人分得清的选择。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CustomChoices {
    /// 翻译与润色（短任务）。
    pub quick: CustomChoice,
    /// 录音整理：二次翻译、自动打标签。
    pub organize: CustomChoice,
    /// 对话与总结。
    pub interactive: CustomChoice,
}

impl CustomChoices {
    const fn of(&self, task: ComputeTask) -> CustomChoice {
        match task {
            ComputeTask::Quick => self.quick,
            ComputeTask::SecondPass | ComputeTask::Tagging => self.organize,
            ComputeTask::Interactive => self.interactive,
        }
    }
}

/// 一项任务此刻的去向。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// 不许外发：用户选的，或云端额度用完。
    LocalOnly,
    /// 先在本机；本机没有这条腿、或本机链路不可达，就交给云端。
    LocalFirst,
    /// 先交给云端；云端不可达，或以额度为由拒绝，就回到本机。
    CloudFirst,
}

/// 这一次没按平常的去向走的原因。落库与界面文案都按它的稳定串取。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RouteReason {
    /// 电脑过热，系统已经在降速。
    Heat,
    /// 开着低电量模式，或用电池且电量低。
    LowPower,
    /// 本机已有一件没做完。
    Occupied,
    /// 云端额度用完。
    QuotaExhausted,
    /// 先去的那一侧接不上或做不了，换了另一侧。
    Fallback,
}

impl RouteReason {
    /// 全部取值（供遍历与守护测试）。
    pub const ALL: [Self; 5] = [
        Self::Heat,
        Self::LowPower,
        Self::Occupied,
        Self::QuotaExhausted,
        Self::Fallback,
    ];

    /// 落库用的稳定串（进 `usage.sqlite`，逐条写死）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Heat => "heat",
            Self::LowPower => "low_power",
            Self::Occupied => "occupied",
            Self::QuotaExhausted => "quota_exhausted",
            Self::Fallback => "fallback",
        }
    }

    /// 读回；认不出的按没说处理。
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|reason| reason.as_str() == value)
    }
}

/// 选路要看的全部事实。设置一侧由设置写，账户一侧由服务端的答复写，负载一侧由本机写。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ComputePolicy {
    /// 用户选的档。
    pub mode: ComputeMode,
    /// 「自定义」的三格。
    pub custom: CustomChoices,
    /// 账户一侧的事实。
    pub account: AccountCompute,
    /// 这台电脑此刻为什么忙；`None` = 不忙。只影响先去本机的任务（ADR-193 ⑤）。
    pub busy: Option<RouteReason>,
}

/// 一组能力的云端额度为什么用完了（服务端判，`GET /v1/usage` 的 `inference`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExhaustedReason {
    /// 订阅额度与流量包都不够。
    Quota,
    /// 到了用户自设的本月预付上限。
    SpendCap,
    /// 免费额度待验证。
    FreeQuotaWithheld,
}

/// 账户一侧的事实（`GET /v1/usage` 与权益）。没登录、还没取到时是默认值。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AccountCompute {
    /// 套餐开没开「云端」「自定义」。`None` = 还没取到，先按用户选的走（不替他降档）。
    pub cloud_modes: Option<bool>,
    /// 任务表。
    pub table: TaskTable,
    /// 文本额度用过 80%。
    pub past_80: bool,
    /// 文本（对话、翻译、总结、润色、嵌入）的云端额度用完。
    pub text_exhausted: Option<ExhaustedReason>,
    /// 转写的云端额度用完。
    pub transcription_exhausted: Option<ExhaustedReason>,
}

impl ComputePolicy {
    /// 实际生效的档：套餐没开「云端」时它按「自动」走。
    #[must_use]
    pub const fn effective_mode(&self) -> ComputeMode {
        match self.mode {
            ComputeMode::Cloud if matches!(self.account.cloud_modes, Some(false)) => {
                ComputeMode::Auto
            }
            mode => mode,
        }
    }

    /// 一项文本任务此刻的去向。本机忙时，先去本机的改为先去云端；只许在本机的不受影响。
    #[must_use]
    pub const fn placement(&self, task: ComputeTask) -> Placement {
        match self.placement_at_rest(task) {
            Placement::LocalFirst if self.moved_by_load(task).is_some() => Placement::CloudFirst,
            placement => placement,
        }
    }

    /// 本机忙是否让这类任务立刻改道。后台那两类没人等着：由队列先让它们等，等够了再由调用方
    /// 标明改道（`RoutingHint::reason`），不在半途逐句换边。
    const fn moved_by_load(&self, task: ComputeTask) -> Option<RouteReason> {
        match task {
            ComputeTask::Quick | ComputeTask::Interactive => self.busy,
            ComputeTask::SecondPass | ComputeTask::Tagging => None,
        }
    }

    /// 这台电脑自身的状况（过热、电量低）。「前面还有一件」不算：后台任务排在它后面即可。
    #[must_use]
    pub fn strained(&self) -> Option<RouteReason> {
        self.busy.filter(|reason| *reason != RouteReason::Occupied)
    }

    /// 不看本机忙不忙时的去向。
    #[must_use]
    pub const fn placement_at_rest(&self, task: ComputeTask) -> Placement {
        if self.account.text_exhausted.is_some() {
            return Placement::LocalOnly;
        }
        // 套餐没开「自定义」时，标为本机的仍只在本机，其余回到自动——降档不能让原来不外发的
        // 内容开始外发（ADR-193 ①）。
        let allowed = !matches!(self.account.cloud_modes, Some(false));
        match self.effective_mode() {
            ComputeMode::Local => Placement::LocalOnly,
            ComputeMode::Auto => self.by_table(task),
            ComputeMode::Cloud => Placement::CloudFirst,
            ComputeMode::Custom => match self.custom.of(task) {
                CustomChoice::Local => Placement::LocalOnly,
                CustomChoice::Cloud if allowed => Placement::CloudFirst,
                CustomChoice::Cloud | CustomChoice::Auto => self.by_table(task),
            },
        }
    }

    const fn by_table(&self, task: ComputeTask) -> Placement {
        let row = self.account.table.row(task);
        let side = if self.account.past_80 {
            row.after_80
        } else {
            row.prefer
        };
        match side {
            ComputeSide::Local => Placement::LocalFirst,
            ComputeSide::Cloud => Placement::CloudFirst,
        }
    }

    /// 一项文本任务此刻因为什么没去平常的那一侧；`None` = 就在平常的那一侧。
    #[must_use]
    pub fn diverted(&self, task: ComputeTask) -> Option<RouteReason> {
        if self.account.text_exhausted.is_some() {
            return self
                .cloud_first_when_funded(task)
                .then_some(RouteReason::QuotaExhausted);
        }
        self.moved_by_load(task)
            .filter(|_| self.placement_at_rest(task) == Placement::LocalFirst)
    }

    /// 云端额度用完时等它恢复、不交给随便哪个本机模型的那类任务（ADR-193 ③）：任务表给这一行
    /// 限定了本机模型（[`TaskPlacement::local_models`]）。限定的模型装着时由调用方交给它，不等；
    /// 任务表把它排到本机、或用户选了本机的也不等。
    #[must_use]
    pub fn waits_for_quota(&self, task: ComputeTask) -> bool {
        self.account.table.row(task).local_models.is_some() && self.cloud_first_when_funded(task)
    }

    fn cloud_first_when_funded(&self, task: ComputeTask) -> bool {
        let mut funded = self.clone();
        funded.account.text_exhausted = None;
        funded.placement_at_rest(task) == Placement::CloudFirst
    }

    /// 转写此刻可否交给云端（音频外发的同意另判）。
    #[must_use]
    pub const fn transcription_may_leave(&self) -> bool {
        !matches!(self.mode, ComputeMode::Local) && self.account.transcription_exhausted.is_none()
    }

    /// 一次调用此刻的去向：文本看任务表，其余能力各有自己的判据，这里只答能不能外发。
    #[must_use]
    pub fn placement_for(&self, capability: Capability, task: ComputeTask) -> Placement {
        let may_leave = match capability {
            Capability::Translate
            | Capability::Refine
            | Capability::Chat
            | Capability::Summarize
            | Capability::Custom => return self.placement(task),
            Capability::Transcribe => self.transcription_may_leave(),
            Capability::Embed => {
                self.mode != ComputeMode::Local && self.account.text_exhausted.is_none()
            }
            // 合成额度用完不因此交给本机（PRD-22-068）：照常请求，由服务端说不够。
            Capability::Speak | Capability::Ocr | Capability::Diarize => {
                self.mode != ComputeMode::Local
            }
        };
        if may_leave {
            Placement::CloudFirst
        } else {
            Placement::LocalOnly
        }
    }

    /// 这项能力此刻因额度用完只能在本机做。`None` = 额度没挡着它。
    #[must_use]
    pub const fn exhausted_for(&self, capability: Capability) -> Option<ExhaustedReason> {
        match capability {
            Capability::Translate
            | Capability::Refine
            | Capability::Chat
            | Capability::Summarize
            | Capability::Custom
            | Capability::Embed => self.account.text_exhausted,
            Capability::Transcribe => self.account.transcription_exhausted,
            Capability::Speak | Capability::Ocr | Capability::Diarize => None,
        }
    }

    /// 把一项任务归类；短任务的上限取自任务表。
    #[must_use]
    pub fn task_of(&self, capability: Capability, origin: JobOrigin, chars: usize) -> ComputeTask {
        ComputeTask::of(
            capability,
            origin,
            chars,
            self.account.table.quick_max_chars as usize,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// **每个来源都被显式回答**（表逐字来自 TDD-01 §2.1c）。
    #[test]
    fn every_origin_has_a_task_class() {
        let quick = [
            JobOrigin::PopupTranslate,
            JobOrigin::FloatingMenu,
            JobOrigin::VoiceInput,
            JobOrigin::VoiceClone,
        ];
        for origin in JobOrigin::ALL {
            let otherwise = match origin {
                JobOrigin::SecondPass => ComputeTask::SecondPass,
                JobOrigin::GraphTags => ComputeTask::Tagging,
                _ => ComputeTask::Interactive,
            };
            for capability in Capability::ALL {
                let short = quick.contains(&origin)
                    && matches!(capability, Capability::Translate | Capability::Refine);
                let want = if short { ComputeTask::Quick } else { otherwise };
                assert_eq!(
                    ComputeTask::of(capability, origin, 10, 10),
                    want,
                    "{origin:?} {capability:?}"
                );
                // 超过上限就不是短任务，哪怕来源是交互式的。
                assert_eq!(
                    ComputeTask::of(capability, origin, 11, 10),
                    otherwise,
                    "{origin:?} {capability:?}"
                );
            }
        }
    }

    /// 线上那份 JSON 就是服务端默认值的样子；多出来的键（服务端先升）不让整张表作废。
    #[test]
    fn the_delivered_table_parses() {
        let cell = r#"{"prefer":"cloud","after_80":"cloud""#;
        let wire = format!(
            r#"{{"quick_max_chars":1000,"later":1,"tasks":{{"quick":{{"prefer":"local","after_80":"local"}},"second_pass":{cell},"local_models":["qwen3.5-4b-q4_k_m-gguf"]}},"tagging":{cell},"local_models":[]}},"interactive":{cell}}}}}}}"#
        );
        assert_eq!(
            serde_json::from_str::<TaskTable>(&wire).unwrap(),
            TaskTable::default()
        );
    }

    fn policy(mode: ComputeMode) -> ComputePolicy {
        ComputePolicy {
            mode,
            ..ComputePolicy::default()
        }
    }

    #[test]
    fn each_mode_places_tasks() {
        use ComputeTask::{Interactive, Quick};
        assert_eq!(
            policy(ComputeMode::Auto).placement(Quick),
            Placement::LocalFirst
        );
        assert_eq!(
            policy(ComputeMode::Auto).placement(Interactive),
            Placement::CloudFirst
        );
        for task in ComputeTask::ALL {
            assert_eq!(
                policy(ComputeMode::Local).placement(task),
                Placement::LocalOnly
            );
            assert_eq!(
                policy(ComputeMode::Cloud).placement(task),
                Placement::CloudFirst
            );
        }
        let mut custom = policy(ComputeMode::Custom);
        custom.custom = CustomChoices {
            quick: CustomChoice::Cloud,
            organize: CustomChoice::Local,
            interactive: CustomChoice::Auto,
        };
        assert_eq!(custom.placement(Quick), Placement::CloudFirst);
        assert_eq!(
            custom.placement(ComputeTask::SecondPass),
            Placement::LocalOnly
        );
        assert_eq!(custom.placement(ComputeTask::Tagging), Placement::LocalOnly);
        assert_eq!(custom.placement(Interactive), Placement::CloudFirst);
    }

    /// 额度用完压过任何一档，且只压它自己那一组能力。
    #[test]
    fn an_exhausted_quota_keeps_text_on_the_device_in_every_mode() {
        for mode in [ComputeMode::Auto, ComputeMode::Cloud, ComputeMode::Custom] {
            let mut p = policy(mode);
            p.account.text_exhausted = Some(ExhaustedReason::Quota);
            for task in ComputeTask::ALL {
                assert_eq!(p.placement(task), Placement::LocalOnly, "{mode:?}");
            }
            assert!(p.transcription_may_leave());
            p.account.transcription_exhausted = Some(ExhaustedReason::Quota);
            assert!(!p.transcription_may_leave());
        }
        assert!(!policy(ComputeMode::Local).transcription_may_leave());
    }

    /// 二次翻译与打标签等额度恢复；用户选了本机、任务表排到本机的不等。
    #[test]
    fn background_text_waits_for_quota_unless_it_belongs_on_the_device() {
        let waits = |p: &ComputePolicy| ComputeTask::ALL.map(|task| p.waits_for_quota(task));
        let mut p = policy(ComputeMode::Auto);
        p.account.text_exhausted = Some(ExhaustedReason::Quota);
        assert_eq!(waits(&p), [false, true, true, false]);
        p.account.past_80 = true;
        p.account.table.tasks.tagging.after_80 = ComputeSide::Local;
        assert_eq!(waits(&p), [false, true, false, false]);
        // 等不等看任务表有没有限定本机模型，不按任务类写死。
        let mut q = p.clone();
        q.account.table.tasks.second_pass.local_models = None;
        q.account.table.tasks.interactive.local_models = Some(vec!["m".into()]);
        assert_eq!(waits(&q), [false, false, false, true]);
        p.mode = ComputeMode::Custom;
        p.custom.organize = CustomChoice::Local;
        assert_eq!(waits(&p), [false; 4]);
        assert_eq!(waits(&policy(ComputeMode::Local)), [false; 4]);
    }

    /// 合成不因额度用完改道；嵌入跟文本走。
    #[test]
    fn exhaustion_reaches_embedding_but_not_speech() {
        let mut p = policy(ComputeMode::Auto);
        p.account.text_exhausted = Some(ExhaustedReason::SpendCap);
        let of = |p: &ComputePolicy, c| p.placement_for(c, ComputeTask::Interactive);
        assert_eq!(of(&p, Capability::Embed), Placement::LocalOnly);
        assert_eq!(of(&p, Capability::Speak), Placement::CloudFirst);
        assert_eq!(of(&p, Capability::Transcribe), Placement::CloudFirst);
        assert_eq!(p.exhausted_for(Capability::Speak), None);
        p.mode = ComputeMode::Local;
        assert_eq!(of(&p, Capability::Speak), Placement::LocalOnly);
    }

    /// 80% 之后换另一列；只对按表分配的任务生效。
    #[test]
    fn past_eighty_percent_reads_the_other_column() {
        let mut p = policy(ComputeMode::Auto);
        p.account.table.tasks.tagging.after_80 = ComputeSide::Local;
        assert_eq!(p.placement(ComputeTask::Tagging), Placement::CloudFirst);
        p.account.past_80 = true;
        assert_eq!(p.placement(ComputeTask::Tagging), Placement::LocalFirst);
        p.mode = ComputeMode::Cloud;
        assert_eq!(p.placement(ComputeTask::Tagging), Placement::CloudFirst);
    }

    /// **降档不放宽外发**：套餐收回之后，原来不外发的任务一项都不会开始外发。
    #[test]
    fn losing_the_plan_never_starts_sending_what_stayed_local() {
        let choices = [CustomChoice::Auto, CustomChoice::Local, CustomChoice::Cloud];
        for mode in [
            ComputeMode::Local,
            ComputeMode::Auto,
            ComputeMode::Cloud,
            ComputeMode::Custom,
        ] {
            for choice in choices {
                let mut p = policy(mode);
                p.custom = CustomChoices {
                    quick: choice,
                    organize: choice,
                    interactive: choice,
                };
                p.account.cloud_modes = Some(true);
                let before = ComputeTask::ALL.map(|t| p.placement(t));
                p.account.cloud_modes = Some(false);
                for (task, before) in ComputeTask::ALL.into_iter().zip(before) {
                    if before == Placement::LocalOnly {
                        assert_eq!(
                            p.placement(task),
                            Placement::LocalOnly,
                            "{mode:?} {choice:?}"
                        );
                    }
                }
            }
        }
        let mut cloud = policy(ComputeMode::Cloud);
        cloud.account.cloud_modes = Some(false);
        assert_eq!(cloud.placement(ComputeTask::Quick), Placement::LocalFirst);
    }

    /// 读不懂的设置值按「本机」，不按「自动」。
    #[test]
    fn an_unreadable_mode_stays_local() {
        for mode in [
            ComputeMode::Local,
            ComputeMode::Auto,
            ComputeMode::Cloud,
            ComputeMode::Custom,
        ] {
            assert_eq!(ComputeMode::parse(mode.as_str()), mode);
        }
        assert_eq!(ComputeMode::parse("by_task"), ComputeMode::Local);
        assert_eq!(CustomChoice::parse("?"), CustomChoice::Local);
    }

    #[test]
    fn a_busy_computer_moves_only_local_first_tasks() {
        use ComputeTask::{Interactive, Quick};
        let busy = |mode| ComputePolicy {
            busy: Some(RouteReason::Heat),
            ..policy(mode)
        };
        let auto = busy(ComputeMode::Auto);
        assert_eq!(auto.placement(Quick), Placement::CloudFirst);
        assert_eq!(auto.diverted(Quick), Some(RouteReason::Heat));
        assert_eq!(auto.diverted(Interactive), None, "本来就先去云端");

        // 后台任务不在这里改道：它们先等。
        let mut after_80 = auto.clone();
        after_80.account.table.tasks.tagging.prefer = ComputeSide::Local;
        assert_eq!(
            after_80.placement(ComputeTask::Tagging),
            Placement::LocalFirst
        );

        let local = busy(ComputeMode::Local);
        assert_eq!(local.placement(Quick), Placement::LocalOnly);
        assert_eq!(local.diverted(Quick), None);

        // 额度用完：忙也留在本机；只有平常去云端的那些才算改道。
        let mut spent = auto;
        spent.account.text_exhausted = Some(ExhaustedReason::Quota);
        assert_eq!(spent.placement(Quick), Placement::LocalOnly);
        assert_eq!(spent.diverted(Quick), None);
        assert_eq!(
            spent.diverted(Interactive),
            Some(RouteReason::QuotaExhausted)
        );
    }

    #[test]
    fn route_reasons_round_trip() {
        for reason in RouteReason::ALL {
            assert_eq!(RouteReason::parse(reason.as_str()), Some(reason));
        }
    }
}
