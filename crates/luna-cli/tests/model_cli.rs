//! `luna model | provider` 与 `--config` 的端到端用例（PRD-08-002 / 005）：真的起 `luna` 二进制，
//! 配置文件、模型根与应用锁全在临时目录里，不碰本机应用的数据、不联网。

use luna_config::Settings;
use std::path::PathBuf;
use std::process::{Command, Output};

const SMALL: &str = "whisper-small-q5_1-ggml";

/// 临时的「应用」：一份配置文件，模型根指到旁边的 `models/`。
struct App {
    dir: tempfile::TempDir,
}

impl App {
    fn new(pairs: &[(&str, &str)]) -> Self {
        Self::with(|settings| {
            for (key, value) in pairs {
                settings.set(*key, *value);
            }
        })
    }

    fn with(configure: impl FnOnce(&mut Settings)) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let mut settings = Settings::with_defaults();
        settings.set(
            "storage.models_root",
            dir.path().join("models").to_string_lossy().into_owned(),
        );
        configure(&mut settings);
        settings.save_path(&dir.path().join("config.toml")).unwrap();
        Self { dir }
    }

    fn config(&self) -> PathBuf {
        self.dir.path().join("config.toml")
    }

    fn install(&self, id: &str) {
        let entry = luna_model_catalog::lookup(id).unwrap();
        let weight = self.dir.path().join("models").join(id).join("weights.bin");
        assert!(entry.weight_rel.is_none(), "用例只造目录式安装");
        std::fs::create_dir_all(weight.parent().unwrap()).unwrap();
        std::fs::write(weight, b"w").unwrap();
    }

    fn luna(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_luna"))
            .arg("--config")
            .arg(self.config())
            .args(args)
            .output()
            .unwrap()
    }

    fn setting(&self, key: &str) -> Option<String> {
        Settings::load_path(&self.config())
            .0
            .get_str(key)
            .filter(|value| !value.is_empty())
    }
}

fn code(output: &Output) -> i32 {
    output.status.code().unwrap()
}

fn json(output: &Output) -> serde_json::Value {
    serde_json::from_slice(&output.stdout).unwrap()
}

fn assignment<'a>(list: &'a serde_json::Value, slot: &str) -> &'a serde_json::Value {
    list["assignments"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["slot"] == slot)
        .unwrap()
}

#[test]
fn the_config_flag_is_where_the_model_list_reads_selection_and_models() {
    let app = App::new(&[("ai.local_model.transcription", SMALL)]);
    let before = app.luna(&["model", "list", "--json"]);
    assert_eq!(
        code(&before),
        0,
        "{}",
        String::from_utf8_lossy(&before.stderr)
    );
    let list = json(&before);
    let batch = assignment(&list, "batch_asr");
    assert_eq!(
        batch["effective_target"], SMALL,
        "批量转写继承实时转写的选择"
    );
    assert_eq!(batch["source"], "inherited");
    assert_eq!(batch["setting_key"], serde_json::Value::Null);
    let small = |list: &serde_json::Value| {
        list["models"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["id"] == SMALL)
            .unwrap()
            .clone()
    };
    assert_eq!(small(&list)["status"], "downloadable");

    app.install(SMALL);
    let list = json(&app.luna(&["model", "list", "--json"]));
    assert_eq!(small(&list)["status"], "installed");
    assert_eq!(
        small(&list)["assigned_slots"],
        serde_json::json!(["realtime_asr", "batch_asr"])
    );
}

#[test]
fn set_default_is_refused_while_the_app_runs_and_written_once_it_is_closed() {
    let app = App::new(&[]);
    app.install(SMALL);
    let lock = luna_config::app_lock::hold(app.dir.path()).unwrap();
    let refused = app.luna(&["model", "set-default", "realtime_asr", SMALL]);
    assert_eq!(code(&refused), 6);
    assert_eq!(
        app.setting("ai.local_model.transcription"),
        None,
        "应用开着时一个字都不写"
    );

    drop(lock);
    let written = app.luna(&["model", "set-default", "realtime_asr", SMALL]);
    assert_eq!(
        code(&written),
        0,
        "{}",
        String::from_utf8_lossy(&written.stderr)
    );
    assert_eq!(
        app.setting("ai.local_model.transcription").as_deref(),
        Some(SMALL)
    );
}

#[test]
fn set_default_names_the_settings_it_resets_before_writing() {
    let app = App::new(&[]);
    app.install(SMALL);
    let stale = std::fs::read_to_string(app.config()).unwrap().replace(
        "\"appearance.theme\" = \"system\"",
        "\"appearance.theme\" = \"retired-look\"",
    );
    assert!(stale.contains("retired-look"));
    std::fs::write(app.config(), stale).unwrap();
    let written = app.luna(&["model", "set-default", "realtime_asr", SMALL]);
    let stderr = String::from_utf8_lossy(&written.stderr);
    assert_eq!(code(&written), 0, "{stderr}");
    assert!(stderr.contains("appearance.theme"), "{stderr}");
    assert!(!stderr.contains("retired-look"), "只说键名：{stderr}");
    assert_ne!(
        app.setting("appearance.theme").as_deref(),
        Some("retired-look")
    );
}

#[test]
fn set_default_checks_the_slot_the_model_and_its_capability() {
    let app = App::new(&[]);
    assert_eq!(
        code(&app.luna(&["model", "set-default", "no_such_slot", SMALL])),
        2
    );
    assert_eq!(
        code(&app.luna(&["model", "set-default", "batch_asr", SMALL])),
        2,
        "跟着实时转写走，不能单独选"
    );
    assert_eq!(
        code(&app.luna(&["model", "set-default", "realtime_asr", SMALL])),
        3,
        "没装"
    );
    app.install(SMALL);
    assert_eq!(
        code(&app.luna(&["model", "set-default", "default_llm", SMALL])),
        2,
        "转写模型不能当对话模型"
    );
    assert_eq!(app.setting("ai.local_model.chat"), None);
}

#[test]
fn download_never_replaces_a_model_installed_at_another_version() {
    let app = App::new(&[]);
    app.install(SMALL);
    let dir = app.dir.path().join("models").join(SMALL);
    std::fs::write(
        dir.join(luna_model_fetch::layout::INSTALL_DIR_MANIFEST_FILE),
        r#"{"sha256":"an-update-the-app-installed"}"#,
    )
    .unwrap();
    let refused = app.luna(&["model", "download", SMALL]);
    assert_eq!(code(&refused), 2);
    assert_eq!(std::fs::read(dir.join("weights.bin")).unwrap(), b"w");
    assert!(!app
        .dir
        .path()
        .join("models")
        .join(format!(".{SMALL}.download"))
        .exists());
}

// 缺省模型根按 macOS 的数据目录布局造（CI 只在 macOS 上跑）。
#[cfg(target_os = "macos")]
#[test]
fn set_default_never_overwrites_an_unreadable_or_missing_config() {
    // 读不出的配置回到缺省，缺省模型根在 HOME 下：把 HOME 换成临时目录并在那里装好模型，
    // 于是「拒绝」只能来自配置这一道，也碰不到这台机器上真实的应用数据。
    let app = App::new(&[]);
    let home = app.dir.path().join("home");
    let models = home.join("Library/Application Support/app.lunarca.luna/models");
    std::fs::create_dir_all(models.join(SMALL)).unwrap();
    std::fs::write(models.join(SMALL).join("weights.bin"), b"w").unwrap();
    let luna = |config: &std::path::Path| {
        Command::new(env!("CARGO_BIN_EXE_luna"))
            .env("HOME", &home)
            .arg("--config")
            .arg(config)
            .args(["model", "set-default", "realtime_asr", SMALL])
            .output()
            .unwrap()
    };

    let corrupt = "privacy.strict_local = true\n[[[ not toml\n";
    std::fs::write(app.config(), corrupt).unwrap();
    assert_eq!(code(&luna(&app.config())), 3);
    assert_eq!(std::fs::read_to_string(app.config()).unwrap(), corrupt);

    let missing = app.dir.path().join("elsewhere").join("config.toml");
    assert_eq!(code(&luna(&missing)), 3);
    assert!(
        !missing.parent().unwrap().exists(),
        "不在那里新建配置，也不留锁文件"
    );
}

#[test]
fn download_respects_strict_local_and_unknown_ids_without_touching_the_network() {
    let strict = App::with(|settings| settings.set("privacy.strict_local", true));
    let refused = strict.luna(&["model", "download", SMALL]);
    assert_eq!(code(&refused), 2);
    assert!(
        !strict.dir.path().join("models").exists(),
        "严格本地：连暂存目录都不建"
    );
    let app = App::new(&[]);
    assert_eq!(code(&app.luna(&["model", "download", "no-such-model"])), 2);
}

/// 应用开着时不下载：两边的安装各有各的排队，会同写一个断点文件。严格本地一并开着，
/// 这一道失效时也只会退到退出码 2，不会真去联网。
#[test]
fn download_is_refused_while_the_app_runs() {
    let app = App::with(|settings| settings.set("privacy.strict_local", true));
    let lock = luna_config::app_lock::hold(app.dir.path()).unwrap();
    assert_eq!(code(&app.luna(&["model", "download", SMALL])), 6);
    assert!(!app.dir.path().join("models").exists(), "连暂存目录都不建");
    drop(lock);
    assert_eq!(code(&app.luna(&["model", "download", SMALL])), 2);
}

/// 读不出的配置（损坏，或 `--config` 指错）里严格本地开没开不知道：不下载，其余命令说一句再按缺省继续。
#[test]
fn an_unreadable_config_never_downloads_and_is_said_out_loud() {
    let app = App::new(&[]);
    std::fs::write(
        app.config(),
        "privacy.strict_local = true\nthis is not toml",
    )
    .unwrap();
    let refused = app.luna(&["model", "download", SMALL]);
    assert_eq!(code(&refused), 3);
    assert!(!app.dir.path().join("models").exists(), "连暂存目录都不建");
    let listed = app.luna(&["model", "list", "--json"]);
    assert_eq!(code(&listed), 0);
    assert!(String::from_utf8_lossy(&listed.stderr).contains("读不出"));

    let missing = app.dir.path().join("typo.toml");
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_luna"))
            .arg("--config")
            .arg(&missing)
            .args(args)
            .output()
            .unwrap()
    };
    assert_eq!(code(&run(&["model", "download", SMALL])), 3);
    let listed = run(&["provider", "list", "--json"]);
    assert_eq!(code(&listed), 0);
    assert!(String::from_utf8_lossy(&listed.stderr).contains("没有这个文件"));
    assert!(!missing.exists());
}

/// 槽位解析到一个没装的模型时，那个模型不算分给了它（与应用的 `assigned_slots` 同义）。
#[test]
fn a_model_that_is_not_installed_holds_no_slot() {
    let app = App::new(&[("ai.local_model.transcription", SMALL)]);
    let list = json(&app.luna(&["model", "list", "--json"]));
    assert_eq!(assignment(&list, "realtime_asr")["effective_target"], SMALL);
    let row = list["models"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == SMALL)
        .unwrap();
    assert_eq!(row["status"], "downloadable");
    assert_eq!(row["assigned_slots"], serde_json::json!([]));
}

#[test]
fn server_providers_are_listed_but_not_tested_from_the_cli() {
    let app = App::new(&[]);
    let list = json(&app.luna(&["provider", "list", "--json"]));
    let cloud = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "lunarca-cloud")
        .unwrap();
    assert_eq!(cloud["location"], "server");
    assert_eq!(cloud["usable"], false);
    let whisper = list
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["id"] == "local-whisper")
        .unwrap();
    assert_eq!(whisper["model"], "whisper-tiny-bundled", "没选过就用随包档");
    let refused = app.luna(&["provider", "test", "lunarca-cloud"]);
    assert_eq!(code(&refused), 2);
    assert!(String::from_utf8_lossy(&refused.stderr).contains("PRD-23-009"));
    assert_eq!(
        code(&app.luna(&["provider", "test", "no-such-provider"])),
        2
    );
}

#[test]
fn a_relative_config_path_resolves_against_the_working_directory() {
    let app = App::new(&[("ai.local_model.chat", "qwen3.5-2b-q8_0-gguf")]);
    let output = Command::new(env!("CARGO_BIN_EXE_luna"))
        .current_dir(app.dir.path())
        .args(["--config", "config.toml", "model", "list", "--json"])
        .output()
        .unwrap();
    let list = json(&output);
    assert_eq!(
        assignment(&list, "default_llm")["configured_target"],
        "qwen3.5-2b-q8_0-gguf"
    );
}
