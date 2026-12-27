//! 每个设置放在哪（ADR-130、PRD-09 §5）：设置中心的 7 页、它被用到的那个地方，或者界面上没有。
//!
//! 三张表覆盖注册表里的每一个键，且互不重叠（`every_setting_has_exactly_one_home`）：
//!
//! - [`LAYOUT`]：留在设置中心的。能留下的只有两种（[`Keep`]），总数与每页露出的行数都有上限；
//! - [`IN_PLACE`]：搬到用它的地方去改的。设置中心不给行，搜得到、指得到路；
//! - [`is_internal`]：应用自己记的状态，不是给人改的。
//!
//! 新增一个设置先问能不能自动决定，再问能不能放到现场，最后才进 [`LAYOUT`]。

/// 设置中心的页（一层平铺，没有第二级）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingPage {
    /// 语言、外观、启动、通知与更新。
    General,
    /// 登录、套餐、同步与登录的设备。
    Account,
    /// AI 在哪里运行、本机模型、记忆。
    Ai,
    /// 语言对、麦克风、语音输入的整理。
    Voice,
    /// 笔记库与自动整理。
    Notes,
    /// 快捷键。
    Shortcuts,
    /// 严格本地、现在会联网的、占用空间。
    Privacy,
}

/// 页的导航顺序，导出为前端只读清单。
pub const SETTINGS_PAGES: &[SettingPage] = &[
    SettingPage::General,
    SettingPage::Account,
    SettingPage::Ai,
    SettingPage::Voice,
    SettingPage::Notes,
    SettingPage::Shortcuts,
    SettingPage::Privacy,
];

impl SettingPage {
    /// 稳定名（路由 `settings://<页>` 与 i18n `group.<页>` 用它）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::General => "general",
            Self::Account => "account",
            Self::Ai => "ai",
            Self::Voice => "voice",
            Self::Notes => "notes",
            Self::Shortcuts => "shortcuts",
            Self::Privacy => "privacy",
        }
    }
}

/// 一个设置凭什么留在设置中心。只有这两种；说不出是哪一种的，就该自动决定或放到现场。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Keep {
    /// 只有用户自己知道答案（语言、位置、设备、按键），且不是在某个现场随手改的。
    Personal,
    /// 改了会让数据去别处、让应用替用户做事，或者关系到看不看得清。
    Consequence,
}

/// 设置页上的一节。
#[derive(Debug)]
pub struct Section {
    /// 所在页。
    pub page: SettingPage,
    /// 节 id（锚点 `settings-section-<id>`、标题 `section.<页>.<id>`）。
    pub id: &'static str,
    /// 折在页底、点开才看。
    pub folded: bool,
    /// 键与留下的理由，顺序即屏幕顺序。
    pub items: &'static [(&'static str, Keep)],
}

/// 设置中心的全部内容，顺序即屏幕顺序。
pub const LAYOUT: &[Section] = &[
    Section {
        page: SettingPage::General,
        id: "interface",
        folded: false,
        items: &[
            ("appearance.language", Keep::Personal),
            ("appearance.theme", Keep::Personal),
            ("appearance.theme_family", Keep::Personal),
            ("appearance.ui_size", Keep::Consequence),
        ],
    },
    Section {
        page: SettingPage::General,
        id: "startup",
        folded: false,
        items: &[
            ("startup.launch_at_login", Keep::Consequence),
            ("notifications.system_enabled", Keep::Personal),
            ("update.check_on_launch", Keep::Consequence),
        ],
    },
    Section {
        page: SettingPage::General,
        id: "advanced",
        folded: true,
        items: &[
            ("appearance.reduce_motion", Keep::Consequence),
            ("appearance.high_contrast", Keep::Consequence),
        ],
    },
    Section {
        page: SettingPage::Account,
        id: "sync",
        folded: false,
        items: &[("sync.recordings_mode", Keep::Consequence)],
    },
    Section {
        page: SettingPage::Ai,
        id: "compute",
        folded: false,
        items: &[
            ("ai.compute_mode", Keep::Consequence),
            ("ai.compute_custom_quick", Keep::Consequence),
            ("ai.compute_custom_organize", Keep::Consequence),
            ("ai.compute_custom_interactive", Keep::Consequence),
            ("provider.remote_asr_enabled", Keep::Consequence),
        ],
    },
    Section {
        page: SettingPage::Ai,
        id: "models",
        folded: false,
        items: &[
            ("ai.local_model.chat", Keep::Personal),
            ("ai.local_model.transcription", Keep::Personal),
        ],
    },
    Section {
        page: SettingPage::Ai,
        id: "memory",
        folded: false,
        items: &[("memory.enabled", Keep::Consequence)],
    },
    Section {
        page: SettingPage::Ai,
        id: "advanced",
        folded: true,
        items: &[("storage.models_root", Keep::Personal)],
    },
    Section {
        page: SettingPage::Voice,
        id: "languages",
        folded: false,
        items: &[
            ("popup_translate.native_lang", Keep::Personal),
            ("popup_translate.default_foreign", Keep::Personal),
        ],
    },
    Section {
        page: SettingPage::Voice,
        id: "speech",
        folded: false,
        items: &[
            ("recording.input_device", Keep::Personal),
            ("voice_input.auto_refine", Keep::Consequence),
            ("voice_input.keep_audio", Keep::Consequence),
        ],
    },
    Section {
        page: SettingPage::Notes,
        id: "vault",
        folded: false,
        items: &[
            ("storage.vault_root", Keep::Personal),
            ("knowledge.auto_organize", Keep::Consequence),
        ],
    },
    Section {
        page: SettingPage::Notes,
        id: "advanced",
        folded: true,
        items: &[
            ("vault.notes_dir", Keep::Personal),
            ("vault.attachment_location", Keep::Personal),
            ("vault.attachment_folder", Keep::Personal),
        ],
    },
    Section {
        page: SettingPage::Shortcuts,
        id: "global",
        folded: false,
        items: &[
            ("shortcuts.popup_translate", Keep::Personal),
            ("shortcuts.screenshot_translate", Keep::Personal),
            ("shortcuts.voice_input", Keep::Personal),
            ("shortcuts.text_quick_note", Keep::Personal),
            ("shortcuts.quick_chat", Keep::Personal),
            ("shortcuts.recording_toggle", Keep::Personal),
            ("shortcuts.live_caption", Keep::Personal),
        ],
    },
    Section {
        page: SettingPage::Shortcuts,
        id: "in_app",
        folded: true,
        items: &[
            ("shortcuts.quick_switcher", Keep::Personal),
            ("shortcuts.command_palette", Keep::Personal),
            ("shortcuts.vault_search", Keep::Personal),
            ("shortcuts.toggle_sidebar", Keep::Personal),
            ("shortcuts.open_settings", Keep::Personal),
            ("shortcuts.reopen_closed_tab", Keep::Personal),
            ("shortcuts.toggle_reading_view", Keep::Personal),
            ("shortcuts.ai_composer", Keep::Personal),
            ("shortcuts.recording_bookmark", Keep::Personal),
        ],
    },
    Section {
        page: SettingPage::Privacy,
        id: "network",
        folded: false,
        items: &[
            ("privacy.strict_local", Keep::Consequence),
            ("privacy.web_clip", Keep::Consequence),
        ],
    },
];

/// 一个设置在哪个现场改。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingPlace {
    /// 笔记编辑器的「更多」菜单与选区菜单。
    Editor,
    /// 对话页的输入框与标题栏。
    Chat,
    /// 「人名与术语」。
    Glossary,
    /// 回收站页。
    Trash,
    /// 文件树的「更多」菜单。
    FileTree,
    /// 语音输入浮窗。
    VoiceInput,
    /// 朗读控制条。
    ReadAloud,
    /// 翻译窗的「更多」菜单。
    TranslatePopup,
    /// 字幕窗。
    Captions,
    /// 开始录音面板。
    Recording,
    /// 录音 / 视频回放画面。
    Playback,
    /// 导入音视频对话框。
    Import,
    /// 文稿的说话人菜单。
    Speakers,
    /// 导出对话框。
    Export,
    /// 「创作」的看板。
    CreatorBoard,
    // 以下四个是应用自己的设置，在「应用」里那个应用的详情页；名字就是应用 id。
    /// 创作。
    Creator,
    /// 屏幕翻译。
    ScreenTranslate,
    /// 提词器。
    Teleprompter,
    /// 语音克隆。
    VoiceClone,
    /// 活动栏。
    ActivityBar,
}

impl SettingPlace {
    /// 稳定名（i18n `place.<名>`）。
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Editor => "editor",
            Self::Chat => "chat",
            Self::Glossary => "glossary",
            Self::Trash => "trash",
            Self::FileTree => "file_tree",
            Self::VoiceInput => "voice_input",
            Self::ReadAloud => "read_aloud",
            Self::TranslatePopup => "translate_popup",
            Self::Captions => "captions",
            Self::Recording => "recording",
            Self::Playback => "playback",
            Self::Import => "import",
            Self::Speakers => "speakers",
            Self::Export => "export",
            Self::CreatorBoard => "creator_board",
            Self::Creator => "creator",
            Self::ScreenTranslate => "screen_translate",
            Self::Teleprompter => "teleprompter",
            Self::VoiceClone => "voice_clone",
            Self::ActivityBar => "activity_bar",
        }
    }

    /// 点「去那里」打开哪儿；`None` = 那是一个要用时才出现的窗口，只说在哪、不替用户打开。
    #[must_use]
    pub const fn route(self) -> Option<&'static str> {
        match self {
            Self::Editor | Self::FileTree => Some("notes://"),
            Self::Chat => Some("chats://"),
            Self::Glossary => Some("settings://voice/glossary"),
            Self::Trash => Some("trash://"),
            Self::Recording | Self::Playback => Some("recording://"),
            Self::Import | Self::Speakers => Some("transcribe://"),
            Self::CreatorBoard => Some("creator://"),
            Self::Creator => Some("apps://creator"),
            Self::ScreenTranslate => Some("apps://screen_translate"),
            Self::Teleprompter => Some("apps://teleprompter"),
            Self::VoiceClone => Some("apps://voice_clone"),
            Self::VoiceInput
            | Self::ReadAloud
            | Self::TranslatePopup
            | Self::Captions
            | Self::Export
            | Self::ActivityBar => None,
        }
    }
}

/// 在现场改的设置。值就是「上次选的」，设置中心里没有它的行。
pub const IN_PLACE: &[(SettingPlace, &[&str])] = &[
    (
        SettingPlace::Editor,
        &[
            "editor.typewriter_mode",
            "editor.focus_mode",
            "editor.show_format_toolbar",
            "editor.spellcheck",
            "editor.body_width",
            "editor.floating_summary_style",
            "editor.floating_context",
        ],
    ),
    (SettingPlace::Chat, &["chat.save_history", "chat.grounding"]),
    (SettingPlace::Glossary, &["memory.word_list"]),
    (SettingPlace::Trash, &["vault.trash_retention_days"]),
    (
        SettingPlace::FileTree,
        &["vault.show_hidden_files", "vault.dropped_documents"],
    ),
    (
        SettingPlace::VoiceInput,
        &[
            "voice_input.translate_enabled",
            "voice_input.translate_target_lang",
            "voice_input.landing_mode",
            "voice_input.lang_hint",
        ],
    ),
    (
        SettingPlace::ReadAloud,
        &["speech.rate", "speech.highlight"],
    ),
    (SettingPlace::TranslatePopup, &["popup_translate.auto_copy"]),
    (
        SettingPlace::Captions,
        &[
            "caption.capture_source",
            "caption.translation_enabled",
            "caption.separate_translation",
            "caption.font_size",
            "caption.text_color",
            "caption.show_source",
            "caption.translation_first",
            "caption.text_opacity",
            "caption.frame_opacity",
        ],
    ),
    (
        SettingPlace::Recording,
        &[
            "recording.capture_source",
            "realtime.transcribe_enabled",
            "realtime.translate_enabled",
            "realtime.transcribe_lang",
            "realtime.translate_target_lang",
            "recording.separate_translation",
        ],
    ),
    (
        SettingPlace::Playback,
        &[
            "playback.video_layout",
            "playback.video_subtitles",
            "playback.background_video",
            "playback.subtitle_size",
        ],
    ),
    (
        SettingPlace::Import,
        &["transcribe.lang", "transcribe.fetch_media"],
    ),
    (SettingPlace::Speakers, &["diarize.cluster_threshold"]),
    (
        SettingPlace::Export,
        &["export.utf8_bom", "export.filename_template"],
    ),
    (
        SettingPlace::CreatorBoard,
        &["creator.board_stages", "creator.board_view"],
    ),
    (SettingPlace::Creator, &["creator.channel_voice"]),
    (
        SettingPlace::ScreenTranslate,
        &["shortcuts.desktop_lens", "shortcuts.desktop_lens_capture"],
    ),
    (
        SettingPlace::Teleprompter,
        &[
            "shortcuts.teleprompter_toggle",
            "shortcuts.teleprompter_send",
            "shortcuts.teleprompter_play",
            "shortcuts.teleprompter_line_up",
            "shortcuts.teleprompter_line_down",
            "shortcuts.teleprompter_block_prev",
            "shortcuts.teleprompter_block_next",
            "shortcuts.teleprompter_faster",
            "shortcuts.teleprompter_slower",
            "shortcuts.teleprompter_current",
            "shortcuts.teleprompter_top",
            "shortcuts.teleprompter_close",
        ],
    ),
    (
        SettingPlace::VoiceClone,
        &["shortcuts.voice_clone_stop", "shortcuts.voice_clone_speak"],
    ),
    (SettingPlace::ActivityBar, &["workspace.rail_layout"]),
];

/// 应用自己写的进度、标记与窗口位置：不给人改，也不随设置导出。
#[must_use]
pub fn is_app_state(key: &str) -> bool {
    key == "onboarding.completed"
        || key.starts_with("voice_input.hud_")
        || key.starts_with("desktop_lens.")
        // 「这台服务端的算力交接提示已经问过了」（ADR-059 ④）。
        || key.starts_with("compute.handover_")
        // 字幕窗与提词器记下的位置、尺寸和显示偏好（PRD-04-040、ADR-162 ⑤）。
        || key.starts_with("caption.window_")
        || key.starts_with("teleprompter.")
        // 一方应用的启用状态：由「应用」页管理（ADR-165 ③）。
        || key.starts_with("apps.")
        || key.starts_with("voice_clone.")
        || matches!(
            key,
            // yt-dlp 的路径覆盖：「从链接导入」的组件面板承载（ADR-167 ⑤）。
            "transcribe.fetch_tool_path"
                // 「启动时检查更新」问过没有（PRD-09-051）。
                | "update.startup_check_prompt"
                // 嵌入在服务端跑时向量补建问过哪个空间。
                | "knowledge.semantic_server_asked_for"
                // 向量只在本机算（升级时替老用户保住的限定）。
                | "knowledge.semantic_local_only"
                // 完整日历的日 / 周 / 月视图（PRD-24-018）。
                | "calendar.view"
        )
}

/// 由应用自动决定、只为老用户保留原值的键：没有界面入口，但仍是用户的数据（照常导出）。
fn is_kept_value(key: &str) -> bool {
    // 各类笔记的归档文件夹：用户在文件树里改名或移动，设置自动跟上（只有新笔记的位置能直接选）。
    (key.starts_with("vault.") && key.ends_with("_dir") && key != "vault.notes_dir")
        || matches!(
            key,
            // 旧版本保留份数：固定 20；调大过的保留原值，不清理旧版本。
            "vault.snapshot_max_versions"
                // 「从链接导入」的代理：跟随系统；填过的继续生效。
                | "transcribe.fetch_proxy"
        )
}

/// 界面上没有它的位置（[`is_app_state`] 与只保留原值的键）。
#[must_use]
pub fn is_internal(key: &str) -> bool {
    is_app_state(key) || is_kept_value(key)
}

/// 留在设置中心、但由页上的专属面板画出来的键（仍可搜到，命中后跳到那一处）。
fn is_panel_owned(key: &str) -> bool {
    key.starts_with("sync.")
        || key.starts_with("ai.")
        || matches!(
            key,
            "provider.remote_asr_enabled" | "storage.models_root" | "appearance.theme_family"
        )
}

/// 一个设置键在界面上**呈现在哪**。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingSurface {
    /// 设置页上的一行。
    Row,
    /// 设置页上由专属面板画出来：不渲染成行，搜索照常命中。
    Panel,
    /// 在用它的地方改：设置中心没有它的行，搜索命中后指路。
    InPlace(SettingPlace),
    /// 界面上没有它。
    Internal,
}

/// 一个留在设置中心的键在哪一页哪一节。
#[must_use]
pub fn setting_section(key: &str) -> Option<&'static Section> {
    LAYOUT
        .iter()
        .find(|section| section.items.iter().any(|(item, _)| *item == key))
}

/// 该键呈现在哪（唯一判据）。没有登记去处的键按内部状态处理——`every_setting_has_exactly_one_home`
/// 会让它在测试里红掉。
#[must_use]
pub fn setting_surface(key: &str) -> SettingSurface {
    if setting_section(key).is_some() {
        return if is_panel_owned(key) {
            SettingSurface::Panel
        } else {
            SettingSurface::Row
        };
    }
    IN_PLACE
        .iter()
        .find(|(_, keys)| keys.contains(&key))
        .map_or(SettingSurface::Internal, |(place, _)| {
            SettingSurface::InPlace(*place)
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SETTINGS;

    #[test]
    fn every_setting_has_exactly_one_home() {
        for spec in SETTINGS {
            let on_page = LAYOUT
                .iter()
                .flat_map(|section| section.items)
                .filter(|(key, _)| *key == spec.key)
                .count();
            let in_place = IN_PLACE
                .iter()
                .flat_map(|(_, keys)| *keys)
                .filter(|key| **key == spec.key)
                .count();
            let homes = on_page + in_place + usize::from(is_internal(spec.key));
            assert_eq!(
                homes, 1,
                "{} 得在版面表、现场或内部状态里登记且只登记一次",
                spec.key
            );
        }
        let listed = LAYOUT
            .iter()
            .flat_map(|section| section.items.iter().map(|(key, _)| *key))
            .chain(IN_PLACE.iter().flat_map(|(_, keys)| keys.iter().copied()));
        for key in listed {
            assert!(crate::spec(key).is_some(), "{key} 不在注册表里");
        }
    }

    /// 设置中心的预算（ADR-130）：加一项就得先拿掉一项，或者证明它不能自动、也不能放到现场。
    #[test]
    fn the_settings_center_stays_small() {
        let total: usize = LAYOUT.iter().map(|section| section.items.len()).sum();
        assert!(total <= 47, "设置中心共 {total} 项，上限 47");
        for page in SETTINGS_PAGES {
            let shown: usize = LAYOUT
                .iter()
                .filter(|section| section.page == *page && !section.folded)
                .map(|section| section.items.len())
                .sum();
            assert!(
                shown <= 8,
                "{} 页默认露出 {shown} 行，上限 8",
                page.as_str()
            );
        }
    }

    /// 决定数据去向、替用户动手、关系到看不看得清的设置不能悄悄离开设置中心。
    #[test]
    fn settings_with_consequences_are_always_reachable() {
        for key in [
            "privacy.strict_local",
            "privacy.web_clip",
            "ai.compute_mode",
            "provider.remote_asr_enabled",
            "memory.enabled",
            "knowledge.auto_organize",
            "appearance.ui_size",
            "appearance.reduce_motion",
            "appearance.high_contrast",
            "storage.vault_root",
        ] {
            assert!(setting_section(key).is_some(), "{key} 必须在设置中心");
        }
        assert_eq!(
            setting_surface("vault.trash_retention_days"),
            SettingSurface::InPlace(SettingPlace::Trash)
        );
    }

    #[test]
    fn the_same_section_is_declared_once_and_folded_ones_come_last() {
        for (index, section) in LAYOUT.iter().enumerate() {
            assert!(
                !LAYOUT[..index]
                    .iter()
                    .any(|other| other.page == section.page && other.id == section.id),
                "{}.{} 登记了两次",
                section.page.as_str(),
                section.id
            );
            assert!(
                !LAYOUT[..index]
                    .iter()
                    .any(|other| other.page == section.page && other.folded && !section.folded),
                "{} 页：折起来的一节要排在最后",
                section.page.as_str()
            );
        }
    }
}
