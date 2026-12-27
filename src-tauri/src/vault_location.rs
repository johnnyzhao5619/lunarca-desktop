//! 一个文件夹由哪个别的同步盘同步（ADR-148 ⑨），与据此定的新建库默认位置（PRD-14-040）。
//!
//! 同一个文件夹由两套同步各自改写，会互相生出冲突副本、把旧版本盖回来。所以「文档」由 iCloud
//! （「桌面与文稿」）或 OneDrive（「电脑文件夹备份」）同步时，默认库改到用户目录下的
//! [`DRIVE_AVOIDING_DIR`]；用户自己选了同步盘里的位置只提示、不拦；开启 Lunarca 同步则要先确认
//! （[`require_drive_ack`]）。
//!
//! 判定只有 [`sync_drive_of`] 一处：固定路径（[`drive_by_path`]）、OneDrive 自己设的环境变量
//! （[`ONEDRIVE_ENV_VARS`]）、macOS 问系统（「桌面与文稿」从路径上看不出来）。用户自己另建同步
//! 文件夹的网盘认不出。

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

/// 默认库的目录名（「文档」下）。
pub const DEFAULT_VAULT_DIR: &str = "LunaVault";
/// 「文档」由别的同步盘同步时，默认库在用户目录下用的目录名。
pub const DRIVE_AVOIDING_DIR: &str = "Lunarca";
/// OneDrive 客户端设的同步根环境变量（个人版、工作或学校版，以及最近登录的那个）。
pub const ONEDRIVE_ENV_VARS: [&str; 3] = ["OneDrive", "OneDriveConsumer", "OneDriveCommercial"];

/// 建议的默认库位置。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultVaultLocation {
    pub path: PathBuf,
    /// 「文档」由这个盘同步，所以改放到了用户目录下。
    pub avoided_drive: Option<String>,
}

/// 从环境变量取 OneDrive 的同步根（`get` 注入便于单测）：空值与相对路径不算。
pub fn onedrive_roots_from(get: impl Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    ONEDRIVE_ENV_VARS
        .iter()
        .filter_map(|name| get(name))
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .collect()
}

/// 本机 OneDrive 的同步根（读进程环境变量）。
#[must_use]
pub fn onedrive_roots() -> Vec<PathBuf> {
    onedrive_roots_from(|name| std::env::var_os(name))
}

/// 路径分量的比较形：Windows 路径不分大小写，`\\?\C:` 与 `C:` 是同一个盘。
fn comparable(path: &Path) -> Vec<String> {
    path.components()
        .filter_map(|component| match component {
            Component::Prefix(prefix) => Some(match prefix.kind() {
                std::path::Prefix::Disk(letter) | std::path::Prefix::VerbatimDisk(letter) => {
                    format!("{}:", char::from(letter).to_ascii_lowercase())
                }
                std::path::Prefix::UNC(server, share)
                | std::path::Prefix::VerbatimUNC(server, share) => format!(
                    r"\\{}\{}",
                    server.to_string_lossy().to_lowercase(),
                    share.to_string_lossy().to_lowercase()
                ),
                _ => prefix.as_os_str().to_string_lossy().to_lowercase(),
            }),
            Component::RootDir => Some(String::from("/")),
            Component::CurDir => None,
            Component::ParentDir => Some(String::from("..")),
            Component::Normal(name) => Some(name.to_string_lossy().to_lowercase()),
        })
        .collect()
}

/// `path` 在 `root` 里（含 `root` 本身）：按路径分量比，不分大小写——`C:\Users\me\OneDriveX`
/// 不在 `C:\Users\me\OneDrive` 里。
#[must_use]
pub fn is_within(path: &Path, root: &Path) -> bool {
    let path = comparable(path);
    let root = comparable(root);
    !root.is_empty() && path.len() >= root.len() && path[..root.len()] == root[..]
}

/// 从路径形状认同步盘（纯函数）：各家客户端固定用的位置。
fn drive_by_path(path: &Path) -> Option<String> {
    let parts: Vec<String> = path
        .components()
        .map(|part| part.as_os_str().to_string_lossy().into_owned())
        .collect();
    let lower: Vec<String> = parts.iter().map(|part| part.to_lowercase()).collect();
    for (i, pair) in lower.windows(2).enumerate() {
        match (pair[0].as_str(), pair[1].as_str()) {
            ("library", "mobile documents") => return Some("iCloud".into()),
            // 文件夹名是「盘名」或「盘名-账户」：`GoogleDrive-a@b.c`、`OneDrive-Personal`。
            ("library", "cloudstorage") => {
                let name = parts.get(i + 2)?.split('-').next()?;
                return Some(match name {
                    "GoogleDrive" => "Google Drive".into(),
                    other => other.to_owned(),
                });
            }
            _ => {}
        }
    }
    lower.iter().find_map(|part| {
        Some(match part.as_str() {
            "iclouddrive" => "iCloud".to_owned(),
            "dropbox" => "Dropbox".to_owned(),
            "google drive" | "my drive" => "Google Drive".to_owned(),
            "onedrive" => "OneDrive".to_owned(),
            other if other.starts_with("dropbox (") => "Dropbox".to_owned(),
            other if other.starts_with("onedrive - ") => "OneDrive".to_owned(),
            _ => return None,
        })
    })
}

/// 离 `path` 最近的、此刻存在的那一层（含它自己）：落点还没建时按它问系统。
fn nearest_existing(path: &Path) -> Option<&Path> {
    path.ancestors().find(|dir| dir.exists())
}

/// macOS：这个文件夹由 iCloud 同步（含「桌面与文稿」）。
#[cfg(target_os = "macos")]
fn in_icloud(path: &Path) -> bool {
    use objc2_foundation::{NSFileManager, NSString, NSURL};
    let Some(dir) = nearest_existing(path) else {
        return false;
    };
    let url = NSURL::fileURLWithPath(&NSString::from_str(&dir.to_string_lossy()));
    NSFileManager::defaultManager().isUbiquitousItemAtURL(&url)
}

#[cfg(not(target_os = "macos"))]
fn in_icloud(_path: &Path) -> bool {
    false
}

/// `path` 由哪个别的同步盘同步（给人看的盘名）；不在任何一个里 = `None`。
#[must_use]
pub fn sync_drive_of(path: &Path) -> Option<String> {
    drive_by_path(path)
        .or_else(|| {
            onedrive_roots()
                .iter()
                .any(|root| is_within(path, root))
                .then(|| "OneDrive".to_owned())
        })
        .or_else(|| in_icloud(path).then(|| "iCloud".to_owned()))
}

/// 在同步盘里的文件夹要用户明确确认过，才开始 Lunarca 同步（ADR-148 ⑨）。
///
/// # Errors
/// 在同步盘里而没带确认：`sync_drive_unconfirmed`。
pub fn require_drive_ack(path: &Path, accepted: bool) -> Result<(), String> {
    if accepted || sync_drive_of(path).is_none() {
        Ok(())
    } else {
        Err("sync_drive_unconfirmed".into())
    }
}

/// 默认库位置（`drive_of` 注入便于单测）：「文档」不由别的盘同步 → 「文档」下的
/// [`DEFAULT_VAULT_DIR`]；由别的盘同步 → 用户目录下的 [`DRIVE_AVOIDING_DIR`]（用户目录取不到、或它
/// 本身也在同步盘里，就只好照旧）；「文档」取不到 → 用户目录下的 [`DEFAULT_VAULT_DIR`]。两者都取不到
/// = `None`。
#[must_use]
pub fn default_vault_location(
    documents: Option<&Path>,
    home: Option<&Path>,
    drive_of: impl Fn(&Path) -> Option<String>,
) -> Option<DefaultVaultLocation> {
    if let (Some(drive), Some(home)) = (documents.and_then(&drive_of), home) {
        if drive_of(home).is_none() {
            return Some(DefaultVaultLocation {
                path: home.join(DRIVE_AVOIDING_DIR),
                avoided_drive: Some(drive),
            });
        }
    }
    documents.or(home).map(|base| DefaultVaultLocation {
        path: base.join(DEFAULT_VAULT_DIR),
        avoided_drive: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 测试用的用户目录：两种平台各用自己的绝对路径写法，判定逻辑不变。
    fn home() -> PathBuf {
        if cfg!(windows) {
            PathBuf::from(r"C:\Users\me")
        } else {
            PathBuf::from("/Users/me")
        }
    }

    /// 测试用的判定：`root` 之内由 `name` 同步。
    fn synced(root: PathBuf, name: &'static str) -> impl Fn(&Path) -> Option<String> {
        move |path| is_within(path, &root).then(|| name.to_owned())
    }

    #[test]
    fn documents_in_a_sync_drive_moves_the_default_to_the_user_folder() {
        for (documents, drive) in [
            (home().join("OneDrive").join("Documents"), "OneDrive"),
            (home().join("Documents"), "iCloud"),
        ] {
            let location = default_vault_location(
                Some(&documents),
                Some(&home()),
                synced(documents.clone(), drive),
            );
            assert_eq!(
                location,
                Some(DefaultVaultLocation {
                    path: home().join("Lunarca"),
                    avoided_drive: Some(drive.to_owned()),
                })
            );
        }
    }

    #[test]
    fn documents_outside_any_sync_drive_keeps_the_usual_default() {
        let documents = home().join("Documents");
        let location = default_vault_location(
            Some(&documents),
            Some(&home()),
            synced(home().join("OneDrive"), "OneDrive"),
        )
        .expect("location");
        assert_eq!(location.path, documents.join("LunaVault"));
        assert_eq!(location.avoided_drive, None);
    }

    #[test]
    fn missing_folders_fall_back_in_order() {
        let onedrive = || synced(home().join("OneDrive"), "OneDrive");
        let only_home = default_vault_location(None, Some(&home()), onedrive()).expect("home");
        assert_eq!(only_home.path, home().join("LunaVault"));
        let documents = home().join("OneDrive").join("Documents");
        let no_home = default_vault_location(Some(&documents), None, onedrive()).expect("docs");
        assert_eq!(no_home.path, documents.join("LunaVault"));
        assert_eq!(no_home.avoided_drive, None);
        assert_eq!(default_vault_location(None, None, onedrive()), None);
    }

    #[test]
    fn home_itself_in_a_sync_drive_has_nowhere_better_to_go() {
        let documents = home().join("Documents");
        let location =
            default_vault_location(Some(&documents), Some(&home()), synced(home(), "OneDrive"))
                .expect("location");
        assert_eq!(location.path, documents.join("LunaVault"));
        assert_eq!(location.avoided_drive, None);
    }

    #[test]
    fn names_the_sync_drive_a_path_belongs_to() {
        for (path, drive) in [
            (
                "/Users/a/Library/Mobile Documents/com~apple~CloudDocs/Notes",
                "iCloud",
            ),
            ("C:/Users/a/iCloudDrive/Notes", "iCloud"),
            (
                "/Users/a/Library/CloudStorage/GoogleDrive-a@b.c/My Drive/Notes",
                "Google Drive",
            ),
            (
                "/Users/a/Library/CloudStorage/OneDrive-Personal/Notes",
                "OneDrive",
            ),
            ("/Users/a/Library/CloudStorage/Dropbox/Notes", "Dropbox"),
            ("/Users/a/Library/CloudStorage/Box-Box/Notes", "Box"),
            ("/Users/a/Dropbox/Notes", "Dropbox"),
            ("/Users/a/Dropbox (Acme)/Notes", "Dropbox"),
            ("/Users/a/Google Drive/Notes", "Google Drive"),
            ("G:/My Drive/Notes", "Google Drive"),
            ("C:/Users/a/OneDrive - Acme/Notes", "OneDrive"),
        ] {
            assert_eq!(
                drive_by_path(Path::new(path)).as_deref(),
                Some(drive),
                "{path}"
            );
        }
        for path in [
            "/Users/a/Documents/Notes",
            "/Users/a/dropbox-exports/Notes",
            "/Users/a/OneDriveX/Notes",
            "/Users/a/Library/Application Support/Notes",
        ] {
            assert_eq!(drive_by_path(Path::new(path)), None, "{path}");
        }
    }

    /// 还没建的文件夹按最近的那一层上级认（新建库、下载云端库时落点都还不存在）。
    #[test]
    fn a_folder_that_does_not_exist_yet_is_judged_by_its_nearest_parent() {
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(
            nearest_existing(&dir.path().join("a").join("b")),
            Some(dir.path())
        );
        assert_eq!(sync_drive_of(&dir.path().join("a").join("b")), None);
    }

    #[test]
    fn a_vault_in_a_sync_drive_needs_an_explicit_yes() {
        let inside = Path::new("/Users/a/Dropbox/Notes");
        assert_eq!(
            require_drive_ack(inside, false),
            Err("sync_drive_unconfirmed".to_owned())
        );
        assert_eq!(require_drive_ack(inside, true), Ok(()));
        let dir = tempfile::tempdir().expect("tempdir");
        assert_eq!(require_drive_ack(dir.path(), false), Ok(()));
    }

    #[test]
    fn within_compares_whole_components_and_ignores_case() {
        let root = home().join("OneDrive");
        assert!(is_within(&root, &root));
        assert!(is_within(&home().join("onedrive").join("Notes"), &root));
        assert!(!is_within(&home().join("OneDriveX").join("Notes"), &root));
        assert!(!is_within(&home(), &root));
        assert!(!is_within(&home(), Path::new("")));
    }

    #[cfg(windows)]
    #[test]
    fn verbatim_and_plain_drive_prefixes_are_the_same_drive() {
        let root = Path::new(r"C:\Users\me\OneDrive - Contoso");
        assert!(is_within(
            Path::new(r"\\?\c:\users\ME\OneDrive - Contoso\Docs"),
            root
        ));
        assert!(!is_within(
            Path::new(r"D:\Users\me\OneDrive - Contoso"),
            root
        ));
    }

    #[test]
    fn roots_come_from_the_three_variables_and_skip_empty_or_relative() {
        let commercial = home().join("OneDrive - Contoso");
        let consumer = home().join("OneDrive");
        let roots = onedrive_roots_from(|name| match name {
            "OneDrive" => Some(consumer.clone().into_os_string()),
            "OneDriveConsumer" => Some(OsString::new()),
            "OneDriveCommercial" => Some(commercial.clone().into_os_string()),
            _ => Some(OsString::from("relative")),
        });
        assert_eq!(roots, vec![consumer.clone(), commercial.clone()]);
        assert!(onedrive_roots_from(|_| None).is_empty());
    }
}
