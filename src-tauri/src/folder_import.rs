//! 整个文件夹导入（ADR-164 ⑭）：盘点一个文件夹，以及每次导入的账。不碰库、不入队。

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use luna_docimport::DocFormat;
use serde::{Deserialize, Serialize};
use specta::Type;

/// 一次最多导入几份：队列每次变化都整份推给界面，再多要另做一套。
pub const MAX_IMPORTS: usize = 1000;
/// 文件夹里最多几个文件（含跳过的）。
pub const MAX_FILES: usize = 5000;
/// 已结束的导入留最近几次。
const KEPT: usize = 10;
/// 账与续跑档同在 `<Vault>/.luna/`。
pub const LEDGER_FILENAME: &str = "folder-imports.json";

/// 打包成文件夹的文件：访达里看着是一个文件，不往里走。
/// shortcut: 按后缀认，不认没列出的；真遇到了再改问系统（`NSWorkspace.isFilePackage`）。
const PACKAGES: [&str; 20] = [
    "app",
    "band",
    "bundle",
    "fcpbundle",
    "framework",
    "imovielibrary",
    "key",
    "logicx",
    "musiclibrary",
    "numbers",
    "pages",
    "photoslibrary",
    "pkg",
    "playground",
    "rtfd",
    "sparsebundle",
    "textbundle",
    "tvlibrary",
    "xcodeproj",
    "xcworkspace",
];

/// 盘点时就知道导入不了的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SkipReason {
    Unsupported,
    LegacyPowerPoint,
    NeedsMacos,
    TooLarge,
    NotDownloaded,
    Link,
    Unreadable,
    /// 当前笔记库自己。
    Library,
}

#[derive(Debug)]
pub enum ScanError {
    /// 选的文件夹就在当前笔记库里。
    InLibrary,
    TooMany,
    Unreadable(std::io::Error),
}

/// 一份可以导入的文件。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundFile {
    pub path: PathBuf,
    /// 相对于所选文件夹，`/` 分隔；给人看的原名。
    pub rel: String,
    /// 笔记建在落点下的哪个文件夹（`<所选文件夹名>/<子文件夹>`）。
    pub folder: String,
}

#[derive(Debug, Default)]
pub struct Found {
    /// 所选文件夹在库里的名字。
    pub name: String,
    pub documents: Vec<FoundFile>,
    pub media: Vec<FoundFile>,
    pub skipped: Vec<(String, SkipReason)>,
}

/// 盘点 `root`；`library` = 当前笔记库。
///
/// # Errors
/// 见 [`ScanError`]；子文件夹读不了不算错误，列进 `skipped`。
pub fn scan(root: &Path, library: &Path) -> Result<Found, ScanError> {
    let real = std::fs::canonicalize(root).map_err(ScanError::Unreadable)?;
    let library = std::fs::canonicalize(library).unwrap_or_else(|_| library.to_path_buf());
    if real.starts_with(&library) {
        return Err(ScanError::InLibrary);
    }
    // 只有判断库在不在里面用真实路径；任务里存的仍是用户选的那个路径。
    let library = library.strip_prefix(&real).ok().map(|rel| root.join(rel));
    let is_library = |path: &Path| library.as_deref() == Some(path);
    let name = folder_name(&root.file_name().unwrap_or_default().to_string_lossy());
    let mut found = Found {
        name: name.clone(),
        ..Found::default()
    };
    let mut seen = 0;
    let mut pending = vec![(root.to_path_buf(), String::new(), name)];
    while let Some((dir, prefix, folder)) = pending.pop() {
        let entries = std::fs::read_dir(&dir).and_then(|entries| {
            entries
                .map(|entry| entry.and_then(|entry| Ok((entry.file_type()?, entry))))
                .collect::<std::io::Result<Vec<_>>>()
        });
        let entries = match entries {
            Ok(entries) => entries,
            Err(error) if prefix.is_empty() => return Err(ScanError::Unreadable(error)),
            Err(_) => {
                let rel = prefix.trim_end_matches('/').to_owned();
                found.skipped.push((rel, SkipReason::Unreadable));
                continue;
            }
        };
        for (kind, entry) in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if let Some(real) = not_downloaded(&name) {
                let rel = format!("{prefix}{real}");
                found.skipped.push((rel, SkipReason::NotDownloaded));
                continue;
            }
            if is_system_litter(&name) {
                continue;
            }
            let rel = format!("{prefix}{name}");
            if kind.is_dir() && !is_library(&path) && !is_package(&path) {
                let folder = format!("{folder}/{}", folder_name(&name));
                pending.push((path, format!("{rel}/"), folder));
                continue;
            }
            seen += 1;
            if seen > MAX_FILES {
                return Err(ScanError::TooMany);
            }
            let skip = if kind.is_symlink() {
                Some(SkipReason::Link)
            } else if is_library(&path) {
                Some(SkipReason::Library)
            } else if kind.is_dir() {
                Some(SkipReason::Unsupported)
            } else {
                None
            };
            let file = FoundFile {
                path,
                rel,
                folder: folder.clone(),
            };
            match skip.map_or_else(|| sort_out(&file.path), Err) {
                Ok(Kind::Document) => found.documents.push(file),
                Ok(Kind::Media) => found.media.push(file),
                Err(reason) => found.skipped.push((file.rel, reason)),
            }
        }
    }
    if found.documents.len() + found.media.len() > MAX_IMPORTS {
        return Err(ScanError::TooMany);
    }
    found.documents.sort_by(|a, b| a.rel.cmp(&b.rel));
    found.media.sort_by(|a, b| a.rel.cmp(&b.rel));
    found.skipped.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(found)
}

enum Kind {
    Document,
    Media,
}

/// 一个普通文件归哪一类；判据与逐个选文件时相同。
fn sort_out(path: &Path) -> Result<Kind, SkipReason> {
    let Some(format) = DocFormat::from_path(path) else {
        return match crate::ipc::media_kind(&path.to_string_lossy()) {
            Some(_) => Ok(Kind::Media),
            None => Err(SkipReason::Unsupported),
        };
    };
    if format == DocFormat::Ppt {
        return Err(SkipReason::LegacyPowerPoint);
    }
    if !format.available_here() {
        return Err(SkipReason::NeedsMacos);
    }
    match std::fs::metadata(path) {
        Ok(meta) if meta.len() > luna_docimport::MAX_DOCUMENT_BYTES => Err(SkipReason::TooLarge),
        Ok(_) => Ok(Kind::Document),
        Err(_) => Err(SkipReason::Unreadable),
    }
}

/// 在库里建文件夹用的名字：与导出文件名同一套规则去掉各平台不许用的字符。
fn folder_name(name: &str) -> String {
    use luna_core::filename_template::{render, FilenameContext};
    let safe = render(
        "{name}",
        FilenameContext {
            name,
            date: "",
            time: "",
            format: "",
            content: "",
        },
    );
    if safe.is_empty() {
        "_".to_owned()
    } else {
        safe
    }
}

/// macOS 13 上还在 iCloud 里的文件，盘上只有 `.名字.icloud`；返回访达里看到的名字。
fn not_downloaded(name: &str) -> Option<&str> {
    name.strip_prefix('.')?.strip_suffix(".icloud")
}

/// 隐藏文件，以及系统与 Office 自己留下的文件。
fn is_system_litter(name: &str) -> bool {
    name.starts_with('.')
        || name.starts_with("~$")
        || ["thumbs.db", "desktop.ini", "icon\r"].contains(&name.to_lowercase().as_str())
}

fn is_package(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| PACKAGES.contains(&ext.to_lowercase().as_str()))
}

/// 一份文件的结果。失败原因与任务面板的同一形状（`码: 说明`）。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case", tag = "state", content = "reason")]
pub enum Outcome {
    Pending,
    Imported,
    /// 同一份文件之前导入过。
    Existing,
    Cancelled,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderFile {
    pub path: String,
    #[serde(flatten)]
    pub outcome: Outcome,
}

/// 一次文件夹导入的账。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FolderImport {
    pub id: u32,
    pub name: String,
    /// 落点里那个文件夹（库相对路径）。
    pub folder: String,
    /// 要导入的；下标 = 任务记的第几份。
    pub files: Vec<FolderFile>,
    pub skipped: Vec<ReasonGroupDto>,
    /// 结果已经通知过。
    pub reported: bool,
}

impl FolderImport {
    #[must_use]
    pub fn finished(&self) -> bool {
        !self.files.iter().any(|f| f.outcome == Outcome::Pending)
    }
}

/// 按队列此刻的状态更新账，返回有没有变；`live` = 还在队列里的那些份。
/// 未完成而已经不在队列里 = 用户把它移走了。
pub(crate) fn settle(imports: &mut [FolderImport], live: &HashMap<(u32, usize), Outcome>) -> bool {
    let mut changed = false;
    for import in imports {
        for (index, file) in import.files.iter_mut().enumerate() {
            let now = match live.get(&(import.id, index)) {
                Some(outcome) => outcome,
                None if file.outcome == Outcome::Pending => &Outcome::Cancelled,
                None => continue,
            };
            if file.outcome != *now {
                file.outcome = now.clone();
                changed = true;
            }
        }
        import.reported &= import.finished();
    }
    changed
}

/// 登记一次新的导入，只留最近几次已结束的；返回编号。
pub(crate) fn open(
    imports: &mut Vec<FolderImport>,
    name: String,
    folder: String,
    files: Vec<FolderFile>,
    skipped: Vec<ReasonGroupDto>,
) -> u32 {
    let id = imports.iter().map(|i| i.id).max().unwrap_or(0) + 1;
    imports.push(FolderImport {
        id,
        name,
        folder,
        files,
        skipped,
        reported: false,
    });
    let finished = imports.iter().filter(|i| i.finished()).count();
    let mut extra = finished.saturating_sub(KEPT);
    imports.retain(|import| {
        let drop = extra > 0 && import.finished();
        extra -= usize::from(drop);
        !drop
    });
    id
}

/// 读账；没有或读不出来都从空的开始。
pub(crate) fn load(path: &Path) -> Vec<FolderImport> {
    let Ok(raw) = std::fs::read(path) else {
        return Vec::new();
    };
    serde_json::from_slice(&raw).unwrap_or_else(|error| {
        eprintln!("[folder-import] 账读不出来，从空的开始：{error}");
        Vec::new()
    })
}

pub(crate) fn save(path: &Path, imports: &[FolderImport]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let json = serde_json::to_vec(imports).map_err(std::io::Error::other)?;
    luna_vault::atomic::write_atomic(path, &json).map_err(std::io::Error::other)
}

/// 按原因归在一起的文件。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ReasonGroupDto {
    /// 与任务面板的失败原因同一形状（`码: 说明`）。
    pub reason: String,
    /// 相对于所选文件夹的路径。
    pub files: Vec<String>,
}

/// （文件，原因）按原因归组，原因按第一次出现的先后。
pub(crate) fn by_reason(files: impl IntoIterator<Item = (String, String)>) -> Vec<ReasonGroupDto> {
    let mut groups: Vec<ReasonGroupDto> = Vec::new();
    for (file, reason) in files {
        match groups.iter_mut().find(|group| group.reason == reason) {
            Some(group) => group.files.push(file),
            None => groups.push(ReasonGroupDto {
                reason,
                files: vec![file],
            }),
        }
    }
    groups
}

/// 一次文件夹导入的进度或结果。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct FolderImportDto {
    pub id: u32,
    pub name: String,
    /// 笔记所在的文件夹（库相对路径）。
    pub folder: String,
    /// 还没做完的份数；`0` = 已结束。
    pub pending: u32,
    pub imported: u32,
    /// 之前已导入过、没有重复新建的份数。
    pub existing: u32,
    pub cancelled: u32,
    pub failed: Vec<ReasonGroupDto>,
    pub skipped: Vec<ReasonGroupDto>,
}

impl From<&FolderImport> for FolderImportDto {
    fn from(import: &FolderImport) -> Self {
        let count =
            |outcome: Outcome| import.files.iter().filter(|f| f.outcome == outcome).count() as u32;
        Self {
            id: import.id,
            name: import.name.clone(),
            folder: import.folder.clone(),
            pending: count(Outcome::Pending),
            imported: count(Outcome::Imported),
            existing: count(Outcome::Existing),
            cancelled: count(Outcome::Cancelled),
            failed: by_reason(import.files.iter().filter_map(|f| match &f.outcome {
                Outcome::Failed(reason) => Some((f.path.clone(), reason.clone())),
                _ => None,
            })),
            skipped: import.skipped.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, rel: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "x").unwrap();
    }

    fn placed(files: &[FoundFile]) -> Vec<(&str, &str)> {
        files
            .iter()
            .map(|f| (f.rel.as_str(), f.folder.as_str()))
            .collect()
    }

    #[test]
    fn a_folder_keeps_its_levels_and_lists_what_it_leaves_out() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("合同 2024.06");
        for rel in [
            "说明.md",
            "甲方/报价.PDF",
            "甲方/会议/录音.m4a",
            "甲方/会议/封面.png",
            "甲方/旧版.ppt",
            "乙方: 草稿 /方案.docx",
            "没有后缀",
            "表格.numbers/Index.zip",
            "空的/图.jpg",
            // 系统与 Office 自己留下的，不列。
            ".DS_Store",
            ".git/README.md",
            "甲方/~$报价.docx",
            "Thumbs.db",
            "Icon\r",
            // 还在云盘里：访达里看得见，盘上只有占位。
            "甲方/.补充.pdf.icloud",
        ] {
            put(&root, rel);
        }

        let found = scan(&root, &dir.path().join("库")).unwrap();

        assert_eq!(found.name, "合同 2024.06");
        assert_eq!(
            placed(&found.documents),
            [
                ("乙方: 草稿 /方案.docx", "合同 2024.06/乙方_ 草稿"),
                ("甲方/报价.PDF", "合同 2024.06/甲方"),
                ("说明.md", "合同 2024.06"),
            ]
        );
        assert_eq!(
            placed(&found.media),
            [("甲方/会议/录音.m4a", "合同 2024.06/甲方/会议")]
        );
        assert_eq!(
            found.media[0].path.file_name().unwrap().to_str(),
            Some("录音.m4a")
        );
        use SkipReason::*;
        assert_eq!(
            found.skipped,
            [
                ("没有后缀", Unsupported),
                ("甲方/会议/封面.png", Unsupported),
                ("甲方/旧版.ppt", LegacyPowerPoint),
                ("甲方/补充.pdf", NotDownloaded),
                ("空的/图.jpg", Unsupported),
                ("表格.numbers", Unsupported),
            ]
            .map(|(rel, why)| (rel.to_owned(), why))
        );
    }

    #[test]
    fn a_document_over_the_size_limit_is_left_out_up_front() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["大.pdf", "大.mp4"] {
            std::fs::File::create(dir.path().join(name))
                .unwrap()
                .set_len(luna_docimport::MAX_DOCUMENT_BYTES + 1)
                .unwrap();
        }
        let found = scan(dir.path(), Path::new("/库")).unwrap();
        assert_eq!(
            found.skipped,
            [("大.pdf".to_owned(), SkipReason::TooLarge)],
            "上限只管文档，录像照常转写"
        );
        assert_eq!(found.media.len(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn links_and_unreadable_folders_are_listed_not_followed() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("资料");
        put(&root, "a.md");
        put(&root, "锁着/b.md");
        std::os::unix::fs::symlink(&root, root.join("绕回来")).unwrap();
        let locked = root.join("锁着");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let found = scan(&root, Path::new("/库"));
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

        let found = found.unwrap();
        assert_eq!(placed(&found.documents), [("a.md", "资料")]);
        assert_eq!(
            found.skipped,
            [
                ("绕回来".to_owned(), SkipReason::Link),
                ("锁着".to_owned(), SkipReason::Unreadable),
            ]
        );
    }

    #[test]
    fn the_current_library_is_never_imported_into_itself() {
        let dir = tempfile::tempdir().unwrap();
        let library = dir.path().join("文稿/我的库");
        put(&library, "Notes/a.md");
        put(dir.path(), "文稿/b.md");

        let found = scan(&dir.path().join("文稿"), &library).unwrap();
        assert_eq!(placed(&found.documents), [("b.md", "文稿")]);
        assert_eq!(found.skipped, [("我的库".to_owned(), SkipReason::Library)]);
        for inside in [library.clone(), library.join("Notes")] {
            assert!(matches!(scan(&inside, &library), Err(ScanError::InLibrary)));
        }
    }

    #[test]
    fn a_folder_that_is_too_big_is_refused_whole() {
        let dir = tempfile::tempdir().unwrap();
        for i in 0..MAX_IMPORTS {
            put(dir.path(), &format!("{i}.md"));
        }
        assert_eq!(
            scan(dir.path(), Path::new("/库")).unwrap().documents.len(),
            MAX_IMPORTS
        );
        put(dir.path(), "多一份.md");
        assert!(matches!(
            scan(dir.path(), Path::new("/库")),
            Err(ScanError::TooMany)
        ));

        let photos = tempfile::tempdir().unwrap();
        for i in 0..=MAX_FILES {
            put(photos.path(), &format!("{i}.png"));
        }
        assert!(matches!(
            scan(photos.path(), Path::new("/库")),
            Err(ScanError::TooMany)
        ));
        assert!(matches!(
            scan(&dir.path().join("不存在"), Path::new("/库")),
            Err(ScanError::Unreadable(_))
        ));
    }

    fn file(path: &str, outcome: Outcome) -> FolderFile {
        FolderFile {
            path: path.to_owned(),
            outcome,
        }
    }

    #[test]
    fn the_ledger_follows_the_queue_and_survives_what_leaves_it() {
        let mut imports = Vec::new();
        let id = open(
            &mut imports,
            "资料".into(),
            "Documents/资料".into(),
            vec![
                file("a.pdf", Outcome::Pending),
                file("b.pdf", Outcome::Pending),
                file("c.pdf", Outcome::Pending),
            ],
            Vec::new(),
        );
        let live = |pairs: &[(usize, Outcome)]| -> HashMap<(u32, usize), Outcome> {
            pairs
                .iter()
                .map(|(i, outcome)| ((id, *i), outcome.clone()))
                .collect()
        };
        let failed = Outcome::Failed("DOC_CORRUPT: 打不开".into());

        // 一份失败、一份在排队、一份被移走了。
        assert!(settle(
            &mut imports,
            &live(&[(0, failed.clone()), (1, Outcome::Pending)])
        ));
        assert_eq!(imports[0].files[0].outcome, failed);
        assert_eq!(imports[0].files[2].outcome, Outcome::Cancelled);
        assert!(!imports[0].finished());

        // 失败的那条被清掉，结果留着；最后一份做完就算结束。
        assert!(settle(&mut imports, &live(&[(1, Outcome::Existing)])));
        assert_eq!(imports[0].files[0].outcome, failed);
        assert!(imports[0].finished());
        assert!(!settle(&mut imports, &live(&[(1, Outcome::Existing)])));

        // 通知过之后又重试：重新开始算，结束时再报一次。
        imports[0].reported = true;
        assert!(settle(&mut imports, &live(&[(0, Outcome::Pending)])));
        assert!(!imports[0].finished() && !imports[0].reported);
    }

    #[test]
    fn only_the_latest_finished_imports_are_kept() {
        let mut imports = Vec::new();
        let first = open(
            &mut imports,
            "没做完".into(),
            "a".into(),
            vec![file("a.md", Outcome::Pending)],
            Vec::new(),
        );
        let ids: Vec<u32> = (0..KEPT + 3)
            .map(|_| {
                open(
                    &mut imports,
                    "做完了".into(),
                    "b".into(),
                    vec![file("a.md", Outcome::Imported)],
                    Vec::new(),
                )
            })
            .collect();
        let kept: Vec<u32> = imports.iter().map(|i| i.id).collect();
        assert_eq!(kept[0], first, "没做完的不能丢");
        assert_eq!(kept[1..], ids[ids.len() - KEPT..]);
    }

    #[test]
    fn the_result_counts_every_file_and_groups_reasons() {
        let group = |reason: &str, files: &[&str]| ReasonGroupDto {
            reason: reason.into(),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
        };
        let skipped = vec![group("丙", &["图.png"])];
        let failed = |why: &str| Outcome::Failed(why.into());
        let import = FolderImport {
            id: 7,
            name: "资料".into(),
            folder: "Documents/资料".into(),
            files: vec![
                file("a.md", Outcome::Imported),
                file("b.md", Outcome::Imported),
                file("c.md", Outcome::Existing),
                file("d.md", Outcome::Cancelled),
                file("e.md", Outcome::Pending),
                file("f.pdf", failed("乙")),
                file("g.pdf", failed("甲")),
                file("h.pdf", failed("乙")),
            ],
            skipped: skipped.clone(),
            reported: false,
        };
        assert_eq!(
            FolderImportDto::from(&import),
            FolderImportDto {
                id: 7,
                name: "资料".into(),
                folder: "Documents/资料".into(),
                pending: 1,
                imported: 2,
                existing: 1,
                cancelled: 1,
                failed: vec![group("乙", &["f.pdf", "h.pdf"]), group("甲", &["g.pdf"])],
                skipped,
            }
        );
    }
}
