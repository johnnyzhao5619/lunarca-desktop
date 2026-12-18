//! 这台设备上应用的配置与模型（PRD-08-005）：设备配置文件（`--config` 可换）、模型根、
//! 「应用为这件事选了哪个模型」。解析全部走应用同一份共享函数（`luna-model-catalog` 的分配槽、
//! `luna-model-fetch` 的磁盘布局），命令行只在选中的模型不在本机时退回本机缺省并在 stderr 说明。

use luna_config::Settings;
use luna_model_catalog::assignment;
use luna_model_catalog::GgufRole;
use luna_model_fetch::inventory::inventory;
use luna_model_fetch::layout::{self, EngineCandidate};
use std::path::{Path, PathBuf};

/// 设备配置与模型根。
pub(crate) struct Device {
    /// 设备配置文件（`--config`，缺省应用配置目录里的 `config.toml`）。定不下来为 `None`。
    pub config_file: Option<PathBuf>,
    pub settings: Settings,
    pub models_root: PathBuf,
    /// 应用资源根（随包转写档的母版在这里）。
    pub resources: PathBuf,
    /// 配置没读出来的原因（损坏、版本更高，或 `--config` 指的文件不在）：此时 `settings` 是缺省值，
    /// 严格本地、模型根这些都不是用户设的。
    pub unreadable: Option<String>,
}

impl Device {
    /// 按 `--config`（或应用的配置目录）读设备配置；没读出来就在 stderr 说一句再按缺省值继续。
    pub fn load() -> Self {
        let device = Self::load_quiet();
        if let (Some(reason), Some(file)) = (&device.unreadable, &device.config_file) {
            eprintln!(
                "luna: {} 读不出（{reason}），这次按缺省设置",
                file.display()
            );
        }
        device
    }

    /// 同 [`Self::load`]，不出声——调用方自己按 `unreadable` 拒绝或说明。
    pub fn load_quiet() -> Self {
        let config_file = crate::config_file();
        let Some(path) = config_file.as_deref() else {
            return Self::with_settings(None, Settings::with_defaults());
        };
        let (settings, outcome) = Settings::load_path(path);
        let unreadable = match outcome {
            luna_config::LoadOutcome::Recovered(reason) => Some(reason),
            // 明说了用哪一份、那里却没有：多半是路径打错了，不当成「还没有配置」。
            luna_config::LoadOutcome::CreatedDefault if crate::config_is_explicit() => {
                Some("没有这个文件".to_owned())
            }
            _ => None,
        };
        Self {
            unreadable,
            ..Self::with_settings(config_file, settings)
        }
    }

    pub fn with_settings(config_file: Option<PathBuf>, settings: Settings) -> Self {
        let app_data_dir =
            dirs::data_dir().map(|dir| dir.join(luna_config::identity::APP_IDENTIFIER));
        let models_root = layout::models_root(
            settings.get_str("storage.models_root").as_deref(),
            app_data_dir,
        );
        Self {
            config_file,
            settings,
            models_root,
            resources: crate::local_router::default_resources(),
            unreadable: None,
        }
    }

    /// 配置目录（应用锁与库注册表所在）。
    pub fn config_dir(&self) -> Option<&Path> {
        self.config_file.as_deref().and_then(Path::parent)
    }

    fn read(&self) -> impl Fn(&str) -> Option<String> + '_ {
        |key| self.settings.get_str(key)
    }

    /// 引擎里能跑的已装模型（与应用编排引擎同一份扫描）。
    pub fn engine_models(&self) -> Vec<EngineCandidate> {
        layout::installed_engine_candidates(&self.models_root, engine_build())
    }

    /// 槽位此刻解析出的目标（与应用的模型分配同一份解析）。
    pub fn effective_target(&self, slot: &str, engine: &[EngineCandidate]) -> Option<String> {
        let refs: Vec<_> = engine.iter().map(EngineCandidate::model_ref).collect();
        assignment::effective_target(
            &self.read(),
            &refs,
            self.settings.server_transcription_allowed(),
            slot,
        )
    }

    /// 槽位的来历（`explicit` / `inherited` / `device_policy`）。
    pub fn source(&self, slot: &str) -> &'static str {
        assignment::source(&self.read(), slot)
    }

    /// 应用为批量转写选的 whisper 模型；不在本机（服务端转写、没装）时退回随包小模型，
    /// 退回的原因放在 `fallback` 里由调用方说。
    pub fn asr_model(&self) -> Choice<PathBuf> {
        let bundled = Choice {
            id: assignment::BUNDLED_WHISPER_ID.to_owned(),
            model: bundled_whisper(&self.models_root, &self.resources),
            fallback: None,
        };
        let Some(target) = self.effective_target("batch_asr", &[]) else {
            return bundled;
        };
        if target == assignment::REMOTE_ASR_TARGET {
            return bundled.because("应用里转写交给服务端，命令行只在本机跑".to_owned());
        }
        if target == assignment::BUNDLED_WHISPER_ID {
            return bundled;
        }
        let installed = inventory(&self.models_root, engine_build())
            .into_iter()
            .find(|record| record.id == target)
            .and_then(|record| record.weight_path());
        match installed {
            Some(model) => Choice {
                id: target,
                model,
                fallback: None,
            },
            None => bundled.because(format!("应用选的转写模型 {target} 不在这台机器上")),
        }
    }

    /// 应用为这个对话槽选的本机模型；选中的不是装着的本机模型时退回本机缺省（设备策略档），
    /// 原因放在 `fallback` 里。这一类模型一个都没装时为 `None`。
    pub fn engine_model(&self, slot: &str) -> Option<Choice<EngineCandidate>> {
        let engine = self.engine_models();
        let embed = slot == "default_embedding";
        let pick = |id: &str| {
            engine
                .iter()
                .find(|c| c.id == id && matches!(c.role, GgufRole::Embed { .. }) == embed)
                .cloned()
        };
        let target = self.effective_target(slot, &engine);
        if let Some(found) = target.as_deref().and_then(pick) {
            return Some(Choice {
                id: found.id.clone(),
                model: found,
                fallback: None,
            });
        }
        let refs: Vec<_> = engine.iter().map(EngineCandidate::model_ref).collect();
        let local = assignment::effective_target(&|_| None, &refs, false, slot)
            .as_deref()
            .and_then(pick)?;
        let choice = Choice {
            id: local.id.clone(),
            model: local,
            fallback: None,
        };
        Some(match target {
            Some(target) => {
                choice.because(format!("应用选的 {target} 不是这台机器上装着的本机模型"))
            }
            None => choice,
        })
    }
}

/// 命令行此刻用哪个模型：`fallback` 为 `Some` = 应用选的那个这里用不了，退回了本机缺省。
pub(crate) struct Choice<M> {
    pub id: String,
    pub model: M,
    pub fallback: Option<String>,
}

impl<M> Choice<M> {
    fn because(mut self, reason: String) -> Self {
        self.fallback = Some(reason);
        self
    }

    /// 退回了本机缺省就在 stderr 说一句，然后交出模型。
    pub fn announce(self) -> (String, M) {
        if let Some(reason) = &self.fallback {
            note!("luna: {reason}——改用 {}", self.id);
        }
        (self.id, self.model)
    }
}

/// 随包转写档：物化到模型根的那份优先，否则用资源目录里的母版。
fn bundled_whisper(models_root: &Path, resources: &Path) -> PathBuf {
    let materialized =
        layout::luna_managed_weight_path(models_root, assignment::BUNDLED_WHISPER_ID);
    if materialized.is_file() {
        return materialized;
    }
    resources.join(luna_model_fetch::inventory::BUNDLED_WHISPER_RESOURCE_REL)
}

/// 本平台随包引擎的构建号（目录条目可见性的门，与应用同一个答案）。
pub(crate) fn engine_build() -> Option<u32> {
    luna_engine::llama::runtime::engine_build()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn device(pairs: &[(&str, &str)], root: &Path) -> Device {
        let mut settings = Settings::with_defaults();
        settings.set("storage.models_root", root.to_string_lossy().into_owned());
        for (key, value) in pairs {
            settings.set(*key, *value);
        }
        Device::with_settings(None, settings)
    }

    fn install_weight(root: &Path, id: &str) -> PathBuf {
        let entry = luna_model_catalog::lookup(id).unwrap();
        let path = layout::spec_weight_path(root, entry);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, b"w").unwrap();
        path
    }

    #[test]
    fn transcription_follows_the_app_and_falls_back_only_when_not_installed() {
        let dir = tempfile::tempdir().unwrap();
        let master = crate::local_router::default_resources().join("models/ggml-tiny-q5_1.bin");
        let pick = |pairs: &[(&str, &str)]| {
            let choice = device(pairs, dir.path()).asr_model();
            (choice.id, choice.model, choice.fallback.is_some())
        };
        let bundled = assignment::BUNDLED_WHISPER_ID.to_owned();
        // 没选过：设备策略档 = 随包档；没物化到模型根时用资源里的母版。
        assert_eq!(pick(&[]), (bundled.clone(), master.clone(), false));
        let materialized = install_weight(dir.path(), assignment::BUNDLED_WHISPER_ID);
        assert_eq!(pick(&[]), (bundled.clone(), materialized.clone(), false));
        // 应用选了 small（批量档继承实时档）：没装就退回并说明，装了就用它。
        let small = [("ai.assignment.realtime_asr", "whisper-small-q5_1-ggml")];
        assert_eq!(pick(&small), (bundled.clone(), materialized.clone(), true));
        let weight = install_weight(dir.path(), "whisper-small-q5_1-ggml");
        assert_eq!(
            pick(&small),
            ("whisper-small-q5_1-ggml".to_owned(), weight, false)
        );
        // 服务端转写：命令行只在本机跑。
        let server = [("ai.assignment.batch_asr", assignment::REMOTE_ASR_TARGET)];
        assert_eq!(pick(&server), (bundled, materialized, true));
    }

    #[test]
    fn config_dir_is_the_config_files_directory() {
        let device = Device::with_settings(
            Some(PathBuf::from("/tmp/x/config.toml")),
            Settings::with_defaults(),
        );
        assert_eq!(device.config_dir(), Some(Path::new("/tmp/x")));
    }
}
