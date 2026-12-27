//! 退役设置键与它们的旧值怎么换算（ADR-046：换算只做这一次，回写后旧键就没有了）。
//!
//! 两处用它：加载配置文件（[`crate::Settings::load_path`]）与导入旧版导出的设置
//! （[`crate::parse_export_toml`]）。名单里的键不再是「不认识的键」：没有新去处的直接丢掉，有的
//! 换成新键的值。旧键在文件里只会出现这一次，所以换算值盖过文件里同时存在的新键。

use std::collections::BTreeMap;

use crate::{SettingValue, Settings};

/// 退役了的键。加载时一并从设备配置文件里清掉；导入旧导出时跳过而不是拒绝整份。
pub const RETIRED_KEYS: &[&str] = &[
    "ai.assignment.batch_asr",
    "ai.assignment.default_embedding",
    "ai.assignment.default_llm",
    "ai.assignment.realtime_asr",
    "ai.assignment.realtime_llm",
    "ai.route_strategy",
    "appearance.density",
    "appearance.font_scale",
    "appearance.launch_overview",
    "caption.max_lines",
    "chat.capture_selection",
    "chat.distill_mode",
    "compute.handover_prompted_for",
    "degradation.green_max_rtf",
    "degradation.orange_max_rtf",
    "degradation.yellow_max_rtf",
    "editor.autosave_debounce_ms",
    "editor.autosave_enabled",
    "editor.floating_summary_lang",
    "editor.localize_remote_images",
    "editor.preview_tabs",
    "knowledge.checkup_reminder",
    "knowledge.ingest_mode",
    "knowledge.semantic",
    "labs.translate_space_enabled",
    "link_import.rights_confirmed",
    "memory.translate",
    "memory.voice_input",
    "models.download_source",
    "notifications.completed_enabled",
    "notifications.suppress_while_recording",
    "onboarding.completed_steps",
    "onboarding.first_task_done",
    "onboarding.setup_reminder_dismissed",
    "popup_translate.default_preset",
    "privacy.local_knowledge_metrics",
    "privacy.local_workspace_metrics",
    "provider.asr_cost_per_min",
    "provider.llm_cost_per_million_tokens",
    "recording.disk_warn_gib",
    "recording.distill_mode",
    "recording.rolling_split_gib",
    "recording.vad_engine",
    "recording.vad_sensitivity",
    "recording.waveform_fps",
    "settings.advanced_mode",
    "shortcuts.double_tap_window_ms",
    "sync.pause_large_on_battery",
    "sync.pause_large_on_metered",
    "transcribe.diarize_auto",
    "transcribe.distill_mode",
    "update.policy",
    "vault.delete_mode",
    "vault.graph_ai_tags",
    "voice_input.input_mode",
    "voice_input.quick_note_refine",
    "workspace.quick_start_actions",
];

/// 把文件里的旧值换算成现行键的值。`old` 是整份文件的键值（只读其中的退役键）。
#[must_use]
pub(crate) fn carry_over(old: &BTreeMap<String, toml::Value>) -> Vec<(&'static str, SettingValue)> {
    let text = |key: &str| old.get(key).and_then(toml::Value::as_str);
    let flag = |key: &str| old.get(key).and_then(toml::Value::as_bool);
    let mut out: Vec<(&'static str, SettingValue)> = Vec::new();

    // 运行方式从五档收成四档（ADR-193 ①）：只有明确表示「放得出去」的旧档落到「自动」，其余
    // （含认不出的）落到「本机」。
    if old.contains_key("ai.route_strategy") && !old.contains_key("ai.compute_mode") {
        let sends = matches!(
            text("ai.route_strategy"),
            Some("by_task" | "cloud_first" | "local_first_fallback")
        );
        out.push((
            "ai.compute_mode",
            if sends { "auto" } else { "local" }.into(),
        ));
    }

    // 模型选择以前还兼管「在哪跑」：选了本机模型就固定在本机，连着服务端也不外发。现在它只选模型，
    // 所以固定过的人要换算成等价的运行方式，否则升级后内容会改去云端。
    let local_model = |key: &str| {
        text(key)
            .map(str::trim)
            .filter(|id| !id.is_empty() && !id.starts_with("service:"))
    };
    let mode = match out.first() {
        Some((_, converted)) => converted.as_str().unwrap_or("auto").to_owned(),
        None => text("ai.compute_mode").unwrap_or("auto").to_owned(),
    };
    let chat = local_model("ai.assignment.default_llm");
    if let Some(model) = chat {
        out.push(("ai.local_model.chat", model.into()));
    }
    // 只固定过翻译模型的也三格全留本机：短句翻译、录音二次翻译、实时与长文翻译分在三格里，漏一格
    // 就有一种翻译开始外发。
    if mode != "local" && (chat.is_some() || local_model("ai.assignment.realtime_llm").is_some()) {
        out.retain(|(key, _)| *key != "ai.compute_mode");
        out.push(("ai.compute_mode", "custom".into()));
        for key in [
            "ai.compute_custom_quick",
            "ai.compute_custom_organize",
            "ai.compute_custom_interactive",
        ] {
            out.push((key, "local".into()));
        }
    }
    // 语义检索关着的、或把向量固定在本机的：升级后可以在本机算，但不能开始把正文发到服务端。
    if flag("knowledge.semantic") == Some(false)
        || local_model("ai.assignment.default_embedding").is_some()
    {
        out.push((Settings::SEMANTIC_LOCAL_ONLY_KEY, true.into()));
    }
    // 实时与离线转写并成一个模型：两个都指定过时以离线的为准（它是最终文稿用的那个）。
    if let Some(model) =
        local_model("ai.assignment.batch_asr").or_else(|| local_model("ai.assignment.realtime_asr"))
    {
        out.push(("ai.local_model.transcription", model.into()));
        out.push(("provider.remote_asr_enabled", false.into()));
    }

    // 自动整理：五处各自的档位合成一个。任何一处明确关掉过就是「关」；全部调成自动的才是「自动」；
    // 其余是「先问我」（那就是合并前的出厂状态）。速记提炼本来就默认关，它的关不算「明确关掉」，但
    // 「自动」会顺带改写速记，所以要它也开着才算全部自动。
    let modes = [
        "knowledge.ingest_mode",
        "recording.distill_mode",
        "transcribe.distill_mode",
        "chat.distill_mode",
    ];
    if modes.iter().any(|key| old.contains_key(*key)) || old.contains_key("vault.graph_ai_tags") {
        let turned_off = modes.iter().any(|key| text(key) == Some("off"))
            || flag("vault.graph_ai_tags") == Some(false);
        let value = if turned_off {
            "off"
        } else if modes.iter().all(|key| text(key) == Some("auto"))
            && flag("voice_input.quick_note_refine") == Some(true)
        {
            "auto"
        } else {
            "ask"
        };
        out.push((Settings::AUTO_ORGANIZE_KEY, value.into()));
    }

    // 界面大小：字号与疏密合成四档，取最近的一档，且不把放大过的改小。
    if old.contains_key("appearance.font_scale") || old.contains_key("appearance.density") {
        let scale = old
            .get("appearance.font_scale")
            .and_then(toml::Value::as_integer)
            .unwrap_or(100);
        let roomy = text("appearance.density") == Some("comfortable");
        let size = match scale {
            121.. => "xlarge",
            101..=120 => "large",
            _ if roomy => "large",
            95..=100 => "standard",
            _ => "small",
        };
        out.push(("appearance.ui_size", size.into()));
    }

    // 更新：「仅手动」= 不自动检查；另外两档都是启动时检查。
    if let Some(policy) = text("update.policy") {
        out.push(("update.check_on_launch", (policy != "manual").into()));
    }

    // 记忆词表：翻译与语音输入两个开关合成一个，两处都开着才算开——只开一处的人没答应过另一处。
    if old.contains_key("memory.translate") || old.contains_key("memory.voice_input") {
        let on = flag("memory.translate") == Some(true) && flag("memory.voice_input") == Some(true);
        out.push(("memory.word_list", on.into()));
    }

    // 「转写」并进了「录音」：以前收起录音、留着转写的人，升级后仍要看得到那些文稿。
    if let Some(tokens) = old
        .get("workspace.rail_layout")
        .and_then(toml::Value::as_array)
    {
        let tokens: Vec<&str> = tokens.iter().filter_map(toml::Value::as_str).collect();
        if tokens.contains(&"transcripts") && tokens.contains(&"hidden:recordings") {
            let shown = tokens
                .iter()
                .map(|token| token.replace("hidden:recordings", "recordings"))
                .collect();
            out.push(("workspace.rail_layout", SettingValue::StringList(shown)));
        }
    }

    // 实验室里的译境成了「应用」里的一件：开着的人升级后就是已安装、已启用。
    if flag("labs.translate_space_enabled") == Some(true) {
        for key in [
            crate::apps::APPS_INSTALLED_KEY,
            crate::apps::APPS_ENABLED_KEY,
        ] {
            let tokens: Vec<String> = old
                .get(key)
                .and_then(toml::Value::as_array)
                .map(|list| {
                    list.iter()
                        .filter_map(|token| token.as_str().map(str::to_owned))
                        .collect()
                })
                .unwrap_or_default();
            let on = crate::apps::turned_on(&tokens, crate::apps::SCREEN_TRANSLATE_APP.id);
            out.push((key, SettingValue::StringList(on)));
        }
    }
    out
}

/// 这个库的旧配置里有没有把 AI 标签关掉（`vault.graph_ai_tags = false`）。
///
/// 标签开关是六合一里唯一一个跟着库走的键，而新键在设备上：设备配置换算的那一次启动，还要看一眼
/// 登记过的每个库——在哪个库里关过，升级后都不该重新被写标签。
#[must_use]
pub fn vault_tags_turned_off(vault_settings: &std::path::Path) -> bool {
    vault_switched_off(vault_settings, "vault.graph_ai_tags")
}

/// 语义检索以前的开关（`knowledge.semantic`）也跟着库走，新键在设备上：在这个库里关过的，向量留在
/// 本机算。返回有没有补记，补记了就要落盘——库的配置一改写，旧开关就没有了。
///
/// 每次开库都看，不只看升级后的第一次启动：那时库可能在没插上的外接盘里。设备上已经写着这一项的
/// 不动：那是换算过了，或用户后来自己重选了运行方式。
#[must_use]
pub fn keep_semantic_local(settings: &mut Settings, vault_settings: &std::path::Path) -> bool {
    let carried = !settings.is_set(Settings::SEMANTIC_LOCAL_ONLY_KEY)
        && vault_switched_off(vault_settings, "knowledge.semantic");
    if carried {
        settings.set(Settings::SEMANTIC_LOCAL_ONLY_KEY, true);
    }
    carried
}

fn vault_switched_off(vault_settings: &std::path::Path, key: &str) -> bool {
    std::fs::read_to_string(vault_settings)
        .ok()
        .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
        .and_then(|file| file.get("values")?.get(key)?.as_bool())
        == Some(false)
}

/// 这个库以前是不是「删除即永久删除」。是就把这一行从库的配置里去掉——现在删除一律先进回收站，
/// 这件事要对选过它的人说一次，也只说一次。
#[must_use]
pub fn take_permanent_delete(vault_settings: &std::path::Path) -> bool {
    const KEY: &str = "vault.delete_mode";
    let Some(mut file) = std::fs::read_to_string(vault_settings)
        .ok()
        .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
    else {
        return false;
    };
    let Some(values) = file.get_mut("values").and_then(toml::Value::as_table_mut) else {
        return false;
    };
    if values.get(KEY).and_then(toml::Value::as_str) != Some("permanent") {
        return false;
    }
    values.remove(KEY);
    // 写不回去就当没看见：说了却没记下，会每次打开库都再说一遍。
    toml::to_string_pretty(&file)
        .is_ok_and(|text| crate::settings::write_atomic(vault_settings, &text).is_ok())
}

/// 这份设备配置还带着退役键吗，即这是不是升级后的第一次启动（回写之后旧键就没有了）。
#[must_use]
pub fn has_retired_keys(device_settings: &std::path::Path) -> bool {
    std::fs::read_to_string(device_settings)
        .ok()
        .and_then(|text| toml::from_str::<toml::Table>(&text).ok())
        .and_then(|file| {
            let values = file.get("values")?.as_table()?;
            Some(RETIRED_KEYS.iter().any(|key| values.contains_key(*key)))
        })
        .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn carried(lines: &str) -> BTreeMap<&'static str, SettingValue> {
        let old: BTreeMap<String, toml::Value> = toml::from_str(lines).unwrap();
        carry_over(&old).into_iter().collect()
    }

    #[test]
    fn a_retired_key_never_comes_back_to_the_registry() {
        for key in RETIRED_KEYS {
            assert!(crate::spec(key).is_none(), "{key} 已退役，不应重新登记");
        }
        assert!(
            RETIRED_KEYS.windows(2).all(|pair| pair[0] < pair[1]),
            "按字母序、不重复"
        );
    }

    #[test]
    fn permanent_delete_is_reported_once_and_other_values_stay() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.toml");
        let write = |mode: &str| {
            std::fs::write(
                &path,
                format!("schema_version = 1\n[values]\n\"vault.delete_mode\" = \"{mode}\"\n\"vault.notes_dir\" = \"笔记\"\n"),
            )
            .unwrap();
        };
        write("permanent");
        assert!(take_permanent_delete(&path));
        assert!(!take_permanent_delete(&path), "只说一次");
        let left = std::fs::read_to_string(&path).unwrap();
        assert!(left.contains("\"笔记\"") && !left.contains("delete_mode"));
        write("vault_trash");
        assert!(!take_permanent_delete(&path));
        assert!(!take_permanent_delete(&dir.path().join("没有.toml")));
    }

    /// 换算出来的每个值都必须能通过新键自己的控件契约，否则老用户一升级就丢值。
    #[test]
    fn every_carried_value_is_legal_for_its_new_key() {
        for file in [
            "\"ai.route_strategy\" = \"cloud_first\"\n\"update.policy\" = \"automatic\"\n\"memory.translate\" = true",
            "\"chat.distill_mode\" = \"off\"\n\"appearance.font_scale\" = 80",
            "\"vault.graph_ai_tags\" = true\n\"appearance.density\" = \"comfortable\"",
            "\"appearance.font_scale\" = 150",
        ] {
            let values = carried(file);
            assert!(!values.is_empty());
            for (key, value) in values {
                let spec = crate::spec(key).unwrap_or_else(|| panic!("{key} 不在注册表里"));
                crate::validate(spec, &value).unwrap_or_else(|_| panic!("{key} = {value:?}"));
            }
        }
    }

    #[test]
    fn auto_organize_takes_the_most_careful_old_answer() {
        let organize = |lines: &str| {
            carried(lines)
                .get(Settings::AUTO_ORGANIZE_KEY)
                .and_then(|v| v.as_str().map(str::to_owned))
        };
        let modes = |mode: &str| {
            [
                "knowledge.ingest_mode",
                "recording.distill_mode",
                "transcribe.distill_mode",
                "chat.distill_mode",
            ]
            .map(|key| format!("\"{key}\" = \"{mode}\"\n"))
            .concat()
        };
        // 出厂默认 → 先问我；全部自动 → 自动；一处关 → 关。
        assert_eq!(
            organize("\"knowledge.ingest_mode\" = \"suggest\"\n\"chat.distill_mode\" = \"prompt\"")
                .as_deref(),
            Some("ask")
        );
        // 速记提炼没开过的，不能因为合并就开始改写速记。
        assert_eq!(organize(&modes("auto")).as_deref(), Some("ask"));
        let refine = "\"voice_input.quick_note_refine\" = true";
        assert_eq!(
            organize(&format!("{}{refine}", modes("auto"))).as_deref(),
            Some("auto")
        );
        assert_eq!(
            organize("\"recording.distill_mode\" = \"off\"").as_deref(),
            Some("off")
        );
        assert_eq!(
            organize(&format!("{}\"vault.graph_ai_tags\" = false", modes("auto"))).as_deref(),
            Some("off")
        );
        // 速记提炼默认就是关：它的关不能把整套都关掉。
        assert_eq!(
            organize(&format!(
                "{}\"voice_input.quick_note_refine\" = false",
                modes("prompt")
            ))
            .as_deref(),
            Some("ask")
        );
        assert_eq!(organize("\"appearance.density\" = \"compact\""), None);
    }

    #[test]
    fn the_transcription_model_follows_the_one_used_for_final_transcripts() {
        let asr = |lines: &str| {
            carried(lines)
                .get("ai.local_model.transcription")
                .and_then(|v| v.as_str().map(str::to_owned))
        };
        assert_eq!(
            asr(
                "\"ai.assignment.batch_asr\" = \"big\"\n\"ai.assignment.realtime_asr\" = \"small\""
            )
            .as_deref(),
            Some("big")
        );
        assert_eq!(
            asr("\"ai.assignment.batch_asr\" = \"\"\n\"ai.assignment.realtime_asr\" = \"small\"")
                .as_deref(),
            Some("small")
        );
        assert_eq!(
            asr("\"ai.assignment.realtime_asr\" = \"service:asr\""),
            None
        );
    }

    /// 以前选了本机模型 = 固定在本机，连着服务端也不外发。换算后必须仍然不外发。
    #[test]
    fn a_model_pinned_to_this_computer_stays_on_this_computer() {
        let get = |lines: &str, key: &str| carried(lines).get(key).cloned();
        let pinned = "\"ai.assignment.default_llm\" = \"qwen\"";
        let tasks = [
            "ai.compute_custom_quick",
            "ai.compute_custom_organize",
            "ai.compute_custom_interactive",
        ];
        for mode in [
            "",
            "\n\"ai.compute_mode\" = \"cloud\"",
            "\n\"ai.route_strategy\" = \"by_task\"",
        ] {
            let file = format!("{pinned}{mode}");
            assert_eq!(get(&file, "ai.local_model.chat"), Some("qwen".into()));
            assert_eq!(
                get(&file, "ai.compute_mode"),
                Some("custom".into()),
                "{mode}"
            );
            for key in tasks {
                assert_eq!(get(&file, key), Some("local".into()), "{mode}");
            }
        }
        // 本来就是「本机」：不动运行方式。
        for mode in [
            "\n\"ai.compute_mode\" = \"local\"",
            "\n\"ai.route_strategy\" = \"local_only\"",
        ] {
            let mode_after = get(&format!("{pinned}{mode}"), "ai.compute_mode");
            assert!(
                mode_after.is_none() || mode_after == Some("local".into()),
                "{mode}"
            );
        }
        // 只固定过翻译模型：翻译分在三格里，所以三格都留在本机。
        for mode in ["auto", "cloud", "custom"] {
            let file = format!(
                "\"ai.assignment.realtime_llm\" = \"mt\"\n\"ai.compute_mode\" = \"{mode}\""
            );
            assert_eq!(
                get(&file, "ai.compute_mode"),
                Some("custom".into()),
                "{mode}"
            );
            for key in tasks {
                assert_eq!(get(&file, key), Some("local".into()), "{mode}");
            }
        }
        // 没选过、或选的是服务端：都不算固定在本机。
        for file in [
            "\"ai.assignment.default_llm\" = \"\"",
            "\"ai.assignment.default_llm\" = \"service:x\"",
        ] {
            assert!(carried(file).is_empty(), "{file}");
        }
        // 转写同理：选了本机转写模型的人，录音不能因为升级开始上传。
        let asr =
            "\"ai.assignment.realtime_asr\" = \"small\"\n\"provider.remote_asr_enabled\" = true";
        assert_eq!(get(asr, "provider.remote_asr_enabled"), Some(false.into()));
        let server = "\"ai.assignment.realtime_asr\" = \"service:asr\"\n\"provider.remote_asr_enabled\" = true";
        assert_eq!(get(server, "provider.remote_asr_enabled"), None);
    }

    /// 关过语义检索、或把向量固定在本机的人，升级后正文不能开始发到服务端。
    #[test]
    fn turning_semantic_search_off_never_becomes_uploading() {
        let local_only = |lines: &str| {
            carried(lines)
                .get(Settings::SEMANTIC_LOCAL_ONLY_KEY)
                .cloned()
        };
        for file in [
            "\"knowledge.semantic\" = false",
            "\"ai.assignment.default_embedding\" = \"bge-m3-q8_0-gguf\"",
        ] {
            assert_eq!(local_only(file), Some(true.into()), "{file}");
        }
        for file in [
            "\"knowledge.semantic\" = true",
            "\"ai.assignment.default_embedding\" = \"service:embed\"",
        ] {
            assert_eq!(local_only(file), None, "{file}");
        }
    }

    #[test]
    fn the_word_list_turns_on_only_when_both_places_were_on() {
        let list = |lines: &str| carried(lines).get("memory.word_list").cloned();
        let one = "\"memory.translate\" = true\n\"memory.voice_input\" = false";
        let both = "\"memory.translate\" = true\n\"memory.voice_input\" = true";
        assert_eq!(list(one), Some(false.into()));
        assert_eq!(list(both), Some(true.into()));
    }

    #[test]
    fn the_lab_switch_becomes_an_installed_app_and_keeps_the_others() {
        let on = "\"labs.translate_space_enabled\" = true\n\"apps.installed\" = [\"creator\"]\n\"apps.enabled\" = [\"off:creator\"]";
        let mut settings = Settings::default();
        for (key, value) in carried(on) {
            settings.set(key, value);
        }
        assert!(crate::apps::is_installed(&settings, "creator"));
        assert!(
            !crate::apps::is_enabled(&settings, "creator"),
            "停用的还是停用"
        );
        assert_eq!(
            crate::apps::is_enabled(&settings, "screen_translate"),
            cfg!(target_os = "macos")
        );
        assert!(carried("\"labs.translate_space_enabled\" = false").is_empty());
    }

    #[test]
    fn transcripts_stay_reachable_after_the_two_lists_became_one() {
        let rail = |tokens: &str| {
            carried(&format!("\"workspace.rail_layout\" = [{tokens}]"))
                .get("workspace.rail_layout")
                .and_then(|value| value.as_string_list().map(<[String]>::to_vec))
        };
        assert_eq!(
            rail("\"notes\", \"hidden:recordings\", \"transcripts\""),
            Some(
                ["notes", "recordings", "transcripts"]
                    .map(String::from)
                    .to_vec()
            )
        );
        // 两个都收起的照旧收起；没有旧格子的不换算。
        assert_eq!(rail("\"hidden:recordings\", \"hidden:transcripts\""), None);
        assert_eq!(rail("\"notes\", \"hidden:recordings\""), None);
    }

    #[test]
    fn enlarged_text_is_never_made_smaller() {
        let size = |lines: &str| {
            carried(lines)
                .get("appearance.ui_size")
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap()
        };
        assert_eq!(size("\"appearance.font_scale\" = 100"), "standard");
        assert_eq!(size("\"appearance.font_scale\" = 90"), "small");
        assert_eq!(size("\"appearance.font_scale\" = 105"), "large");
        assert_eq!(size("\"appearance.font_scale\" = 125"), "xlarge");
        assert_eq!(size("\"appearance.density\" = \"comfortable\""), "large");
    }
}
