//! 应用更新只下载变化的部分（PRD-09-051，TDD-13 §5）。
//!
//! 清单给几个旧版本各准备了一份差量补丁（`scripts/release-manifest.mjs` 写进去）。装着的正好是其中一版，就只下补丁，
//! 在本机还原出新版更新包；没有对应的补丁，或者任何一步不成，就照旧下载完整包。补丁和还原出的包各有发布者的签名，
//! 两道都由 `tauri-plugin-updater` 用编进应用的公钥验。

use std::path::PathBuf;

use serde::Deserialize;
use serde_json::Value;
use tauri_plugin_updater::Update;

#[derive(Debug, PartialEq, Deserialize)]
struct Patch {
    url: tauri::Url,
    signature: String,
}

/// 清单里给 `current` 这一版的补丁，和还原出的包该有的签名。
fn patch_in(manifest: &Value, target: &str, current: &str) -> Option<(Patch, String)> {
    let platform = manifest.get("platforms")?.get(target)?;
    let patch = Patch::deserialize(platform.get("patches")?.get(current)?).ok()?;
    let rebuilt = platform.get("rebuilt_signature")?.as_str()?.to_owned();
    Some((patch, rebuilt))
}

/// 正在运行的这个 `.app`；不是从应用包里跑的（开发时直接执行）就没有。
pub(crate) fn installed_app() -> Option<PathBuf> {
    let app =
        tauri_plugin_updater::extract_path_from_executable(&std::env::current_exe().ok()?).ok()?;
    (app.extension()? == "app").then_some(app)
}

/// 下载这一版：能用补丁就用补丁。返回验过签的更新包，以及安装它要用的 [`Update`]（带着与这个包对应的签名）。
pub(crate) async fn download(
    update: &Update,
    installed: Option<PathBuf>,
) -> tauri_plugin_updater::Result<(Update, Vec<u8>)> {
    if let Some(app) = installed {
        if let Some(rebuilt) = download_patch(update, app).await {
            return Ok(rebuilt);
        }
    }
    let package = update.download(|_, _| {}, || {}).await?;
    Ok((update.clone(), package))
}

async fn download_patch(update: &Update, app: PathBuf) -> Option<(Update, Vec<u8>)> {
    let target = tauri_plugin_updater::target()?;
    let (patch, rebuilt_signature) = patch_in(&update.raw_json, &target, &update.current_version)?;
    let mut source = update.clone();
    source.download_url = patch.url;
    source.signature = patch.signature;
    let result = match source.download(|_, _| {}, || {}).await {
        Ok(patch) => {
            let mut rebuilt = update.clone();
            rebuilt.signature = rebuilt_signature;
            tauri::async_runtime::spawn_blocking(move || {
                let package = luna_delta::apply(&app, &patch).map_err(|e| e.to_string())?;
                rebuilt.verify(&package).map_err(|e| e.to_string())?;
                Ok((rebuilt, package))
            })
            .await
            .unwrap_or_else(|e| Err(e.to_string()))
        }
        Err(e) => Err(e.to_string()),
    };
    result
        .inspect_err(|e| eprintln!("[update] patch not used, downloading the full package: {e}"))
        .ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 只认写给自己这一版的补丁；没有、缺签名或写坏了都当没有，照旧下载完整包。
    #[test]
    fn a_patch_is_used_only_for_the_version_it_was_made_for() {
        let manifest: Value = serde_json::json!({
            "platforms": { "darwin-aarch64": {
                "url": "https://lunarca.app/releases/1.12.0/full.app.tar.gz",
                "signature": "full",
                "rebuilt_signature": "rebuilt",
                "patches": {
                    "1.11.0": { "url": "https://lunarca.app/releases/1.12.0/from-1.11.0.patch", "signature": "patch" },
                    "1.10.0": { "url": "not a url", "signature": "patch" },
                },
            } },
        });
        let (patch, rebuilt) = patch_in(&manifest, "darwin-aarch64", "1.11.0").unwrap();
        assert_eq!(patch.url.path(), "/releases/1.12.0/from-1.11.0.patch");
        assert_eq!(
            (patch.signature.as_str(), rebuilt.as_str()),
            ("patch", "rebuilt")
        );

        for (target, current) in [
            ("darwin-aarch64", "1.9.0"),
            ("darwin-aarch64", "1.10.0"),
            ("windows-x86_64", "1.11.0"),
        ] {
            assert_eq!(
                patch_in(&manifest, target, current),
                None,
                "{target} {current}"
            );
        }
        let mut unsigned = manifest;
        unsigned["platforms"]["darwin-aarch64"]["rebuilt_signature"].take();
        assert_eq!(patch_in(&unsigned, "darwin-aarch64", "1.11.0"), None);
    }
}
