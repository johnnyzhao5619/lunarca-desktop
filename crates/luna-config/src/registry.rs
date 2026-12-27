//! 设置注册表（**单一来源**，TDD-05 §7.1）。
//!
//! 所有设置项在此编译期登记于一处；§2.6 总表、设置 UI、导入导出、恢复默认、CI 一致性
//! 校验都消费同一份 `SETTINGS`，杜绝定义散落（DRY，呼应 ADR-001）。

use crate::value::SettingValue;

/// 配置归属层：决定写哪套存储 / 是否随同步走（TDD-05 §7.2）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingScope {
    /// 设备级（逐机本地，不随 Vault/同步）。
    Device,
    /// Vault 级（随 Vault / 未来 E2E 同步）。
    Vault,
}

impl SettingScope {
    /// 稳定序列化名（供 IPC / 导出消费，避免 `Debug` 格式漂移）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Device => "device",
            Self::Vault => "vault",
        }
    }
}

/// 默认值（const 友好，供 `static SETTINGS`）。
#[derive(Clone, Copy, Debug)]
pub enum SettingDefault {
    /// 布尔默认。
    Bool(bool),
    /// 整数默认。
    Int(i64),
    /// 字符串默认。
    Str(&'static str),
    /// 有序字符串列表默认（TDD-05 §7.5a）。
    StringList(&'static [&'static str]),
}

impl SettingDefault {
    /// 转为运行时取值。
    #[must_use]
    pub fn to_value(self) -> SettingValue {
        match self {
            Self::Bool(b) => SettingValue::Bool(b),
            Self::Int(i) => SettingValue::Int(i),
            Self::Str(s) => SettingValue::Str(s.to_owned()),
            Self::StringList(items) => {
                SettingValue::StringList(items.iter().map(|s| (*s).to_owned()).collect())
            }
        }
    }
}

/// 数值控件形态：连续调节走滑块，精确输入走步进器。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NumberStyle {
    /// 滑块（连续感知的量：语速、不透明度、帧率……）。
    Slider,
    /// 步进器（精确的计数：份数、行数、容量……）。
    Stepper,
}

impl NumberStyle {
    /// 稳定序列化名（供 IPC / 设置 UI 消费）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Slider => "slider",
            Self::Stepper => "stepper",
        }
    }
}

/// 枚举单选的控件形态：少量短选项并排成分段控件，一眼比对；其余走下拉。
///
/// **形态由注册表声明，不由前端按文案长度猜**：同一项的中英文标签长度不同，按字数
/// 猜会让同一个设置在两种语言下长成两种控件；而"这几个选项值不值得并排"是产品判断，
/// 与 [`NumberStyle`] 选滑块还是步进器同一层级，理应与选项集合写在同一处。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SelectStyle {
    /// 下拉（默认）：选项多、标签长、或只有在展开时才需要读全文。
    #[default]
    Dropdown,
    /// 分段控件：≤ 4 个短标签并排常显，当前档一眼可见（主题 / 录入方式 / 档位）。
    ///
    /// **判据认标签长度，不认选项个数**：四个标签里只要有一个是短语，分段控件就会换行
    /// 成两排——真机 2026-09-10 的「配色主题」（选项名里塞了「（暖调 + 月光金）」）与
    /// 英文字幕字号（"Extra large"）都是这么裂开的。长标签一律走 [`Dropdown`]。
    /// 上限由 `segmented_option_labels_stay_short` 按**中英两份真实文案**钉住。
    ///
    /// [`Dropdown`]: SelectStyle::Dropdown
    Segmented,
}

impl SelectStyle {
    /// 稳定序列化名（供 IPC / 设置 UI 消费）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Dropdown => "dropdown",
            Self::Segmented => "segmented",
        }
    }
}

/// 数值单位：**只声明语义**，显示格式（“%”/“秒”）由前端 i18n 决定（禁硬编码文案）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingUnit {
    /// 无单位（纯计数由 `Count` 表达，此项用于无量纲值）。
    None,
    /// 百分比（含 ×100 存储的比率，如 RTF 60 = 0.60×）。
    Percent,
    /// 秒。
    Second,
    /// 笔记历史版本数。
    Version,
}

impl SettingUnit {
    /// 稳定序列化名（供 IPC / 设置 UI 消费）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Percent => "percent",
            Self::Second => "second",
            Self::Version => "version",
        }
    }
}

/// 路径类设置的语义：决定校验规则与是否给系统目录选择器。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PathKind {
    /// 本机绝对目录（如模型存储根）——给「浏览…」原生选择器。
    AbsoluteDir,
    /// 本机绝对**文件**（如外部工具可执行文件路径）——「浏览…」须给文件选择器而非目录选择器。
    /// 与 [`Self::AbsoluteDir`] 分立是因为二者的原生对话框不同类：让用户在目录选择器里
    /// 指一个可执行文件是选不中的。
    AbsoluteFile,
    /// Vault 相对目录（归档/附件/模板目录）——拒绝绝对路径与 `..` 穿越。
    VaultRelativeDir,
    /// **Vault 根**：换库不是写一个字符串，而是重新绑定（建目录/挂媒体服务/装监听/重扫索引）。
    /// 前端据此走 `select_vault` 而非 `set_setting`，避免出现「路径改了但库没换」的半吊子状态。
    VaultRoot,
}

impl PathKind {
    /// 稳定序列化名。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::AbsoluteDir => "absolute_dir",
            Self::AbsoluteFile => "absolute_file",
            Self::VaultRelativeDir => "vault_relative_dir",
            Self::VaultRoot => "vault_root",
        }
    }
}

/// 模型槽位：定义在 [`luna_core::ModelSlot`]，此处原样再导出。
///
/// **它搬去 `luna-core` 是 ADR-083 ⑥ 的要求**：
/// 「路由泳道 → 槽位」是一张总映射（`luna_core::Job::model_slot`），设置层按槽位存分配、
/// 路由层按槽位解析 Provider，两处必须读同一个枚举。留在本 crate 的话路由层够不着它，
/// 于是那张表会被抄第二份——而抄出来的分叉表现是「设置页里的实时档在连上服务端之后
/// 悄悄失效」。设置层的调用点因这条再导出一个字节不改。
pub use luna_core::ModelSlot;

/// 文本设置的**取值格式**：写入前先归一化（[`normalize`]），再按格式校验（[`validate`]）。
/// 补得出确定结果的补而不拒；补不出来的当场拒，绝不静默存下一个用起来必错的值。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextFormat {
    /// 自由文本，不校验也不归一化。
    Free,
    /// 导出文件命名模板（PRD-11-007）：`{name}` / `{date}` / `{time}` / `{format}` / `{content}`
    /// 五个占位，语法与渲染都在 `luna_core::filename_template`（设置写入与导出用同一份）。
    ExportFilenameTemplate,
    /// 一段话（可以换行）：首尾空白去掉、换行统一成 `\n`，最多 `max_chars` 个字符。这是取值
    /// 契约，也决定前端给多行文本框（IPC 的 `multiline`）——一段话塞进单行框是看不全的。
    Paragraph {
        /// 最多几个字符（按 Unicode 字符计）。
        max_chars: usize,
    },
    /// 一个内容 id（[`luna_content_schema::ContentId`] 的字符白名单）：去首尾空白。取值是否
    /// 对应一份**此刻存在**的内容由用到它的地方判定（如主题注册表找不到就回落内置），这里只裁决
    /// 写法——id 的集合随用户导入而变，不能写成静态选项。
    ContentId,
}

/// 值归一化 —— **与 [`validate`] 同一批调用点，且必须先于它**。
///
/// 两个调用点：用户写入（`set_setting`）与配置文件加载。**两侧必须同一口径**——配置文件
/// 不是只有本应用写（用户手改、部署方 MDM 下发、排障直接编辑），那些入口写进来的
/// `10.0.0.62:8090` 与输入框里敲的完全一样，凭什么一个被补全、另一个被判非法丢弃？
/// 丢弃的后果还特别隐蔽：服务端地址无声变空，用户只看到"AI 又跑回这台设备上了"。
#[must_use]
pub fn normalize(spec: &SettingSpec, value: SettingValue) -> SettingValue {
    match spec.control {
        SettingControl::Text { format } => {
            let Some(text) = value.as_str() else {
                return value;
            };
            match format {
                TextFormat::Free => value,
                TextFormat::ExportFilenameTemplate => SettingValue::Str(text.trim().to_owned()),
                TextFormat::Paragraph { .. } => {
                    SettingValue::Str(text.replace("\r\n", "\n").trim().to_owned())
                }
                TextFormat::ContentId => SettingValue::Str(text.trim().to_owned()),
            }
        }
        // 有序开关列表写入前归一化到完整全集（ADR-087 ⑥「与注册表对齐」）：缺失的项按默认
        // 顺序补回、显隐取该选项的默认可见性（ADR-162 ①），重复只留首次、未知 id 丢弃、锁定项强制显示。落盘的值因此恒为完整
        // 全集；读取端（活动栏）对文件里的值再跑同一个函数，两边看到的是同一份。
        //
        // 这不是"把非法值洗成合法值"：这个控件的每一项都是**有限全集里的一位开关**，
        // 不存在"用户想写一个不在全集里的 id"这种合法意图——多出来的 id 只可能来自
        // 已退役的空间，少掉的只可能是新加的空间；两者都该由封闭定义域给答案（ADR-046：
        // 归一化不是兼容层）。
        SettingControl::OrderedToggleList {
            options,
            hidden_prefix,
            min_visible,
        } => {
            let Some(items) = value.as_string_list() else {
                return value;
            };
            SettingValue::StringList(
                resolve_ordered_toggle_list(options, hidden_prefix, min_visible, items)
                    .into_iter()
                    .map(|(id, visible)| toggle_token(hidden_prefix, id, visible))
                    .collect(),
            )
        }
        _ => value,
    }
}

/// 有序开关列表里的一个选项（PRD-07-003 / TDD-05 §7.5a）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ToggleOption {
    /// 稳定 id（设置值 token 的主体）。
    pub id: &'static str,
    /// 名字键（`ns:key`），设置控件直接 `t()`——指向该对象**已有的**那一个名字，不另起标签。
    pub label_key: &'static str,
    /// 锁定：可排序、不可关（锚点）。
    pub locked: bool,
    /// 默认是否显示：从未配置、或已存的值里缺了这一项（新加的选项）时取它。
    ///
    /// 新选项缺失时一律补成「显示」的话，默认隐藏的选项（如创作空间，ADR-162 ①）会在
    /// 已配置过布局的用户升级后自己冒出来——默认值只对新装生效，等于没有默认值。
    pub default_visible: bool,
}

/// 有序开关列表的 token：`<id>` = 显示，`<hidden_prefix><id>` = 隐藏。
#[must_use]
pub fn toggle_token(hidden_prefix: &str, id: &str, visible: bool) -> String {
    if visible {
        id.to_owned()
    } else {
        format!("{hidden_prefix}{id}")
    }
}

/// 有序开关列表的归一化（[`normalize`] 与读取端共用的唯一实现）：
/// 未知 id 丢弃、重复只留首次、锁定项强制显示、缺失的选项按 `options` 的顺序补回，显隐取
/// [`ToggleOption::default_visible`]（锁定项恒显示）——补在「默认顺序里排在它前面、且已在
/// 结果里」的最后一项之后，一个都没有就放最前。最后，显示项少于 `min_visible` 时按顺序把
/// 最前面的隐藏项改回显示，补足为止。
#[must_use]
pub fn resolve_ordered_toggle_list(
    options: &'static [ToggleOption],
    hidden_prefix: &str,
    min_visible: usize,
    tokens: &[String],
) -> Vec<(&'static str, bool)> {
    let mut entries: Vec<(&'static str, bool)> = Vec::with_capacity(options.len());
    for token in tokens {
        let (id, hidden) = match token.strip_prefix(hidden_prefix) {
            Some(id) => (id, true),
            None => (token.as_str(), false),
        };
        let Some(option) = options.iter().find(|o| o.id == id) else {
            continue;
        };
        if entries.iter().any(|(known, _)| *known == option.id) {
            continue;
        }
        entries.push((option.id, !hidden || option.locked));
    }
    for (index, option) in options.iter().enumerate() {
        if entries.iter().any(|(known, _)| *known == option.id) {
            continue;
        }
        let insert_at = options[..index]
            .iter()
            .rev()
            .find_map(|prev| {
                entries
                    .iter()
                    .position(|(known, _)| *known == prev.id)
                    .map(|position| position + 1)
            })
            .unwrap_or(0);
        entries.insert(
            insert_at,
            (option.id, option.default_visible || option.locked),
        );
    }
    let mut shortfall = min_visible.saturating_sub(entries.iter().filter(|(_, v)| *v).count());
    for entry in &mut entries {
        if shortfall == 0 {
            break;
        }
        if !entry.1 {
            entry.1 = true;
            shortfall -= 1;
        }
    }
    entries
}

/// **控件契约**：一个设置项「长什么样、能取什么值」由注册表声明，前端按 `kind` 渲染。
///
/// 这是 ADR-003（前端零业务）在设置域的落点——选项集合、取值范围、单位、路径语义全部
/// 只有 Rust 一份；前端此前用 `settingOptions(key)` 复制了一份选项表，与后端校验各说各话
/// （后端当时**根本不校验**，非法值可直接写进配置文件）。校验与渲染自此同源（[`validate`]）。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum SettingControl {
    /// 开关（`bool`）。
    Toggle,
    /// 枚举单选（`str`）；选项标签 i18n key = `option.<setting key>.<value>`。
    Select {
        /// 合法取值集合（**唯一事实源**，校验与下拉同源）。
        options: &'static [&'static str],
        /// 控件形态（下拉 / 分段），见 [`SelectStyle`]。
        style: SelectStyle,
    },
    /// 整数（`int`）：范围/步长/单位/形态由注册表给出。
    Number {
        /// 下界（含）。
        min: i64,
        /// 上界（含）。
        max: i64,
        /// 步长。
        step: i64,
        /// 单位语义。
        unit: SettingUnit,
        /// 滑块 or 步进器。
        style: NumberStyle,
    },
    /// 文本（`str`）。
    ///
    /// `format` 是**取值契约**而不是控件形态：控件仍是一个文本框（IPC 的
    /// `SettingControlDto::Text` 不变、前端渲染不变），变的只是「什么值合法」以及
    /// 「保存前先归一化成什么」。做成 `SettingControl` 的新变体是错的——那会让
    /// 前端以为多了一种控件要渲染，而它要渲染的东西一点没变。
    Text {
        /// 取值格式（[`TextFormat`]）。
        format: TextFormat,
    },
    /// 路径（`str`）。
    Path {
        /// 绝对目录 or Vault 相对目录。
        kind: PathKind,
    },
    /// 快捷键（`str`，值语法见 TDD-05 §1.2：普通组合 / `double_tap:<组合>`）。
    ///
    /// `scope` 声明这枚键由谁响应：全局键经系统热键 / 事件 tap 注册，应用内键由前端命令
    /// 注册表在 webview 内判定。两者都支持双击触发；前端不按 key 维护第二份名单（ADR-003）。
    Shortcut {
        /// 响应方（全局 / 应用内）。
        scope: ShortcutScope,
    },
    /// 模型分配（`str`，值为不透明 `ModelTargetId`；空值由槽位继承或设备策略解析）。
    ///
    /// 它是领域状态而不是通用下拉选项：前端不得自行解析路径、模型名或能力，只能经
    /// `assign_model` / `clear_model_assignment` 由 Rust 状态机写入。
    ModelAssignment {
        /// 该项对应的模型分配槽位。
        slot: ModelSlot,
    },
    /// 音频输入设备（`str`，空 = 跟随系统默认；候选由系统枚举）。
    AudioInputDevice,
    /// 有序开关列表（`string_list`，PRD-07-003 / TDD-05 §7.5a）：**全集**有序排列、每项可开关、
    /// 锁定项不可关。值是 token 列表：`<id>` = 显示，`<hidden_prefix><id>` = 隐藏；顺序即屏幕顺序。
    ///
    /// 全集恒在场、显隐是每项自己的一位——隐藏项也保住它的位置，重新显示时回到原处（PRD-07-003）。
    OrderedToggleList {
        /// 全部选项（id / 名字键 / 是否锁定），**唯一事实源**。
        options: &'static [ToggleOption],
        /// 隐藏项前缀。
        hidden_prefix: &'static str,
        /// 至少显示几项（锁定项计入）；`0` = 不设下限。归一化后显示项不足时，按顺序把排在
        /// 最前的隐藏项改回显示，补足为止——看板总得剩一列（创作空间，ADR-162）。
        min_visible: usize,
    },
}

impl SettingControl {
    /// 稳定 kind 名（供 IPC / 设置 UI 分发渲染）。
    #[must_use]
    pub const fn kind(&self) -> &'static str {
        match self {
            Self::Toggle => "toggle",
            Self::Select { .. } => "select",
            Self::Number { .. } => "number",
            Self::Text { .. } => "text",
            Self::Path { .. } => "path",
            Self::Shortcut { .. } => "shortcut",
            Self::ModelAssignment { .. } => "model_assignment",
            Self::AudioInputDevice => "audio_input_device",
            Self::OrderedToggleList { .. } => "ordered_toggle_list",
        }
    }
}

/// 快捷键的响应方（[`SettingControl::Shortcut`]）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutScope {
    /// 全局：任意应用前台都响应（热键插件 / 事件 tap 双击手势，由 `luna-app` 注册）。
    Global,
    /// 应用内：只在 Lunarca 窗口有焦点时响应（前端命令注册表判定）。
    InApp,
}

impl ShortcutScope {
    /// 稳定名（IPC 投影）。
    #[must_use]
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Global => "global",
            Self::InApp => "in_app",
        }
    }
}

/// 翻译目标语言全集（BCP-47 主语种码）——**语言清单的唯一事实源**。
///
/// 设置注册表（语音输入/实时转译/弹窗翻译的语言项）与前端各语言下拉共用此集合：
/// 前端从设置规格的 `Select.options` 读取，不再各自维护一份数组（否则前端列出的语言
/// 会被后端校验拒绝，是必然的漂移事故）。标签走 i18n `editor-core:lang.*`。
pub const TRANSLATE_TARGET_LANGS: &[&str] =
    &["zh", "en", "ja", "ko", "fr", "de", "es", "pt", "ru", "it"];

/// 登录时启动（TDD-05 §6）。
pub const LAUNCH_AT_LOGIN_KEY: &str = "startup.launch_at_login";

/// 自动整理三档（ADR-134、PRD-16-048），语义见 [`crate::AutoOrganize`]。
pub const AUTO_ORGANIZE_MODES: &[&str] = &["off", "ask", "auto"];

/// 界面大小四档（PRD-12-021）：字号与疏密一起变，取值对应的尺寸在样式 Token 里（`tokens/ui-size.css`）。
pub const UI_SIZES: &[&str] = &["small", "standard", "large", "xlarge"];

/// 转写语种提示：`auto`（自动检测）+ [`TRANSLATE_TARGET_LANGS`] 全集（单测锁定同步）。
pub const TRANSCRIBE_LANG_HINTS: &[&str] = &[
    "auto", "zh", "en", "ja", "ko", "fr", "de", "es", "pt", "ru", "it",
];

/// 一个设置项的声明。
pub struct SettingSpec {
    /// 稳定 key（如 `"privacy.strict_local"`）。
    pub key: &'static str,
    /// 归属层。
    pub scope: SettingScope,
    /// 「恢复默认」的唯一取值来源。
    pub default: SettingDefault,
    /// 控件契约（怎么编辑 / 合法取值范围，[`SettingControl`]）。
    pub control: SettingControl,
    /// 即时生效 vs 需重启。
    pub requires_restart: bool,
    /// i18n 标签 key（禁硬编码文案）。
    pub i18n_key: &'static str,
}

impl SettingSpec {
    /// 通用恢复不能绕过领域命令或清除凭据，显示投影自身也不属于恢复范围。
    #[must_use]
    pub fn resettable(&self) -> bool {
        !crate::layout::is_internal(self.key)
            && !matches!(
                self.control,
                SettingControl::Path {
                    kind: PathKind::VaultRoot
                }
            )
            && self.key != "storage.models_root"
            && !self.key.starts_with("ai.local_model.")
    }

    /// 一方应用的启用状态是能力事实，不由 UI 根据 key 重建：归属某个一方应用的键在那个应用
    /// 停用时不可用（设置页不显示，ADR-165 ④）。
    #[must_use]
    pub fn available(&self, settings: &crate::Settings) -> bool {
        crate::apps::setting_available(settings, self.key)
    }
    /// 说明文案的 i18n key（**约定派生**：标签 key + `_desc`）。
    ///
    /// 说明可以没有：标签和控件说得清的就不写（PRD-09-084）。写了的由 CI
    /// （`check-settings-registry.py`）校验中英成对且不超字数。
    #[must_use]
    pub fn desc_i18n_key(&self) -> String {
        format!("{}_desc", self.i18n_key)
    }
}

/// 当前设备级配置 schema 版本。
pub const CURRENT_SCHEMA_VERSION: u32 = 1;

/// 全量设置注册（新增设置 = 在此加一行）。Phase 2 先登记主干所需的少量项。
pub static SETTINGS: &[SettingSpec] = &[
    // ── 云同步（设备级，ADR-156）────────────────────────────────────────────────
    //
    // 录音（音视频）的同步方式：按需下载（默认，别的设备的录音只登记为仅云端、打开时才下）/
    // 全部下载 / 不同步（本机新录的不上传）。笔记与边车不受它影响，恒同步。
    SettingSpec {
        key: "sync.recordings_mode",
        scope: SettingScope::Device,
        default: SettingDefault::Str("on_demand"),
        control: SettingControl::Select {
            options: &["on_demand", "full", "off"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:sync.recordings_mode",
    },
    SettingSpec {
        key: "privacy.strict_local",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:privacy.strict_local",
    },
    SettingSpec {
        // 导入网页（ADR-164 ⑦，PRD-09-087）：用户点了才发生的联网动作，开关让它可见可关；
        // 严格本地模式开着时无论此项如何都拦下。
        key: "privacy.web_clip",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:privacy.web_clip",
    },
    // 本机模型（TDD-04 §2.4）：只选「在这台电脑上跑时用哪个」，不决定在哪跑——那归运行方式。
    // 留空 = 应用按已装清单自己挑。只能经模型清单写入（要先核对装了、能力对得上），通用设置命令不收。
    SettingSpec {
        key: "ai.local_model.chat",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::ModelAssignment {
            slot: ModelSlot::DefaultLlm,
        },
        requires_restart: false,
        i18n_key: "settings:ai.local_model.chat",
    },
    SettingSpec {
        key: "ai.local_model.transcription",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::ModelAssignment {
            slot: ModelSlot::RealtimeAsr,
        },
        requires_restart: false,
        i18n_key: "settings:ai.local_model.transcription",
    },
    // 运行方式（ADR-193 ①）。「云端」「自定义」按套餐开放，能不能选由算力卡置灰，读取处另判：
    // 套餐收回时云端回到自动、自定义里标为本机的仍只在本机。
    SettingSpec {
        key: "ai.compute_mode",
        scope: SettingScope::Device,
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: &["local", "auto", "cloud", "custom"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:ai.compute_mode",
    },
    // 「自定义」的三格：翻译与润色、录音整理（二次翻译与打标签）、对话与总结。
    SettingSpec {
        key: "ai.compute_custom_quick",
        scope: SettingScope::Device,
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: &["local", "auto", "cloud"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:ai.compute_custom_quick",
    },
    SettingSpec {
        key: "ai.compute_custom_organize",
        scope: SettingScope::Device,
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: &["local", "auto", "cloud"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:ai.compute_custom_organize",
    },
    SettingSpec {
        key: "ai.compute_custom_interactive",
        scope: SettingScope::Device,
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: &["local", "auto", "cloud"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:ai.compute_custom_interactive",
    },
    // 服务器地址与验签公钥不是设置项——它们是账户与信任锚的事实（ADR-155）。
    // 服务端转写开关（ADR-036 批式通道 / ADR-038 实时通道）。
    //
    // **默认关，且刻意不与「连接服务端」合并**。连服务端可能只为了对话或同步，而
    // 麦克风与会议录音是**另一个量级的同意**——ADR-038 ④ 写死「默认档不得是云」。
    // 把它并进地址那一项 = 连上服务端就默认开始上传录音；简化到这一步就过头了。
    //
    // 为什么不靠「注册顺序 = 本机优先」兜住：本机 whisper 是**懒加载**的（首个转写任务
    // 才注册），启动后的一段时间里注册表里根本没有本地候选，云会成为唯一候选。
    // 靠时序保证隐私默认值，是一条随时会被重构掉的隐性依赖。
    SettingSpec {
        key: "provider.remote_asr_enabled",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        // **热生效**：`apply_setting_side_effects` 立刻重装 ASR 两条通道并对齐外发闸
        // （真机验过：翻开关后模型分配页的槽位状态当场改变，无需重启）。
        // 标成需重启是骗用户白白重启一次——而正在录长会议的人会因此丢掉这一场。
        requires_restart: false,
        i18n_key: "settings:provider.remote_asr_enabled",
    },
    // 启动指针（Device 级，PRD-14）：记录用户在首启引导/设置中选择/创建的 Vault 根，下次启动据此
    // 直接打开。与 Vault 级 `vault.root`（vault 内容配置）分离——位置是“本机打开哪个 Vault”的设备态。
    SettingSpec {
        key: "storage.vault_root",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::Path {
            kind: PathKind::VaultRoot,
        },
        requires_restart: false,
        i18n_key: "settings:storage.vault_root",
    },
    // 模型存储根（PRD-10-014 / TDD-04 §2.3）：空 = `<app_data>/models`。**不是可直接写字符串的
    // 通用路径设置**——只有搬移状态机在「拷贝 → 校验 → 切换 → 删旧」全部通过后才写它
    //（`is_panel_owned`：设置行不渲染，入口在模型页「搬移到…」）。设备级：路径指向这台机器的磁盘。
    SettingSpec {
        key: "storage.models_root",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::Path {
            kind: PathKind::AbsoluteDir,
        },
        requires_restart: false,
        i18n_key: "settings:storage.models_root",
    },
    SettingSpec {
        key: "voice_input.auto_refine",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:voice_input.auto_refine",
    },
    // 保存原始语音文件（PRD-02-030）：语音速记落盘时把这段音频作为附件留在笔记旁，
    // 于是速记也能回放、能用更好的模型二次转写（PRD-02-032）。默认开：速记只有几十秒，
    // 而「说过什么」的原声是文字对不上时唯一的凭据；不落速记（注入 / 剪贴板）的会话
    // 结束即删。设备级：是否留音频是这台机器的磁盘偏好。
    SettingSpec {
        key: "voice_input.keep_audio",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:voice_input.keep_audio",
    },
    SettingSpec {
        key: "voice_input.translate_enabled",
        scope: SettingScope::Device,
        // 语音输入默认只按原语种润色；翻译必须由用户显式开启（PRD-02-013）。
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:voice_input.translate_enabled",
    },
    SettingSpec {
        key: "voice_input.translate_target_lang",
        scope: SettingScope::Device,
        // 语音输入翻译目标语言；中文用户高频是口述中文→英文输出，默认 en。
        default: SettingDefault::Str("en"),
        control: SettingControl::Select {
            options: TRANSLATE_TARGET_LANGS,
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:voice_input.translate_target_lang",
    },
    SettingSpec {
        key: "voice_input.landing_mode",
        scope: SettingScope::Device,
        default: SettingDefault::Str("inject"),
        control: SettingControl::Select {
            options: &["inject", "clipboard", "quick_note"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:voice_input.landing_mode",
    },
    SettingSpec {
        key: "voice_input.lang_hint",
        scope: SettingScope::Device,
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: TRANSCRIBE_LANG_HINTS,
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:voice_input.lang_hint",
    },
    // 「云端转写要不要开」在哪台服务端问过了（ADR-187 ⑤ / PRD-04-070，内部键）。存的是那台服务端
    // （`server_bucket` 分桶）而不是布尔：换一台服务端要重新问一次。空串 = 从没问过。
    SettingSpec {
        key: "compute.handover_transcription_asked_for",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::Text {
            format: TextFormat::Free,
        },
        requires_restart: false,
        i18n_key: "settings:compute.handover_transcription_asked_for",
    },
    // ── 语音 HUD 窗口状态（内部键，`is_internal` 前缀 `voice_input.hud_`，PRD-02-018/019）──
    // 专属交互面在 HUD 自身（「⋯」里的固定位置），设置页不渲染为可编辑行。
    SettingSpec {
        // 固定位置开关：开 = 显示时用记忆坐标（不跟随光标），由 HUD 图钉按钮切换。
        key: "voice_input.hud_pinned",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:voice_input.hud_pinned",
    },
    SettingSpec {
        // 固定位置记忆坐标（窗口左上角，物理像素；仅 hud_pinned=true 时有意义）。
        key: "voice_input.hud_pin_x",
        scope: SettingScope::Device,
        default: SettingDefault::Int(0),
        control: SettingControl::Number {
            min: -10000,
            max: 10000,
            step: 1,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "settings:voice_input.hud_pin_x",
    },
    SettingSpec {
        key: "voice_input.hud_pin_y",
        scope: SettingScope::Device,
        default: SettingDefault::Int(0),
        control: SettingControl::Number {
            min: -10000,
            max: 10000,
            step: 1,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "settings:voice_input.hud_pin_y",
    },
    // 弹窗翻译语言基准（设备级，TDD-05 §7.2）：智能双向模式据此定方向。
    // > 假设：默认 native=zh / foreign=en（中文优先产品 + 核心画像为中英双语，
    // > PRD-00）；首启引导（Phase 6）会按用户实际设定覆盖。
    SettingSpec {
        key: "popup_translate.native_lang",
        scope: SettingScope::Device,
        default: SettingDefault::Str("zh"),
        control: SettingControl::Select {
            options: TRANSLATE_TARGET_LANGS,
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:popup_translate.native_lang",
    },
    SettingSpec {
        key: "popup_translate.default_foreign",
        scope: SettingScope::Device,
        default: SettingDefault::Str("en"),
        control: SettingControl::Select {
            options: TRANSLATE_TARGET_LANGS,
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:popup_translate.default_foreign",
    },
    // 生成完成自动复制译文到剪贴板（PRD-01-032：对标 Bob/Easydict "翻完即得"零点击取用；
    // 默认关——自动改写剪贴板对不知情用户有破坏性，显式开启）。
    SettingSpec {
        key: "popup_translate.auto_copy",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:popup_translate.auto_copy",
    },
    SettingSpec {
        key: "onboarding.completed",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:onboarding.completed",
    },
    // 界面大小：字号与疏密合成一项——分开的两个旋钮，用户要的都是「大一点」。
    SettingSpec {
        key: "appearance.ui_size",
        scope: SettingScope::Device,
        default: SettingDefault::Str("standard"),
        control: SettingControl::Select {
            options: UI_SIZES,
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:appearance.ui_size",
    },
    SettingSpec {
        key: "appearance.theme",
        scope: SettingScope::Device,
        default: SettingDefault::Str("system"),
        control: SettingControl::Select {
            options: &["system", "light", "dark"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:appearance.theme",
    },
    // 族与明暗正交：换一套配色不改变跟随系统 / 浅色 / 深色的选择。
    SettingSpec {
        key: "appearance.theme_family",
        scope: SettingScope::Device,
        default: SettingDefault::Str("luna"),
        // 取值是主题 id（内置或内容层里导入的，ADR-169 ③ ④）：集合随导入而变，故不是静态选项；
        // 找不到对应主题时由主题注册表回落内置的 `luna`。
        control: SettingControl::Text {
            format: TextFormat::ContentId,
        },
        requires_restart: false,
        i18n_key: "settings:appearance.theme_family",
    },
    SettingSpec {
        key: "appearance.language",
        scope: SettingScope::Device,
        default: SettingDefault::Str("system"),
        control: SettingControl::Select {
            options: &["system", "zh-CN", "en-US"],
            // 下拉：界面语言会随本地化继续加（今天三档，多一种语言就撑破分段）。
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:appearance.language",
    },
    // 无障碍开关（TDD-11 §a11y）：减少动效 / 高对比 即时生效；前端 theme.ts 据此设根属性。
    SettingSpec {
        key: "appearance.reduce_motion",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:appearance.reduce_motion",
    },
    SettingSpec {
        key: "appearance.high_contrast",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:appearance.high_contrast",
    },
    // 登录时启动（TDD-05 §6，默认关）。登记在系统里，写入先经系统接受才落盘，启动时按系统实况对齐。
    SettingSpec {
        key: LAUNCH_AT_LOGIN_KEY,
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:startup.launch_at_login",
    },
    SettingSpec {
        // 系统通知总闸（PRD-15-070 / PRD-15-012，2026-09-06 随系统通道接线登记）：关着时
        // 不在场也按在场路由，完成 / 失败 / 高危一律只走应用内通道 + 历史。
        key: "notifications.system_enabled",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:notifications.system_enabled",
    },
    // 检查更新是 opt-in 的下行联网（TDD-12 §1）：**缺省关**。用户没点过「检查更新」、也没答应过启动时
    // 检查，就一次都不联网；开着也只是查，安装一律由用户确认（PRD-09-051）。
    SettingSpec {
        key: "update.check_on_launch",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:update.check_on_launch",
    },
    // ── 「启动时检查更新」问过没有（内部键，`is_internal`）──
    //
    // 空串 = 还没问；非空 = 首启那条带到开关上的通知已发，不再每次启动都发。
    SettingSpec {
        key: "update.startup_check_prompt",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::Text {
            format: TextFormat::Free,
        },
        requires_restart: false,
        i18n_key: "settings:update.startup_check_prompt",
    },
    // 活动栏顺序与显隐（PRD-07-003 / ADR-087 ⑥）：一个有序开关列表说清两件事——顺序即
    // 屏幕顺序，每项可开关；锚点（笔记 / 知识库）锁定不可关。隐藏 ≠ 停用：快捷键、「新建」
    // 菜单、深链、命令面板与文件本身全部照常，故它是安全的个人偏好（Standard、Device）。值语法见 TDD-05 §7.5a，词表与归一化归 `workspace_space`。
    SettingSpec {
        key: "workspace.rail_layout",
        scope: SettingScope::Device,
        default: SettingDefault::StringList(crate::workspace_space::RAIL_LAYOUT_DEFAULT),
        control: SettingControl::OrderedToggleList {
            options: crate::workspace_space::RAIL_SPACE_OPTIONS,
            hidden_prefix: crate::workspace_space::RAIL_HIDDEN_PREFIX,
            // 锚点恒显示，已经保证活动栏不会空。
            min_visible: 0,
        },
        requires_restart: false,
        i18n_key: "settings:workspace.rail_layout",
    },
    // 创作空间看板的列（PRD-19-003 / ADR-162）：七个阶段按需显隐、可排序，至少留一列。
    // 与活动栏布局同一种控件、同一种值语法：名字直接用看板上的阶段名（每个对象只有一个
    // 名字键）。隐藏某列不改任何项目文件——停在那个阶段的项目暂时显示在它前面最近的可见列里。
    SettingSpec {
        key: "creator.board_stages",
        scope: SettingScope::Device,
        default: SettingDefault::StringList(crate::creator_board::CREATOR_BOARD_DEFAULT),
        control: SettingControl::OrderedToggleList {
            options: crate::creator_board::CREATOR_STAGE_OPTIONS,
            hidden_prefix: crate::creator_board::CREATOR_STAGE_HIDDEN_PREFIX,
            min_visible: 1,
        },
        requires_restart: false,
        i18n_key: "settings:creator.board_stages",
    },
    // 创作看板的视图（同一份项目数据的四种看法，Notion / Linear / Trello 同一做法）：看板按阶段
    // 分列拖拽、列表按阶段分组成紧凑清单、表格一行一个项目并可就地改阶段、日历按计划发布日期
    // 排（PRD-19-040，拖到某一天即改日期）。
    SettingSpec {
        key: "creator.board_view",
        scope: SettingScope::Device,
        default: SettingDefault::Str("board"),
        control: SettingControl::Select {
            options: crate::creator_board::CREATOR_BOARD_VIEWS,
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:creator.board_view",
    },
    // 我的频道风格（ADR-166 ⑤，PRD-19-042）：一段话，生成章节、渠道包装、分发与脚本改稿时作为
    // 内容带给模型（不改提示词结构）。描述的是这个创作者 / 这个库，随库（Vault）；空 = 不带。
    SettingSpec {
        key: "creator.channel_voice",
        scope: SettingScope::Vault,
        default: SettingDefault::Str(""),
        control: SettingControl::Text {
            format: TextFormat::Paragraph { max_chars: 1000 },
        },
        requires_restart: false,
        i18n_key: "settings:creator.channel_voice",
    },
    // 弹窗翻译触发（与其余全局快捷键同构，PRD-09 §2.6 / TDD-05 §1.2）：值支持普通组合或
    // `double_tap:<组合>` 语法，改值热生效。默认双击复制键：双击有选区即捕获翻译、无选区
    // 降级空输入弹窗，故无需单设备用键。
    SettingSpec {
        key: "shortcuts.popup_translate",
        scope: SettingScope::Device,
        default: SettingDefault::Str("double_tap:cmd_or_ctrl+c"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.popup_translate",
    },
    // 截屏翻译触发键（PRD-01-007：交互框选 → Vision OCR → 弹窗翻译；键值格式同其他 shortcuts.*，
    // 默认 Cmd/Ctrl+Shift+2——毗邻系统截屏键位 3/4/5 便于记忆，避开 Cmd+Shift+S「存储为」等常用应用键）。
    SettingSpec {
        key: "shortcuts.screenshot_translate",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+2"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.screenshot_translate",
    },
    // 译境的会话开关：与其它全局快捷键共用注册、冲突校验与热更新主干。
    SettingSpec {
        key: "shortcuts.desktop_lens",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+1"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.desktop_lens",
    },
    // 译境的按需捕捉：会话中唯一会反复做的动作，故值得一个不用把手挪开键盘的入口。默认键
    // 必须与截屏翻译键不同，避免实验室启用后两个全局动作争用同一组合。仅在会话运行时有效，
    // 绝不用“捕捉”隐式开启会话。
    SettingSpec {
        key: "shortcuts.desktop_lens_capture",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+9"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.desktop_lens_capture",
    },
    // 译境的窗口几何属于设备级内部状态：由取景器本身拖动/缩放写入，不在设置表格重复
    // 造一套难以理解的坐标输入。单独的 placed 标志区分“尚未定位”与用户有意放在左上角
    // （x=0, y=0），不让坐标值兼任状态位。
    SettingSpec {
        key: "desktop_lens.placed",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:popup_translate.desktop_lens",
    },
    SettingSpec {
        key: "desktop_lens.x",
        scope: SettingScope::Device,
        default: SettingDefault::Int(0),
        control: SettingControl::Number {
            min: -10000,
            max: 10000,
            step: 1,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "settings:popup_translate.desktop_lens",
    },
    SettingSpec {
        key: "desktop_lens.y",
        scope: SettingScope::Device,
        default: SettingDefault::Int(0),
        control: SettingControl::Number {
            min: -10000,
            max: 10000,
            step: 1,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "settings:popup_translate.desktop_lens",
    },
    SettingSpec {
        key: "desktop_lens.width",
        scope: SettingScope::Device,
        default: SettingDefault::Int(560),
        control: SettingControl::Number {
            min: 200,
            max: 4000,
            step: 10,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "settings:popup_translate.desktop_lens",
    },
    SettingSpec {
        key: "desktop_lens.height",
        scope: SettingScope::Device,
        default: SettingDefault::Int(320),
        control: SettingControl::Number {
            min: 160,
            max: 4000,
            step: 10,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "settings:popup_translate.desktop_lens",
    },
    SettingSpec {
        key: "shortcuts.voice_input",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+v"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.voice_input",
    },
    SettingSpec {
        // 文字速记的全局面板（PRD-06-058 B″）。默认 `Cmd/Ctrl+Shift+Space`：
        // 刻意不用 `Cmd/Ctrl+Shift+N`：它在 macOS Finder 与 Windows 资源管理器都是
        // 「新建文件夹」，注册成全局热键等于把那个键从用户手里抢走。`shift+space` 不在
        // `shortcut::RESERVED_SYSTEM_COMBOS` 里，且贴合「空格即捕获」的既有惯例；
        // `alt+space` 同样出局——Windows 上那是窗口系统菜单。
        key: "shortcuts.text_quick_note",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+space"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.text_quick_note",
    },
    SettingSpec {
        key: "shortcuts.quick_chat",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+a"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.quick_chat",
    },
    SettingSpec {
        key: "shortcuts.quick_switcher",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+o"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.quick_switcher",
    },
    // 命令面板（PRD-07-041，Obsidian / VS Code 同键）。应用内快捷键全部可改键（W3），与全局热键同一套冲突检测。
    SettingSpec {
        key: "shortcuts.command_palette",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+p"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.command_palette",
    },
    // 全库搜索（PRD-06-031；避开 ⌘F——那是编辑器的单篇查找）。应用内快捷键全部可改键（W3），与全局热键同一套冲突检测。
    SettingSpec {
        key: "shortcuts.vault_search",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+f"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.vault_search",
    },
    // 主侧栏收起 / 展开（PRD-07-057）。应用内快捷键全部可改键（W3），与全局热键同一套冲突检测。
    SettingSpec {
        key: "shortcuts.toggle_sidebar",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+backslash"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.toggle_sidebar",
    },
    // 前往设置（macOS 惯例 ⌘,）。应用内快捷键全部可改键（W3），与全局热键同一套冲突检测。
    SettingSpec {
        key: "shortcuts.open_settings",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+comma"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.open_settings",
    },
    // 重开刚关闭的标签（PRD-07-035 W2b，浏览器同键）。应用内快捷键全部可改键（W3），与全局热键同一套冲突检测。
    SettingSpec {
        key: "shortcuts.reopen_closed_tab",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+shift+t"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.reopen_closed_tab",
    },
    // 编辑 ⇄ 阅读切换（PRD-06-017，Obsidian 同键）——编辑器的整篇动作。可改键（W3b），由活跃编辑器判定，与工作区命令同一套冲突检测。
    SettingSpec {
        key: "shortcuts.toggle_reading_view",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+e"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.toggle_reading_view",
    },
    // AI 操作召唤（PRD-06-020，Notion 同键）——编辑器的整篇动作。可改键（W3b），由活跃编辑器判定，与工作区命令同一套冲突检测。
    SettingSpec {
        key: "shortcuts.ai_composer",
        scope: SettingScope::Device,
        default: SettingDefault::Str("cmd_or_ctrl+j"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::InApp,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.ai_composer",
    },
    // 写作视图模式（PRD-06-014，Typora 对标）：打字机模式（当前行垂直居中）与
    // 专注模式（淡化非当前段落）。设备级偏好（写作习惯随设备而非随 Vault）。
    SettingSpec {
        key: "editor.typewriter_mode",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:editor.typewriter_mode",
    },
    SettingSpec {
        key: "editor.focus_mode",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:editor.focus_mode",
    },
    // 格式工具栏常驻（PRD-06-014）：默认关——选中文字就有浮条，要常驻的人在「⋯」里打开。设备级偏好。
    SettingSpec {
        key: "editor.show_format_toolbar",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:editor.show_format_toolbar",
    },
    // 西文拼写检查（笔记库对标轮 W6a）：正文与输入框里拼错的西文词画波浪线，编辑器右键给建议。
    // 默认关：中文笔记里夹着的产品名、代码标识符会被大片标红，要的人自己打开。设备级（拼写
    // 词典本就是这台设备的）。中日韩文字不检查（系统拼写检查器本身不管）。
    SettingSpec {
        key: "editor.spellcheck",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:editor.spellcheck",
    },
    // 正文宽度（对标方案 E；Obsidian「可读行宽」/ Typora 版心）：窄 / 中 / 宽三档，默认「中」
    // = 原版心。编辑、阅读与知识库阅读面同一宽度；设备级（屏幕大小随设备）。
    SettingSpec {
        key: "editor.body_width",
        scope: SettingScope::Device,
        default: SettingDefault::Str("medium"),
        control: SettingControl::Select {
            options: &["narrow", "medium", "wide"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:editor.body_width",
    },
    // 悬浮菜单「总结」默认风格（PRD-06-020）：要点 / 段落 / 一句话；子菜单可按次覆盖。
    SettingSpec {
        key: "editor.floating_summary_style",
        scope: SettingScope::Device,
        default: SettingDefault::Str("bullets"),
        control: SettingControl::Select {
            options: &["bullets", "paragraph", "one_line"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:editor.floating_summary_style",
    },
    // 悬浮菜单改写时是否附带选区前后段落（PRD-06-020 上下文策略）：只改选区、前后文仅供
    // 参考，让短句润色不脱离语境；上限与拼装全在 Rust。云路径下它决定出域字数，故用户
    // 可关（AGENTS 铁律：联网行为显式可见可关闭）。
    SettingSpec {
        key: "editor.floating_context",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:editor.floating_context",
    },
    // 默认把新对话保存到历史（PRD-03-013 长期会话列表；默认开——数据只落本地 Vault 不外发）。
    // 这是**新会话的默认持久化取向**，单次可经对话页「临时对话」开关按会话覆盖（PRD-03-012）；
    // 关闭则新对话默认临时（不落盘、不进历史），仍可单独「保存此对话」。
    SettingSpec {
        key: "chat.save_history",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:chat.save_history",
    },
    // 新对话**默认**要不要检索知识库作答（PRD-16-005 / PRD-03-015）。
    // 这只是默认档、不是主控件：此刻要不要查库由输入区的「知识库」芯片按会话决定，
    // 单次范围还可经透明行就地纠正（PRD-16 D1 的三层范围控制）。想永久关掉的人改这里。
    SettingSpec {
        key: "chat.grounding",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:chat.grounding",
    },
    // 记忆层总开关（ADR-185 ④，PRD-16 §3.14）：关掉时任何表面都不带「关于我」页里的记忆。
    // 与「知识库」芯片分开——芯片只管检索，「回复用中文」这类偏好不检索时也该生效。
    SettingSpec {
        key: "memory.enabled",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:memory.enabled",
    },
    // 翻译与 HUD 语音输入带不带记忆词表（ADR-185 ⑭）：默认关；开了也只带「人与项目」的条目，
    // 作为专名词表排在个人词典之后，不带偏好与自述。总开关关时一并不带。
    SettingSpec {
        key: "memory.word_list",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:memory.word_list",
    },
    SettingSpec {
        key: "vault.trash_retention_days",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("30"),
        control: SettingControl::Select {
            // 取值是"天数或永不"，不是一个连续区间——故走枚举而不是 Number：那会要求
            // 为一个设置新造一个 `Day` 单位，且允许 137 天这种没人想要的值。
            options: &["7", "30", "90", "never"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:vault.trash_retention_days",
    },
    SettingSpec {
        key: "vault.snapshot_max_versions",
        scope: SettingScope::Vault,
        default: SettingDefault::Int(20),
        control: SettingControl::Number {
            min: 1,
            max: 200,
            step: 1,
            unit: SettingUnit::Version,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "settings:vault.snapshot_max_versions",
    },
    // 显示隐藏文件（V4b，PRD-06-063）：只让点文件出现在文件树里，它们仍不进索引与搜索；
    // 是看法偏好而非库的属性，故设备级。
    SettingSpec {
        key: "vault.show_hidden_files",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:vault.show_hidden_files",
    },
    // 从系统拖进来的、能转成笔记的文档怎么办（PRD-07-008）：每次问 / 转成资料笔记 / 只存文件。
    SettingSpec {
        key: "vault.dropped_documents",
        scope: SettingScope::Device,
        default: SettingDefault::Str("ask"),
        control: SettingControl::Select {
            options: &["ask", "convert", "copy"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:vault.dropped_documents",
    },
    // ── 按笔记类型的归档目录（Vault 相对路径；PRD-09 §2.6 存储/隐私 行）──────────
    // 新建/归档时由 Rust 决定落盘目录（ADR-003）；非法值（绝对路径/越界）回退默认。
    SettingSpec {
        key: "vault.notes_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Notes"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.notes_dir",
    },
    SettingSpec {
        key: "vault.quick_notes_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("QuickNotes"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.quick_notes_dir",
    },
    SettingSpec {
        key: "vault.recordings_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Recordings"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.recordings_dir",
    },
    SettingSpec {
        // 媒体转写归档目录（导入音/视频的转写笔记，PRD-05-030）。与录音目录分开——
        // 「我采集的」和「我导入的」是两类产物，混放会让 Vault 在外部编辑器里语义错乱。
        key: "vault.transcripts_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Transcripts"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.transcripts_dir",
    },
    SettingSpec {
        // 导入文档的归档目录（ADR-164，PRD-06-065）：Word、文本、表格转成的资料笔记与原文件。
        key: "vault.documents_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Documents"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.documents_dir",
    },
    SettingSpec {
        key: "vault.chats_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Chats"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.chats_dir",
    },
    SettingSpec {
        // 创作空间的落盘目录（ADR-162 ②）：视频项目文件夹与灵感条目都在它下面。
        // 项目内的脚本跟着项目文件夹走，不另设目录。
        key: "vault.creator_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Creator"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.creator_dir",
    },
    // 提词稿目录（ADR-176 ②，PRD-20-004）：「新建提词稿」「从剪贴板新建」落在这里；归提词器应用。
    SettingSpec {
        key: "vault.teleprompter_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Teleprompter"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.teleprompter_dir",
    },
    // 语音克隆的保存目录（PRD-22-043 / TDD-18 §6.1）：「保存为音频文件」落在这里；归语音克隆应用，
    // 与提词稿目录同在「库内目录」一节。
    SettingSpec {
        key: "vault.voice_clone_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Voice Clone"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.voice_clone_dir",
    },
    SettingSpec {
        key: "vault.translate_space_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("TranslateSpace"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.translate_space_dir",
    },
    SettingSpec {
        // 知识产物目录（ADR-096 ②）：新生的主题页/知识地图默认落这里，让「资料→笔记→产物」
        // 的分层在外部编辑器里也看得见。与 `vault.ai_artifacts_dir` 不是一回事——后者是
        // 「单次 AI 结果另存为普通笔记」的落点（生下来就归用户）；产物页由系统持续维护。
        // 存量产物不迁移（身份在 frontmatter，与路径无关）。
        key: "vault.knowledge_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("Knowledge"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.knowledge_dir",
    },
    SettingSpec {
        key: "vault.ai_artifacts_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("AI"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.ai_artifacts_dir",
    },
    // Vault 位置的唯一事实源是设备级启动指针 `storage.vault_root`（`explicit_vault_root` 只读它）；
    // 曾并存的 Vault 级 `vault.root` 无任何生产消费者，两个同名概念摆在同一页上只会让人不知道
    // 该改哪个 —— 已删除（PRD-09-020 归位到 storage.vault_root 一项）。
    SettingSpec {
        key: "vault.templates_dir",
        scope: SettingScope::Vault,
        default: SettingDefault::Str(".luna/templates"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        // **热生效**。它的每一个消费者（`user_templates_dir`）都从**当次设置快照**读，
        // 从来没有在启动时捕获过——`requires_restart: true` 是界面上的一句假话，
        // 而"标成需重启"的代价是骗用户白重启一次。
        requires_restart: false,
        i18n_key: "settings:vault.templates_dir",
    },
    // ── 附件（图片/粘贴文件）落盘策略（Obsidian「附件默认存放位置」对标，PRD-06-012）──
    // 位置模式：vault_root（仓库根）/ note_folder（笔记同级）/ note_subfolder（笔记同级子目录）
    // / specified_folder（指定库内目录）。落盘目录与回填的**笔记相对链接**由 Rust 单一推导
    // （`attachment_target`，ADR-003），前端仅渲染下拉。
    SettingSpec {
        key: "vault.attachment_location",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("note_subfolder"),
        control: SettingControl::Select {
            options: &[
                "vault_root",
                "note_folder",
                "note_subfolder",
                "specified_folder",
            ],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:vault.attachment_location",
    },
    // 附件目录名/路径：note_subfolder 模式=子目录名（默认 assets）；specified_folder 模式=
    // 库内相对路径（如 Attachments）。vault_root / note_folder 模式忽略此值。
    SettingSpec {
        key: "vault.attachment_folder",
        scope: SettingScope::Vault,
        default: SettingDefault::Str("assets"),
        control: SettingControl::Path {
            kind: PathKind::VaultRelativeDir,
        },
        requires_restart: false,
        i18n_key: "settings:vault.attachment_folder",
    },
    // ── 录音 / 实时转录（P1，PRD-09 §2.5 / §2.6 录音/实时 行）──────────────────
    // **不登记只有一个合法取值的「设置」**：录音格式（FLAC 编码器待 spike，当前恒 WAV）与
    // 采样率（管线恒 16k，whisper 最优输入）曾各占一行，前者的读取函数忽略取值直接返回 WAV、
    // 后者全仓无消费者——摆出一个改不动的选择器只会让用户以为自己没找对地方。FLAC / 可变
    // 采样率落地时再登记（TDD-02 §3.5）。
    SettingSpec {
        key: "recording.input_device",
        scope: SettingScope::Device,
        // 空字符串 = 跟随系统默认输入设备（PRD-09-040）。
        default: SettingDefault::Str(""),
        control: SettingControl::AudioInputDevice,
        requires_restart: false,
        i18n_key: "settings:recording.input_device",
    },
    SettingSpec {
        key: "recording.capture_source",
        scope: SettingScope::Device,
        // "input_device" = 麦克风（默认）；"system_loopback" = 系统音频（macOS 14.4+ CATap /
        // Windows WASAPI loopback，PRD-04-052）；"both" = 双轨（mic+system，立体声落盘）。
        default: SettingDefault::Str("input_device"),
        control: SettingControl::Select {
            options: &["input_device", "system_loopback", "both"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:recording.capture_source",
    },
    SettingSpec {
        key: "realtime.transcribe_enabled",
        scope: SettingScope::Device,
        // 录音中实时转写总开关（默认开，PRD-09-012）。
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:realtime.transcribe_enabled",
    },
    SettingSpec {
        key: "realtime.translate_enabled",
        scope: SettingScope::Device,
        // 实时转译总开关（转写→翻译，默认关；组件已落地，TDD-08 / PRD-04-011）。
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:realtime.translate_enabled",
    },
    SettingSpec {
        key: "realtime.transcribe_lang",
        scope: SettingScope::Device,
        // "auto" = Whisper 自动语种检测（默认）；可设为 BCP-47 如 "zh"/"en"（PRD-09-040）。
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: TRANSCRIBE_LANG_HINTS,
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:realtime.transcribe_lang",
    },
    SettingSpec {
        key: "realtime.translate_target_lang",
        scope: SettingScope::Device,
        // 实时转译**默认外语**（BCP-47）：与 `popup_translate.native_lang`（母语）组成智能双向语言
        // 基准——源==母语→译成本外语，否则→母语。默认 "en"（母语默认 zh，故中文语音→英文，
        // 根治「开转译却仍输出源语言」，PRD-04-011/TDD-08）。录音/字幕面板可现场切换。
        default: SettingDefault::Str("en"),
        control: SettingControl::Select {
            options: TRANSLATE_TARGET_LANGS,
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:realtime.translate_target_lang",
    },
    // 回放高亮粒度（段/词）同理**暂不登记**：词级高亮是 P1 未实现项，只留「段级」一个选项
    // 的下拉是伪开关（PRD-09 §2.5，词级落地时补登记）。
    SettingSpec {
        key: "recording.separate_translation",
        scope: SettingScope::Device,
        // 录音 HUD 的实时译文是否用**独立窗口**显示（复用 live-caption-translation 镜像窗，
        // 与字幕面板的 `caption.separate_translation` 偏好各自独立，PRD-04-044 录音扩展）。
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:recording.separate_translation",
    },
    // ── 视频同步回放（PRD-04-058 / PRD-05-023，内嵌视频 + 字幕叠加）──────────────────
    SettingSpec {
        key: "playback.video_layout",
        scope: SettingScope::Device,
        // 视频画面在同步回放视图中的呈现方式："split"（默认）= 与转写并排分屏；
        // "theater" = 画面占满内容区（转写暂隐）；"float" = 可拖动悬浮小窗；
        // "audio_only" = 只听声音（画面隐藏，播放不中断）。
        default: SettingDefault::Str("split"),
        control: SettingControl::Select {
            options: &["split", "theater", "float", "audio_only"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:playback.video_layout",
    },
    SettingSpec {
        key: "playback.video_subtitles",
        scope: SettingScope::Device,
        // 视频画面上是否叠加当前 cue 字幕（内容跟随回放的原文/译文/双语三态，默认开）。
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:playback.video_subtitles",
    },
    SettingSpec {
        key: "playback.background_video",
        scope: SettingScope::Device,
        // 离开同步回放视图后视频画面的去向（PRD-04-067，ADR-118）：
        // "audio_only"（默认）= 只留声音，底部「正在播放」条上可随时把画面要回来；
        // "float" = 画面收成可拖动的悬浮小窗跟着走。
        // 默认落在"只留声音"这一侧：这是一台工作站而不是视频站，用户切走多半是去写
        // 东西，一块自动弹出来的画面会盖住他刚要写的地方。
        default: SettingDefault::Str("audio_only"),
        control: SettingControl::Select {
            options: &["audio_only", "float"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:playback.background_video",
    },
    SettingSpec {
        key: "playback.subtitle_size",
        scope: SettingScope::Device,
        // 视频字幕字号档（与实时字幕面板同一档位集合：small/medium/large/xlarge）。
        default: SettingDefault::Str("medium"),
        control: SettingControl::Select {
            options: &["small", "medium", "large", "xlarge"],
            // 下拉：与字幕字号同一个契约（四档字号），同契约必须同长相——一个分段一个下拉，
            // 用户会以为它们是两种不同的东西。
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:playback.subtitle_size",
    },
    // ── 媒体转写（离线，PRD-05）───────────────────────────────────────────────────
    // 与上方 `realtime.*`（录音会话/实时字幕）**严格分离**：离线批量无延迟压力、可用大模型
    // 求准，且用户为省电关掉实时转译时不应静默影响导入结果（PRD-05-031）。
    // **不设「自动翻译」开关**：翻译是显式动作（回放视图按需点「翻译」），不由一个全局
    // 开关替用户决定整批是否翻译；智能双向的语言基准复用 `popup_translate.*`（用户的
    // 母语与默认外语是单一概念，不为离线域再造一份）。
    SettingSpec {
        key: "transcribe.lang",
        scope: SettingScope::Device,
        // "auto" = Whisper 自动语种检测（默认）；可设为 BCP-47 如 "zh"/"en"。
        // 导入首转 / 二次转写 / 说话人细分嵌入选档共用此语种（同源单一口径）。
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: TRANSCRIBE_LANG_HINTS,
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:transcribe.lang",
    },
    // ── 从链接导入（PRD-05-006/007，ADR-023）──────────────────────────────────────
    // 抓取是**显式动作**（粘链接 → 确认卡 → 开始），故这里只有"下次的初始值"与"环境参数"，
    // 没有任何能替用户静默决定是否联网的开关（PRD-05-031 的教训）。
    SettingSpec {
        key: "transcribe.fetch_media",
        scope: SettingScope::Device,
        // 默认仅音频：体积常为视频的 1/10~1/50 而转写效果等价；要对着画面校对字幕的人
        // 在确认卡上一键切「视频」，选择随任务走。
        //
        // `link_only`（转写完即删，只留文稿与来源地址）是最省磁盘的一档，但**不作默认**：
        // 源视频下架后连素材都没了，而"知识库自包含、可迁移"是 Vault 的价值主张
        // （PRD-05-004①）。要这个权衡是用户的选择。
        default: SettingDefault::Str("audio"),
        control: SettingControl::Select {
            options: &["audio", "video", "link_only"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:transcribe.fetch_media",
    },
    SettingSpec {
        key: "transcribe.fetch_proxy",
        scope: SettingScope::Device,
        // 空 = 不显式指定代理。GUI 应用继承的是 launchd 的最小环境，`http_proxy` 等
        // 环境变量在此不可用，故必须给一个显式入口，否则需要代理的站点在真机上恒失败。
        default: SettingDefault::Str(""),
        control: SettingControl::Text {
            format: TextFormat::Free,
        },
        requires_restart: false,
        i18n_key: "settings:transcribe.fetch_proxy",
    },
    SettingSpec {
        // 字幕导出默认带 BOM（PRD-11-007）：部分老旧播放器要它才认中文。作为「导出选项」
        // 对话框里 BOM 勾选的默认值，改一次记住。
        key: "export.utf8_bom",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:export.utf8_bom",
    },
    // 导出文件命名模板（PRD-11-007）：默认只有笔记名 = 既有行为；占位表与渲染归
    // `luna_core::filename_template`，批量导出仍在此基础上追加序号绝不覆盖。
    SettingSpec {
        key: "export.filename_template",
        scope: SettingScope::Device,
        default: SettingDefault::Str(luna_core::filename_template::DEFAULT_TEMPLATE),
        control: SettingControl::Text {
            format: TextFormat::ExportFilenameTemplate,
        },
        requires_restart: false,
        i18n_key: "settings:export.filename_template",
    },
    SettingSpec {
        key: "transcribe.fetch_tool_path",
        scope: SettingScope::Device,
        // 空 = 自动发现（Homebrew / pipx / MacPorts / PATH，见 `luna_fetch::tool`）。
        // 装在别处的用户在此显式指定——这是唯一需要用户"自己说清楚"的场景。
        default: SettingDefault::Str(""),
        control: SettingControl::Path {
            kind: PathKind::AbsoluteFile,
        },
        requires_restart: false,
        i18n_key: "settings:transcribe.fetch_tool_path",
    },
    // ── 知识复利（PRD-16 §3.5）────────────────────────────────────────────────────
    // 自动整理（ADR-134）：标签、录音 / 转写 / 对话整理成知识笔记、归入主题页、速记提炼共用这一档。
    // 触发点一律是边界事件（落盘、转写完成、会话终局），绝不挂高频写盘信号。
    SettingSpec {
        key: "knowledge.auto_organize",
        scope: SettingScope::Device,
        default: SettingDefault::Str("ask"),
        control: SettingControl::Select {
            options: AUTO_ORGANIZE_MODES,
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "settings:knowledge.auto_organize",
    },
    // 嵌入在服务端跑时，向量补建按向量空间各问一次（B1）：记问过的那个空间的 `runtime_digest`，
    // 换服务端或模型就再问。由 Rust 在发出那条提示时写，不进设置页。
    SettingSpec {
        key: "knowledge.semantic_server_asked_for",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::Text {
            format: TextFormat::Free,
        },
        requires_restart: false,
        i18n_key: "settings:knowledge.semantic_server_asked_for",
    },
    // 「找笔记」的向量只在这台电脑上算：升级前关过语义检索、或把它固定在本机的人为真
    // （`luna_config::retired`），用户自己重选运行方式时清掉。不进设置页。
    SettingSpec {
        key: "knowledge.semantic_local_only",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:knowledge.semantic_local_only",
    },
    // ── 文本朗读（TTS，PRD-01-042 / PRD-06-042，TDD-05 §9）────────────────────────
    SettingSpec {
        key: "speech.rate",
        scope: SettingScope::Device,
        // 朗读语速百分比：50–200（100 = 常速）。控制器映射为 AVSpeechUtterance.rate（0–1）。
        default: SettingDefault::Int(100),
        control: SettingControl::Number {
            min: 50,
            max: 200,
            step: 5,
            unit: SettingUnit::Percent,
            style: NumberStyle::Slider,
        },
        requires_restart: false,
        i18n_key: "settings:speech.rate",
    },
    SettingSpec {
        key: "speech.highlight",
        scope: SettingScope::Device,
        // 全文朗读时是否逐句高亮源文并跟随滚动（Live Preview / 源码模式，默认开，PRD-06-042）。
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:speech.highlight",
    },
    // ── 说话人细分（Advanced，PRD-04-054 / TDD-03 §10.2 / S12 结论 #5）────────────
    SettingSpec {
        key: "diarize.cluster_threshold",
        scope: SettingScope::Device,
        // 聚类阈值 0.70 → 整数 70（×100 存储，同降级阈值先例）；改动即重建细分
        // Provider 热生效。偏低易把同一人裂成多人、偏高易把多人并成一人（阈值敏感，
        // 随真实录音基准校准）。
        default: SettingDefault::Int(70),
        control: SettingControl::Number {
            min: 10,
            max: 95,
            step: 5,
            unit: SettingUnit::Percent,
            style: NumberStyle::Slider,
        },
        requires_restart: false,
        i18n_key: "settings:diarize.cluster_threshold",
    },
    // ── 录音快捷键（Shortcuts，Device，PRD-09-001 / TDD-05 §3）──────────────────
    SettingSpec {
        key: "shortcuts.recording_toggle",
        scope: SettingScope::Device,
        // P1 功能，UI 未启用前禁用/隐藏；键值格式同其他 shortcuts.*。
        default: SettingDefault::Str("cmd_or_ctrl+shift+r"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.recording_toggle",
    },
    SettingSpec {
        key: "shortcuts.recording_bookmark",
        scope: SettingScope::Device,
        // 录音中打点快捷键（无默认，空字符串 = 未绑定）。
        default: SettingDefault::Str(""),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.recording_bookmark",
    },
    // 立即隐藏 / 显示提词器（ADR-176 ⑤，PRD-20-007）：归「提词器」应用，应用没生效时不注册。
    SettingSpec {
        key: "shortcuts.teleprompter_toggle",
        scope: SettingScope::Device,
        default: SettingDefault::Str("ctrl+alt+h"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.teleprompter_toggle",
    },
    // 送进提词器（ADR-176 ⑨，PRD-20-021）：选中的文字，没有就剪贴板里的；归「提词器」应用。
    SettingSpec {
        key: "shortcuts.teleprompter_send",
        scope: SettingScope::Device,
        default: SettingDefault::Str("ctrl+alt+p"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.teleprompter_send",
    },
    // 「停止说话」（PRD-22-037 / TDD-18 §6.4 ⑤）：只在可发声的测试页、本场或语音对话里注册，停的是
    // 当前正在发声的一方；归「语音克隆」应用。
    SettingSpec {
        key: "shortcuts.voice_clone_stop",
        scope: SettingScope::Device,
        default: SettingDefault::Str("ctrl+alt+period"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.voice_clone_stop",
    },
    // 「说出当前稿」（PRD-22-066）：默认不绑，只在会议分身的本场里注册。
    SettingSpec {
        key: "shortcuts.voice_clone_speak",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.voice_clone_speak",
    },
    // 提词器浮窗的按键（ADR-176 ⑥，PRD-20-011）：只在浮窗显示时注册，收起即解绑；带修饰，
    // 避开系统的输入法切换（⌃Space / ⌃⌥Space）与切换桌面（⌃← / ⌃→）。
    teleprompter_shortcut(
        "shortcuts.teleprompter_play",
        "settings:shortcuts.teleprompter_play",
        "ctrl+alt+s",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_line_up",
        "settings:shortcuts.teleprompter_line_up",
        "ctrl+alt+up",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_line_down",
        "settings:shortcuts.teleprompter_line_down",
        "ctrl+alt+down",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_block_prev",
        "settings:shortcuts.teleprompter_block_prev",
        "ctrl+alt+pageup",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_block_next",
        "settings:shortcuts.teleprompter_block_next",
        "ctrl+alt+pagedown",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_faster",
        "settings:shortcuts.teleprompter_faster",
        "ctrl+alt+equal",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_slower",
        "settings:shortcuts.teleprompter_slower",
        "ctrl+alt+minus",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_current",
        "settings:shortcuts.teleprompter_current",
        "ctrl+alt+c",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_top",
        "settings:shortcuts.teleprompter_top",
        "ctrl+alt+0",
    ),
    teleprompter_shortcut(
        "shortcuts.teleprompter_close",
        "settings:shortcuts.teleprompter_close",
        "ctrl+alt+escape",
    ),
    SettingSpec {
        key: "shortcuts.live_caption",
        scope: SettingScope::Device,
        // 实时字幕面板全局快捷键（PRD-04-040；键值格式同其他 shortcuts.*）。
        default: SettingDefault::Str("cmd_or_ctrl+shift+k"),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key: "settings:shortcuts.live_caption",
    },
    // ── 实时字幕（Caption，Device，PRD-04-040）──────────────────────────────────
    SettingSpec {
        key: "caption.capture_source",
        scope: SettingScope::Device,
        // 实时字幕默认同时听取麦克风与系统声音，覆盖面对面交流、会议和视频听译三类主场景。
        // 可显式收窄为单麦克风 / 单系统音频；与录音采集源分键，两个任务的偏好互不污染。
        default: SettingDefault::Str("both"),
        control: SettingControl::Select {
            options: &["input_device", "system_loopback", "both"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:caption.capture_source",
    },
    SettingSpec {
        key: "caption.translation_enabled",
        scope: SettingScope::Device,
        // 字幕本身是会话不变量；实时翻译是否启用由设置统一拥有，HUD 不再提供临时复选项。
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:caption.translation_enabled",
    },
    SettingSpec {
        key: "caption.separate_translation",
        scope: SettingScope::Device,
        // 译文是否用**独立窗口**显示（true=原文窗仅原文、另开译文窗；false=同窗双语，默认）。
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:caption.separate_translation",
    },
    SettingSpec {
        key: "caption.font_size",
        scope: SettingScope::Device,
        // 字幕字号档：small/medium/large/xlarge（默认 large，影片字幕偏大）。
        default: SettingDefault::Str("large"),
        control: SettingControl::Select {
            options: &["small", "medium", "large", "xlarge"],
            // 下拉：四档字号在英文下已经贴着分段控件的宽度上限（Small/Medium/Large/Largest），
            // 再加一档或换一种语言就会裂成两排；档位数还会随可读性反馈调整。
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:caption.font_size",
    },
    SettingSpec {
        key: "caption.text_color",
        scope: SettingScope::Device,
        // 字幕文字颜色档（对标播放器字幕：white/yellow/cyan/green）：仅在覆盖视频的沉浸/透明
        // 场景生效（框体模式随主题文本色）。默认 white（影院字幕惯例）。
        default: SettingDefault::Str("white"),
        control: SettingControl::Select {
            options: &["white", "yellow", "cyan", "green"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "settings:caption.text_color",
    },
    SettingSpec {
        key: "caption.show_source",
        scope: SettingScope::Device,
        // 翻译开着时原文窗是否也显示原文（ADR-137 H6 补）：false = 只看译文（看外语片的电影
        // 字幕式）。翻译关着时恒显示原文，本项不起作用。HUD 工具药丸的「原文 / 双语 / 译文」
        // 三段与设置页是同一个值。
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:caption.show_source",
    },
    SettingSpec {
        key: "caption.translation_first",
        scope: SettingScope::Device,
        // 双语时译文在上、原文在下且小一号（电影双语字幕的排法：母语一眼读到，原文作参照）。
        // 默认 false：原文在上（会议场景里原文是主体）。
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "settings:caption.translation_first",
    },
    SettingSpec {
        key: "caption.text_opacity",
        scope: SettingScope::Device,
        // 沉浸模式**文字衬底**不透明度（0–100 百分比，逐行暗底紧贴文字）：0=纯描边无底、
        // 越大暗底越实（默认 55，兼顾亮色视频背景可读与不遮挡画面）。
        default: SettingDefault::Int(55),
        control: SettingControl::Number {
            min: 0,
            max: 100,
            step: 5,
            unit: SettingUnit::Percent,
            style: NumberStyle::Slider,
        },
        requires_restart: false,
        i18n_key: "settings:caption.text_opacity",
    },
    SettingSpec {
        key: "caption.frame_opacity",
        scope: SettingScope::Device,
        // **框体背景**不透明度（0–100 百分比，整块面板暗底衬，字幕条效果）：0=全透明（沉浸，
        // 纯悬浮文字）、越大整条越实。与文字衬底可独立叠加。默认半透明暗底（真机 2026-10-02：
        // 默认全透明时第一次打开看不出窗在哪、浅色内容上字也难认）；要沉浸自己拖到 0。
        default: SettingDefault::Int(60),
        control: SettingControl::Number {
            min: 0,
            max: 100,
            step: 5,
            unit: SettingUnit::Percent,
            style: NumberStyle::Slider,
        },
        requires_restart: false,
        i18n_key: "settings:caption.frame_opacity",
    },
    // ── 字幕窗记下的位置与尺寸（内部键，`is_internal` 前缀 `caption.window_`）──
    // 物理像素；宽 / 高为 0 = 还没记过，按默认定位。
    caption_window_geometry("caption.window_source_x"),
    caption_window_geometry("caption.window_source_y"),
    caption_window_geometry("caption.window_source_width"),
    caption_window_geometry("caption.window_source_height"),
    caption_window_geometry("caption.window_translation_x"),
    caption_window_geometry("caption.window_translation_y"),
    caption_window_geometry("caption.window_translation_width"),
    caption_window_geometry("caption.window_translation_height"),
    // ── 完整日历的视图（内部键，见 `is_internal`；PRD-24-018）──
    SettingSpec {
        key: "calendar.view",
        scope: SettingScope::Device,
        default: SettingDefault::Str("day"),
        control: SettingControl::Select {
            options: &["day", "week", "month"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "calendar.view",
    },
    // ── 提词器（内部键，`is_internal` 前缀 `teleprompter.`；ADR-162 ⑤ C4a）──
    // 面板上的按钮直接改这几个值；几何与字幕窗同一套记法。
    teleprompter_number("teleprompter.font_size", 40, 20, 120, 2),
    teleprompter_number("teleprompter.line_width", 70, 40, 100, 5),
    teleprompter_number("teleprompter.speed", 40, 5, 200, 5),
    SettingSpec {
        key: "teleprompter.mirror",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "teleprompter.mirror",
    },
    caption_window_geometry("teleprompter.window_x"),
    caption_window_geometry("teleprompter.window_y"),
    caption_window_geometry("teleprompter.window_width"),
    caption_window_geometry("teleprompter.window_height"),
    // 尽量不被录屏 / 屏幕共享捕获（ADR-176 ⑤，PRD-20-007）：默认开；只在「提词器」应用生效时起作用。
    SettingSpec {
        key: "teleprompter.capture_hidden",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "teleprompter.capture_hidden",
    },
    // 开始前倒计时秒数（ADR-176 ⑤，PRD-20-009）：倒计时结束才开始滚动与跟读。
    SettingSpec {
        key: "teleprompter.countdown_secs",
        scope: SettingScope::Device,
        default: SettingDefault::Str("3"),
        control: SettingControl::Select {
            options: &["0", "3", "5"],
            style: SelectStyle::Segmented,
        },
        requires_restart: false,
        i18n_key: "teleprompter.countdown_secs",
    },
    // 遥控模式（ADR-176 ⑥，PRD-20-012）：浮窗显示时另注册一组不带修饰的键，给翻页器与脚踏板；
    // 默认关，开着时浮窗上常亮「遥控中」。
    SettingSpec {
        key: "teleprompter.remote_enabled",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "teleprompter.remote_enabled",
    },
    // 跟读的总开关（ADR-176 ④，PRD-20-005）：用户开、默认关；关着时面板没有跟读控件、不碰麦克风。
    SettingSpec {
        key: "teleprompter.follow_enabled",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(false),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "teleprompter.follow_enabled",
    },
    // 语音克隆的输出设备（TDD-18 §6.4 ①）：空 = 跟随系统默认，否则是设备的稳定 UID；指定设备不在即
    // 拒播、不回落。内部键（`is_internal` 前缀 `voice_clone.`）：入口在应用自己的空间里（PRD-22-004）。
    SettingSpec {
        key: "voice_clone.output_device",
        scope: SettingScope::Device,
        default: SettingDefault::Str(""),
        control: SettingControl::Text {
            format: TextFormat::Free,
        },
        requires_restart: false,
        i18n_key: "voice_clone.output_device",
    },
    // 语音克隆的合成语速（协议 v22 握手 `speed`）：按百分比存（100 = 1.0 倍），范围与步长取自
    // `SpeakSpeed` 的常量——服务端对越界、不合步长一律拒绝，这里的滑块只能给出合法值。内部键：入口在
    // 应用自己的测试页（PRD-22-004），与输出设备同一处。
    SettingSpec {
        key: "voice_clone.speed",
        scope: SettingScope::Device,
        default: SettingDefault::Int(luna_core::SpeakSpeed::DEFAULT.percent() as i64),
        control: SettingControl::Number {
            min: luna_core::SpeakSpeed::MIN_PERCENT as i64,
            max: luna_core::SpeakSpeed::MAX_PERCENT as i64,
            step: luna_core::SpeakSpeed::STEP_PERCENT as i64,
            unit: SettingUnit::Percent,
            style: NumberStyle::Slider,
        },
        requires_restart: false,
        i18n_key: "voice_clone.speed",
    },
    // 测试页本机合成记录保留最近多少条（PRD-22-042）：`0` = 全部保留（默认），超出从最旧的删起。
    // 内部键：入口在应用自己的测试页（PRD-22-004）。上限与 `voice_clone::history::KEEP_MAX` 一致
    // （那边有用例钉住）。
    SettingSpec {
        key: "voice_clone.history_keep",
        scope: SettingScope::Device,
        default: SettingDefault::Int(0),
        control: SettingControl::Number {
            min: 0,
            max: 1000,
            step: 1,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "voice_clone.history_keep",
    },
    // 本机合成（ADR-186，TDD-18 §6.10）：用这台设备合成本人的声音。设备级（开关与下载的模型归这台
    // 设备，本机参考与资格归账户），默认开（要本机组件）——安装语音克隆时的确认框里可以关，「删除本机组件」写成关、「下载本机组件」写成开；内部键：入口在应用自己的
    // 「我的声音」页（PRD-22-004）。
    SettingSpec {
        key: "voice_clone.local_fallback",
        scope: SettingScope::Device,
        default: SettingDefault::Bool(true),
        control: SettingControl::Toggle,
        requires_restart: false,
        i18n_key: "voice_clone.local_fallback",
    },
    // 合成方式（ADR-186 ③）：自动（默认，先走盲听比较选中的一边，没比较过本机优先）/ 本机（严格不走云端）。
    // 设备级：取舍看这台设备的内存；内部键，入口同上。
    SettingSpec {
        key: "voice_clone.synthesis",
        scope: SettingScope::Device,
        default: SettingDefault::Str("auto"),
        control: SettingControl::Select {
            options: &["auto", "local"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "voice_clone.synthesis",
    },
    // 盲听选出的偏好（ADR-186 ③）：「自动」先走哪边——没比较过 / 本机 / 云端。设备级、不同步；
    // 内部键，只由「我的声音」页的盲听比较写入。
    SettingSpec {
        key: "voice_clone.preferred_leg",
        scope: SettingScope::Device,
        default: SettingDefault::Str("unset"),
        control: SettingControl::Select {
            options: &["unset", "local", "cloud"],
            style: SelectStyle::Dropdown,
        },
        requires_restart: false,
        i18n_key: "voice_clone.preferred_leg",
    },
    // 会议分身自动档说之前倒数几秒（PRD-22-031）。不提供 0：没有倒数就没机会拦下说错的话。内部键，
    // 入口在选了「自动」之后的旁边。
    SettingSpec {
        key: "voice_clone.countdown",
        scope: SettingScope::Device,
        default: SettingDefault::Int(2),
        control: SettingControl::Number {
            min: 1,
            max: 10,
            step: 1,
            unit: SettingUnit::Second,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: "voice_clone.countdown",
    },
    // 一方应用的启用状态（ADR-165 ③）：内部键（`is_internal` 前缀 `apps.`），只由「应用」页的
    // 启用 / 停用改；与活动栏布局同一归属层（设备）、同一种值（每个应用一位开关，默认全关）。
    SettingSpec {
        key: crate::apps::APPS_ENABLED_KEY,
        scope: SettingScope::Device,
        default: SettingDefault::StringList(crate::apps::APPS_ENABLED_DEFAULT),
        control: SettingControl::OrderedToggleList {
            options: crate::apps::APP_OPTIONS,
            hidden_prefix: crate::apps::APPS_OFF_PREFIX,
            min_visible: 0,
        },
        requires_restart: false,
        i18n_key: "apps.enabled",
    },
    // 一方应用的安装状态（ADR-168 ②）：与 `apps.enabled` 同形；应用生效 = 已安装 ∧ 已启用，
    // 只由「应用」页的安装 / 卸载改。
    SettingSpec {
        key: crate::apps::APPS_INSTALLED_KEY,
        scope: SettingScope::Device,
        default: SettingDefault::StringList(crate::apps::APPS_INSTALLED_DEFAULT),
        control: SettingControl::OrderedToggleList {
            options: crate::apps::APP_OPTIONS,
            hidden_prefix: crate::apps::APPS_OFF_PREFIX,
            min_visible: 0,
        },
        requires_restart: false,
        i18n_key: "apps.installed",
    },
];

/// 提词器浮窗的一个按键（ADR-176 ⑥）：全局作用域，但只在浮窗显示时由 Rust 注册。
const fn teleprompter_shortcut(
    key: &'static str,
    i18n_key: &'static str,
    default: &'static str,
) -> SettingSpec {
    SettingSpec {
        key,
        scope: SettingScope::Device,
        default: SettingDefault::Str(default),
        control: SettingControl::Shortcut {
            scope: ShortcutScope::Global,
        },
        requires_restart: false,
        i18n_key,
    }
}

/// 提词器的数值偏好（字号 px、行宽 %、滚动速度 px/s）：内部键，由面板按钮步进。
const fn teleprompter_number(
    key: &'static str,
    default: i64,
    min: i64,
    max: i64,
    step: i64,
) -> SettingSpec {
    SettingSpec {
        key,
        scope: SettingScope::Device,
        default: SettingDefault::Int(default),
        control: SettingControl::Number {
            min,
            max,
            step,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: key,
    }
}

/// 字幕窗几何的内部键规格（四个数一组、两扇窗各一组，形态完全相同）。范围放宽到多屏
/// 物理像素坐标的量级（两块 5K 并排，x 就过万）。
const fn caption_window_geometry(key: &'static str) -> SettingSpec {
    SettingSpec {
        key,
        scope: SettingScope::Device,
        default: SettingDefault::Int(0),
        control: SettingControl::Number {
            min: -100_000,
            max: 100_000,
            step: 1,
            unit: SettingUnit::None,
            style: NumberStyle::Stepper,
        },
        requires_restart: false,
        i18n_key: key,
    }
}

/// 按 key 查规格。
#[must_use]
pub fn spec(key: &str) -> Option<&'static SettingSpec> {
    SETTINGS.iter().find(|s| s.key == key)
}

/// 取值被拒绝的原因（**稳定 code**：IPC 原样透出，前端按 code 取本地化文案，不解析人话）。
#[derive(Clone, Debug, PartialEq)]
pub enum Rejection {
    /// 基础类型不符（如给 bool 项写字符串）。
    Type {
        /// 期望的类型名。
        expected: &'static str,
    },
    /// 不在声明的选项集合内。
    NotAnOption,
    /// 越界（含 IPC 可表达范围）。
    OutOfRange {
        /// 下界。
        min: i64,
        /// 上界。
        max: i64,
    },
    /// 路径必须是 Vault 内相对目录（拒绝绝对路径与 `..` 穿越）。
    NotVaultRelative,
    /// 导出命名模板不合法（空 / 花括号不成对 / 未知占位 / 非法字符）。
    BadFilenameTemplate {
        /// 原因（英文机器话，前端只按码取文案）。
        reason: String,
    },
    /// 快捷键语法非法（空组合 / 多主键 / 裸键）。
    ShortcutSyntax,
    /// 保留编辑组合只允许双击模式。
    ShortcutReservedEditing,
    /// 主键不在词表内（录制器认不出的键 / 手改配置写了个注册不上的名字）。
    ShortcutUnknownKey,
    /// 应用内快捷键绑到了编辑器固定占用的组合（[`crate::shortcut::is_editor_reserved_combo`]）：
    /// 编辑器与工作区会同时响应同一次按键。
    ShortcutEditorKey,
    /// 一段话超过了字数上限。
    TextTooLong {
        /// 上限（字符）。
        max: usize,
    },
}

impl Rejection {
    /// 稳定 code（前端映射本地化文案）。
    #[must_use]
    pub const fn code(&self) -> &'static str {
        match self {
            Self::Type { .. } => "SETTING_TYPE",
            Self::NotAnOption => "SETTING_OPTION",
            Self::OutOfRange { .. } => "SETTING_RANGE",
            Self::NotVaultRelative => "SETTING_PATH",
            Self::BadFilenameTemplate { .. } => "SETTING_FILENAME_TEMPLATE",
            Self::ShortcutSyntax => "SETTING_SHORTCUT",
            Self::ShortcutReservedEditing => "SETTING_SHORTCUT_RESERVED",
            Self::ShortcutUnknownKey => "SETTING_SHORTCUT_KEY",
            Self::ShortcutEditorKey => "SETTING_SHORTCUT_EDITOR",
            // **未知选项与越界复用既有码**（`SETTING_OPTION` / `SETTING_RANGE`）：
            // 它们与既有拒绝理由逐字相同，另起 `SETTING_UNKNOWN_OPTION` /
            // `SETTING_OUT_OF_RANGE` 只是给同一件事第二个名字，而每个调用方都要为此
            // 多写一条一模一样的分支。新码只给真正的新失败模式。
            Self::TextTooLong { .. } => "SETTING_TEXT_TOO_LONG",
        }
    }

    /// 供日志/持久化错误的可读原因（**不含用户内容**，只含约束本身）。
    #[must_use]
    pub fn reason(&self) -> String {
        match self {
            Self::Type { expected } => format!("expected {expected}"),
            Self::NotAnOption => "not an allowed option".to_owned(),
            Self::OutOfRange { min, max } => format!("out of range [{min}, {max}]"),
            Self::NotVaultRelative => "must be a vault-relative directory".to_owned(),
            Self::BadFilenameTemplate { reason } => format!("export filename template: {reason}"),
            Self::ShortcutSyntax => "invalid shortcut syntax".to_owned(),
            Self::ShortcutReservedEditing => {
                "reserved editing combo requires double-tap".to_owned()
            }
            Self::ShortcutUnknownKey => "shortcut main key is not in the vocabulary".to_owned(),
            Self::ShortcutEditorKey => "combo is taken by the editor".to_owned(),
            Self::TextTooLong { max } => format!("text longer than {max} characters"),
        }
    }
}

/// 校验一个值是否满足该设置的控件契约（类型 + 选项 + 范围 + 语法）。
///
/// **单一校验点**：`set_setting`（用户改值）与配置文件加载（`validate_persisted_value`）
/// 共用；此前后端只比对基础类型，`speech.rate = -3`、`appearance.theme = "banana"`
/// 之类的值可以直接落进配置文件，再在各消费点以不可预期的方式回退。
///
/// # Errors
/// 值不满足契约时返回具体 [`Rejection`]。
pub fn validate(spec: &SettingSpec, value: &SettingValue) -> Result<(), Rejection> {
    let expect_str = |value: &SettingValue| -> Result<String, Rejection> {
        value
            .as_str()
            .map(str::to_owned)
            .ok_or(Rejection::Type { expected: "str" })
    };
    match spec.control {
        SettingControl::Toggle => {
            value
                .as_bool()
                .ok_or(Rejection::Type { expected: "bool" })?;
        }
        SettingControl::Select { options, .. } => {
            let text = expect_str(value)?;
            if !options.contains(&text.as_str()) {
                return Err(Rejection::NotAnOption);
            }
        }
        SettingControl::Number { min, max, .. } => {
            let n = value.as_int().ok_or(Rejection::Type { expected: "int" })?;
            if n < min || n > max {
                return Err(Rejection::OutOfRange { min, max });
            }
            if !value.fits_i32() {
                return Err(Rejection::OutOfRange { min, max });
            }
        }
        SettingControl::ModelAssignment { .. } | SettingControl::AudioInputDevice => {
            expect_str(value)?;
        }
        // 校验的输入**是归一化之后的值**（`normalize` 先跑，见其文档）：这里不再补
        // scheme，只裁决"补完还是不合法"。两件事分开，是为了让"补得出来的"永远不打扰
        // 用户，"补不出来的"永远不静默通过。
        SettingControl::Text { format } => {
            let text = expect_str(value)?;
            match format {
                TextFormat::Free => {}
                TextFormat::Paragraph { max_chars } => {
                    if text.chars().count() > max_chars {
                        return Err(Rejection::TextTooLong { max: max_chars });
                    }
                }
                TextFormat::ContentId => {
                    luna_content_schema::ContentId::parse(&text)
                        .map_err(|_| Rejection::NotAnOption)?;
                }
                TextFormat::ExportFilenameTemplate => {
                    luna_core::filename_template::validate(&text).map_err(|e| {
                        Rejection::BadFilenameTemplate {
                            reason: e.to_string(),
                        }
                    })?;
                }
            }
        }
        SettingControl::Path { kind } => {
            let text = expect_str(value)?;
            if kind == PathKind::VaultRelativeDir && !is_vault_relative_dir(&text) {
                return Err(Rejection::NotVaultRelative);
            }
        }
        // 有序开关列表只校验形状：内容层面的一切偏差（未知 id / 重复 / 锁定项被隐藏 / 缺项）
        // 都在 [`normalize`] 里按封闭定义域归一——它们不是用户能"写错"的东西（见那里的说明）。
        SettingControl::OrderedToggleList { .. } => {
            value.as_string_list().ok_or(Rejection::Type {
                expected: "string_list",
            })?;
        }
        SettingControl::Shortcut { scope } => {
            let text = expect_str(value)?;
            if text.trim().is_empty() {
                return Ok(()); // 空 = 未绑定，是合法状态
            }
            let binding = crate::shortcut::parse_binding(&text).map_err(|e| match e {
                crate::shortcut::ParseError::Syntax => Rejection::ShortcutSyntax,
                crate::shortcut::ParseError::UnknownKey => Rejection::ShortcutUnknownKey,
            })?;
            if binding.combo.is_reserved_editing() && !binding.double_tap {
                return Err(Rejection::ShortcutReservedEditing);
            }
            // 应用内快捷键由窗口级监听判定，编辑器的键由编辑器自己处理——两者绑同一个组合，
            // 一次按键两边都响（W3）。全局热键在系统层截走按键，不在此列。
            if scope == ShortcutScope::InApp && binding.combo.is_editor_reserved() {
                return Err(Rejection::ShortcutEditorKey);
            }
        }
    }
    Ok(())
}

/// Vault 相对目录判定：空（= 库根）合法；绝对路径、盘符、`..` 穿越一律拒绝。
fn is_vault_relative_dir(path: &str) -> bool {
    let trimmed = path.trim();
    if trimmed.is_empty() {
        return true;
    }
    if trimmed.starts_with('/') || trimmed.starts_with('\\') || trimmed.starts_with('~') {
        return false;
    }
    if trimmed.chars().nth(1) == Some(':') {
        return false; // Windows 盘符
    }
    !trimmed
        .split(['/', '\\'])
        .any(|segment| segment == ".." || segment.trim() != segment)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 每个设置的**默认值必须自洽**：默认值本身要能通过自己的控件契约校验。
    /// 否则「恢复默认」会写进一个随即被校验拒绝的值，或加载即判损坏。
    #[test]
    fn every_default_satisfies_its_own_control() {
        for spec in SETTINGS {
            let value = spec.default.to_value();
            assert!(
                validate(spec, &value).is_ok(),
                "{} 的默认值不满足自身控件契约：{:?}",
                spec.key,
                validate(spec, &value)
            );
        }
    }

    /// 控件与基础类型必须匹配（Toggle↔bool / Number↔int / 有序开关列表↔string_list / 其余↔str）。
    #[test]
    fn control_matches_value_type() {
        for spec in SETTINGS {
            let expected = match spec.control {
                SettingControl::Toggle => "bool",
                SettingControl::Number { .. } => "int",
                SettingControl::OrderedToggleList { .. } => "string_list",
                _ => "str",
            };
            assert_eq!(
                spec.default.to_value().kind(),
                expected,
                "{} 的控件与取值类型不符",
                spec.key
            );
        }
    }

    /// 数值控件的区间必须有意义（min < max、step 为正、默认落在区间内）。
    #[test]
    fn number_controls_declare_sane_ranges() {
        for spec in SETTINGS {
            if let SettingControl::Number { min, max, step, .. } = spec.control {
                assert!(min < max, "{} 的区间为空", spec.key);
                assert!(step > 0, "{} 的步长必须为正", spec.key);
            }
        }
    }

    /// 选项集合不得为空，且不得有重复项（重复项会渲染出两条一样的下拉项）。
    #[test]
    fn select_controls_declare_non_empty_unique_options() {
        for spec in SETTINGS {
            if let SettingControl::Select { options, .. } = spec.control {
                assert!(!options.is_empty(), "{} 的选项集合为空", spec.key);
                let mut sorted = options.to_vec();
                sorted.sort_unstable();
                let len = sorted.len();
                sorted.dedup();
                assert_eq!(sorted.len(), len, "{} 的选项有重复", spec.key);
            }
        }
    }

    /// 语种提示 = `auto` + 翻译目标语言全集（两份常量不许各自漂移）。
    #[test]
    fn lang_hints_extend_translate_targets() {
        assert_eq!(TRANSCRIBE_LANG_HINTS[0], "auto");
        assert_eq!(&TRANSCRIBE_LANG_HINTS[1..], TRANSLATE_TARGET_LANGS);
    }

    /// 说明文案 key 由标签 key 约定派生（一处定义，CI 校验两语种在场）。
    #[test]
    fn desc_key_is_derived_from_label_key() {
        let spec = spec("privacy.strict_local").unwrap();
        assert_eq!(spec.desc_i18n_key(), "settings:privacy.strict_local_desc");
    }

    /// 不提供 0 秒：没有倒数就没机会拦下说错的话（PRD-22-031）。
    #[test]
    fn countdown_defaults_to_two_and_rejects_zero_and_eleven() {
        let spec = spec("voice_clone.countdown").unwrap();
        assert!(matches!(spec.default, SettingDefault::Int(2)));
        for (seconds, ok) in [(0, false), (1, true), (10, true), (11, false)] {
            assert_eq!(
                validate(spec, &SettingValue::Int(seconds)).is_ok(),
                ok,
                "{seconds}"
            );
        }
        let SettingControl::Number { unit, .. } = spec.control else {
            panic!("数字框");
        };
        assert_eq!(unit, SettingUnit::Second);
    }

    #[test]
    fn validate_rejects_out_of_contract_values() {
        let rate = spec("speech.rate").unwrap();
        let SettingControl::Number { min, max, .. } = rate.control else {
            panic!("语速是数值项");
        };
        assert!(validate(rate, &SettingValue::Int(min)).is_ok());
        assert_eq!(
            validate(rate, &SettingValue::Int(-3)),
            Err(Rejection::OutOfRange { min, max })
        );
        assert_eq!(
            validate(rate, &SettingValue::Str("3".into())),
            Err(Rejection::Type { expected: "int" })
        );

        let theme = spec("appearance.theme").unwrap();
        assert!(validate(theme, &SettingValue::Str("dark".into())).is_ok());
        assert_eq!(
            validate(theme, &SettingValue::Str("banana".into())),
            Err(Rejection::NotAnOption)
        );

        let dir = spec("vault.notes_dir").unwrap();
        assert!(validate(dir, &SettingValue::Str("Notes/2026".into())).is_ok());
        assert_eq!(
            validate(dir, &SettingValue::Str("/etc".into())),
            Err(Rejection::NotVaultRelative)
        );
        assert_eq!(
            validate(dir, &SettingValue::Str("../外面".into())),
            Err(Rejection::NotVaultRelative)
        );

        let hotkey = spec("shortcuts.voice_input").unwrap();
        assert!(validate(hotkey, &SettingValue::Str(String::new())).is_ok());
        assert!(validate(hotkey, &SettingValue::Str("cmd_or_ctrl+shift+v".into())).is_ok());
        assert_eq!(
            validate(hotkey, &SettingValue::Str("v".into())),
            Err(Rejection::ShortcutSyntax)
        );
        assert_eq!(
            validate(hotkey, &SettingValue::Str("cmd_or_ctrl+c".into())),
            Err(Rejection::ShortcutReservedEditing)
        );
        // 词表之外的主键在写入时就被拒（此前一路存进去，到注册那一步才静默失败）。
        assert_eq!(
            validate(hotkey, &SettingValue::Str("cmd_or_ctrl+shift+dead".into())),
            Err(Rejection::ShortcutUnknownKey)
        );
        assert!(validate(
            hotkey,
            &SettingValue::Str("double_tap:cmd_or_ctrl+c".into())
        )
        .is_ok());
    }

    /// 伪开关（只有一个合法取值 / 全仓无消费者）不得回到注册表。
    #[test]
    fn retired_placeholder_keys_stay_unregistered() {
        for key in [
            "recording.format",
            "recording.sample_rate",
            "recording.playback_highlight",
            "notifications.frontmost_suppression",
            "vault.root",
            "provider.default_llm",
            "provider.default_llm_model",
            "provider.realtime_llm_model",
            "provider.default_asr_model_path",
            "provider.batch_asr_model_path",
            "knowledge.embed_model",
            "provider.openai_api_key",
        ] {
            assert!(spec(key).is_none(), "{key} 是已下线的伪开关，不应重新登记");
        }
    }

    #[test]
    fn keys_are_unique() {
        let mut keys: Vec<&str> = SETTINGS.iter().map(|s| s.key).collect();
        keys.sort_unstable();
        let len = keys.len();
        keys.dedup();
        assert_eq!(keys.len(), len, "设置 key 必须唯一");
    }

    #[test]
    fn spec_lookup_and_retired_keys() {
        assert!(spec("privacy.strict_local").is_some());
        assert!(spec("nonexistent").is_none());
        assert!(spec("provider.openai_api_key").is_none());
    }

    #[test]
    fn default_strict_local_is_false() {
        let spec = spec("privacy.strict_local").unwrap();
        assert_eq!(spec.default.to_value(), SettingValue::Bool(false));
    }

    #[test]
    fn voice_input_settings_are_registered_with_mvp_defaults() {
        assert_eq!(
            spec("voice_input.auto_refine").unwrap().default.to_value(),
            SettingValue::Bool(true)
        );
        assert_eq!(
            spec("voice_input.landing_mode").unwrap().default.to_value(),
            SettingValue::Str("inject".into())
        );
        assert_eq!(
            spec("voice_input.lang_hint").unwrap().default.to_value(),
            SettingValue::Str("auto".into())
        );
        assert_eq!(
            spec("voice_input.translate_enabled")
                .unwrap()
                .default
                .to_value(),
            SettingValue::Bool(false)
        );
        assert_eq!(
            spec("voice_input.translate_target_lang")
                .unwrap()
                .default
                .to_value(),
            SettingValue::Str("en".into())
        );
        assert_eq!(
            spec("ai.local_model.transcription")
                .unwrap()
                .default
                .to_value(),
            SettingValue::Str(String::new())
        );
    }

    #[test]
    fn vault_settings_are_registered_as_vault_scope() {
        for key in [
            "vault.templates_dir",
            "vault.trash_retention_days",
            "vault.snapshot_max_versions",
            "vault.ai_artifacts_dir",
            "vault.notes_dir",
            "vault.quick_notes_dir",
            "vault.recordings_dir",
            "vault.chats_dir",
            "vault.creator_dir",
            "vault.teleprompter_dir",
            "vault.voice_clone_dir",
            "vault.translate_space_dir",
            "vault.knowledge_dir",
        ] {
            assert_eq!(spec(key).unwrap().scope, SettingScope::Vault, "{key}");
        }
    }

    #[test]
    fn note_type_dir_settings_have_expected_defaults() {
        for (key, dir) in [
            ("vault.notes_dir", "Notes"),
            ("vault.quick_notes_dir", "QuickNotes"),
            ("vault.recordings_dir", "Recordings"),
            ("vault.chats_dir", "Chats"),
            ("vault.creator_dir", "Creator"),
            ("vault.teleprompter_dir", "Teleprompter"),
            ("vault.voice_clone_dir", "Voice Clone"),
            ("vault.translate_space_dir", "TranslateSpace"),
            ("vault.knowledge_dir", "Knowledge"),
        ] {
            assert_eq!(
                spec(key).unwrap().default.to_value(),
                SettingValue::Str(dir.into()),
                "{key}"
            );
        }
    }

    #[test]
    fn phase6_mvp0_settings_are_registered() {
        for key in [
            "onboarding.completed",
            "notifications.system_enabled",
            "appearance.theme",
            "appearance.language",
            "shortcuts.popup_translate",
            "shortcuts.voice_input",
            "shortcuts.quick_chat",
            "shortcuts.quick_switcher",
        ] {
            assert!(spec(key).is_some(), "missing setting: {key}");
        }
    }

    #[test]
    fn workspace_commands_are_rebindable_in_app_shortcuts() {
        // W3：命令注册表里原本写死键位的工作区命令，全部改由设置声明（应用内、设备级）。
        for (key, default) in [
            ("shortcuts.command_palette", "cmd_or_ctrl+p"),
            ("shortcuts.vault_search", "cmd_or_ctrl+shift+f"),
            ("shortcuts.toggle_sidebar", "cmd_or_ctrl+backslash"),
            ("shortcuts.open_settings", "cmd_or_ctrl+comma"),
            ("shortcuts.reopen_closed_tab", "cmd_or_ctrl+shift+t"),
            ("shortcuts.toggle_reading_view", "cmd_or_ctrl+e"),
            ("shortcuts.ai_composer", "cmd_or_ctrl+j"),
        ] {
            let spec = spec(key).unwrap_or_else(|| panic!("missing {key}"));
            assert_eq!(spec.scope, SettingScope::Device);
            assert!(matches!(
                spec.control,
                SettingControl::Shortcut {
                    scope: ShortcutScope::InApp
                }
            ));
            assert_eq!(spec.default.to_value(), SettingValue::Str(default.into()));
            assert!(
                validate(spec, &spec.default.to_value()).is_ok(),
                "{key} 的默认值得过校验"
            );
        }
    }

    #[test]
    fn in_app_shortcuts_cannot_take_editor_keys_but_global_ones_are_not_judged_here() {
        let in_app = spec("shortcuts.command_palette").unwrap();
        assert_eq!(
            validate(in_app, &SettingValue::Str("cmd_or_ctrl+b".into())),
            Err(Rejection::ShortcutEditorKey),
            "⌘B 是编辑器的加粗"
        );
        assert!(validate(in_app, &SettingValue::Str("cmd_or_ctrl+shift+p".into())).is_ok());
        let global = spec("shortcuts.quick_chat").unwrap();
        assert!(validate(global, &SettingValue::Str("cmd_or_ctrl+alt+t".into())).is_ok());
    }

    #[test]
    fn quick_switcher_shortcuts_setting_is_device_scope() {
        let spec = spec("shortcuts.quick_switcher").unwrap();
        assert_eq!(spec.scope, SettingScope::Device);
        assert_eq!(
            spec.default.to_value(),
            SettingValue::Str("cmd_or_ctrl+o".into())
        );
        assert_eq!(spec.i18n_key, "settings:shortcuts.quick_switcher");
    }

    #[test]
    fn writing_view_modes_are_device_scope_bools_defaulting_off() {
        // PRD-06-014（Typora 对标）：打字机/专注模式为设备级写作偏好，默认关。
        for key in ["editor.typewriter_mode", "editor.focus_mode"] {
            let s = spec(key).unwrap();
            assert_eq!(s.scope, SettingScope::Device);
            assert_eq!(s.default.to_value(), SettingValue::Bool(false));
        }
    }

    #[test]
    fn format_toolbar_visibility_is_device_scope_bool_defaulting_off() {
        let s = spec("editor.show_format_toolbar").unwrap();
        assert_eq!(s.scope, SettingScope::Device);
        assert_eq!(s.default.to_value(), SettingValue::Bool(false));
    }

    #[test]
    fn floating_menu_summary_style_defaults_to_bullets() {
        let spec = spec("editor.floating_summary_style").unwrap();
        assert_eq!(spec.scope, SettingScope::Device);
        assert_eq!(spec.default.to_value(), SettingValue::Str("bullets".into()));
    }

    #[test]
    fn floating_menu_context_is_device_scope_toggle_defaulting_on() {
        let spec = spec("editor.floating_context").unwrap();
        assert_eq!(spec.scope, SettingScope::Device);
        assert_eq!(spec.default.to_value(), SettingValue::Bool(true));
        assert_eq!(spec.i18n_key, "settings:editor.floating_context");
    }

    #[test]
    fn onboarding_settings_are_device_scope() {
        assert_eq!(
            spec("onboarding.completed").unwrap().scope,
            SettingScope::Device
        );
    }

    #[test]
    fn appearance_settings_are_device_scope() {
        for key in [
            "appearance.theme",
            "appearance.theme_family",
            "appearance.language",
            "appearance.reduce_motion",
            "appearance.ui_size",
            "appearance.high_contrast",
        ] {
            assert_eq!(spec(key).unwrap().scope, SettingScope::Device, "{key}");
        }
    }

    #[test]
    fn development_schema_has_no_legacy_migrations() {
        assert_eq!(CURRENT_SCHEMA_VERSION, 1);
    }

    // ── Task 8：录音/实时/降级/快捷键 设置注册 ───────────────────────────────

    #[test]
    fn recording_core_settings_are_registered_with_correct_defaults() {
        assert_eq!(
            spec("recording.capture_source").unwrap().default.to_value(),
            SettingValue::Str("input_device".into()),
            "默认采集源应为 input_device"
        );
    }

    #[test]
    fn realtime_settings_are_registered_with_correct_defaults() {
        assert_eq!(
            spec("realtime.transcribe_enabled")
                .unwrap()
                .default
                .to_value(),
            SettingValue::Bool(true),
            "实时转写默认开"
        );
        assert_eq!(
            spec("realtime.translate_enabled")
                .unwrap()
                .default
                .to_value(),
            SettingValue::Bool(false),
            "实时转译默认关（P1/UI 隐藏）"
        );
        assert_eq!(
            spec("realtime.transcribe_lang").unwrap().default.to_value(),
            SettingValue::Str("auto".into()),
            "默认转写语种为 auto"
        );
        assert_eq!(
            spec("realtime.translate_target_lang")
                .unwrap()
                .default
                .to_value(),
            SettingValue::Str("en".into()),
            "实时转译默认外语为 en（母语默认 zh → 中文语音译成英文，智能双向规避同语）"
        );
    }

    #[test]
    fn caption_capture_defaults_to_both_sources_independently_from_recording() {
        assert_eq!(
            spec("caption.capture_source").unwrap().default.to_value(),
            SettingValue::Str("both".into()),
            "实时字幕默认应同时采集麦克风与系统声音"
        );
        assert_eq!(
            spec("caption.translation_enabled")
                .unwrap()
                .default
                .to_value(),
            SettingValue::Bool(true),
            "实时字幕默认启用翻译，开关由字幕设置单点拥有"
        );
        assert_eq!(
            spec("recording.capture_source").unwrap().default.to_value(),
            SettingValue::Str("input_device".into()),
            "字幕默认不得反向改变录音默认"
        );
    }

    #[test]
    fn recording_shortcut_settings_are_device_scope() {
        let toggle = spec("shortcuts.recording_toggle").unwrap();
        assert_eq!(toggle.scope, SettingScope::Device);
        assert_eq!(
            toggle.default.to_value(),
            SettingValue::Str("cmd_or_ctrl+shift+r".into()),
            "录音热键默认值"
        );

        let bookmark = spec("shortcuts.recording_bookmark").unwrap();
        assert_eq!(bookmark.scope, SettingScope::Device);
        // 打点热键无默认（空字符串 = 未绑定）。
        assert_eq!(
            bookmark.default.to_value(),
            SettingValue::Str("".into()),
            "打点热键默认应为空（未绑定）"
        );
    }

    #[test]
    fn all_recording_settings_are_device_scope_and_have_i18n_keys() {
        let recording_keys = [
            "recording.input_device",
            "recording.capture_source",
            "realtime.transcribe_enabled",
            "realtime.translate_enabled",
            "realtime.transcribe_lang",
            "realtime.translate_target_lang",
        ];
        for key in recording_keys {
            let s = spec(key).unwrap_or_else(|| panic!("missing setting: {key}"));
            assert_eq!(
                s.scope,
                SettingScope::Device,
                "{key} should be Device scope"
            );
            assert!(!s.i18n_key.is_empty(), "{key} missing i18n_key");
        }
    }

    #[test]
    fn popup_translate_aligns_with_other_global_shortcuts() {
        // 对齐后：弹窗翻译 = 单一 `shortcuts.popup_translate` 键（默认双击复制键，与其余全局
        // 快捷键同构，可切普通/双击模式）。备用键/双击开关债已删除。
        let gesture = spec("shortcuts.popup_translate").unwrap();
        assert_eq!(gesture.scope, SettingScope::Device);
        assert_eq!(
            gesture.default.to_value(),
            SettingValue::Str("double_tap:cmd_or_ctrl+c".into())
        );

        // 冗余/展示标签债已删除：备用键与双击开关并入统一键；显示一律派生自真实绑定。
        for key in [
            "shortcuts.popup_translate_backup",
            "shortcuts.popup_translate_enabled",
            "shortcuts.popup_translate_label",
            "shortcuts.voice_input_label",
            "shortcuts.quick_chat_label",
        ] {
            assert!(spec(key).is_none(), "{key} 应已删除");
        }
    }
}

#[cfg(test)]
mod normalize_tests {
    use super::*;

    fn spec_of(key: &str) -> &'static SettingSpec {
        spec(key).unwrap_or_else(|| panic!("找不到设置：{key}"))
    }

    fn list(items: &[&str]) -> SettingValue {
        SettingValue::StringList(items.iter().map(|s| (*s).to_owned()).collect())
    }

    #[test]
    fn the_creator_board_always_keeps_at_least_one_column() {
        // 看板列（ADR-162 ⑨）：全部收起写进来，落盘的值仍留一列——列序最前的那一列。
        let spec = spec_of("creator.board_stages");
        let all_hidden: Vec<String> = crate::creator_board::CREATOR_STAGE_IDS
            .iter()
            .map(|id| format!("hidden:{id}"))
            .collect();
        let written = normalize(spec, SettingValue::StringList(all_hidden));
        let tokens = written.as_string_list().unwrap();
        assert_eq!(tokens.len(), crate::creator_board::CREATOR_STAGE_IDS.len());
        assert_eq!(tokens[0], "idea");
        assert!(tokens[1..].iter().all(|t| t.starts_with("hidden:")));
        // 默认：七列全显示。
        assert_eq!(
            spec.default.to_value(),
            SettingValue::StringList(
                crate::creator_board::CREATOR_BOARD_DEFAULT
                    .iter()
                    .map(|s| (*s).to_owned())
                    .collect()
            )
        );
    }

    #[test]
    fn the_rail_layout_normalizes_to_the_full_set_and_only_rejects_the_wrong_shape() {
        // 有序开关列表：形状不对才拒绝；内容偏差一律归一（ADR-087 ⑥）。
        let spec = spec_of("workspace.rail_layout");
        assert_eq!(
            validate(spec, &SettingValue::Str("search,notes".into()))
                .unwrap_err()
                .code(),
            "SETTING_TYPE"
        );
        // 隐藏了锚点、丢了几项、混进一个已退役 id、还重复了一次——写进来后是一份完整全集。
        let written = normalize(
            spec,
            list(&[
                "hidden:notes",
                "chat",
                "search",
                "hidden:recordings",
                "chat",
            ]),
        );
        assert!(validate(spec, &written).is_ok());
        assert_eq!(
            written.as_string_list().map(<[String]>::to_vec),
            Some(
                [
                    "notes",
                    "chat",
                    "creator",
                    "teleprompter",
                    "voice_clone",
                    "hidden:recordings",
                    "knowledge"
                ]
                .iter()
                .map(|s| (*s).to_owned())
                .collect::<Vec<_>>()
            ),
            "锚点强制显示、退役 id 丢弃、重复只留首次、缺项补在其默认前驱之后、按默认可见性补回"
        );
        // 已是完整全集的合法值原样保存（顺序即屏幕顺序，不得被"归一化"成默认顺序）。
        let kept = list(&[
            "chat",
            "hidden:recordings",
            "knowledge",
            "notes",
            "creator",
            "teleprompter",
            "voice_clone",
        ]);
        assert_eq!(normalize(spec, kept.clone()), kept);
    }

    #[test]
    fn a_paragraph_is_trimmed_keeps_its_line_breaks_and_has_a_length_cap() {
        let voice = spec_of("creator.channel_voice");
        let normalized = normalize(
            voice,
            SettingValue::Str("  面向程序员\r\n说话直接  \n".into()),
        );
        assert_eq!(normalized, SettingValue::Str("面向程序员\n说话直接".into()));
        assert!(validate(voice, &normalized).is_ok());
        let long = SettingValue::Str("字".repeat(1001));
        assert_eq!(
            validate(voice, &long).unwrap_err(),
            Rejection::TextTooLong { max: 1000 }
        );
    }

    #[test]
    fn the_theme_family_takes_any_well_formed_content_id() {
        // 主题 id 随导入而变（ADR-169 ④），故不是静态选项；写法不合规的才拒绝。
        let family = spec_of("appearance.theme_family");
        for ok in ["luna", "nebula", "com.example.bay"] {
            let value = normalize(family, SettingValue::Str(format!(" {ok} ")));
            assert!(validate(family, &value).is_ok(), "{ok}");
        }
        for bad in ["", "Luna", "a\"]{}", "../x"] {
            assert_eq!(
                validate(family, &SettingValue::Str(bad.into())).unwrap_err(),
                Rejection::NotAnOption,
                "{bad}"
            );
        }
    }
}
