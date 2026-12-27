//! 整个文件夹导入的命令（ADR-164 ⑭）：盘点与账在 [`crate::folder_import`]，这里管落点、
//! 原因的文案与入队。

use std::path::Path;

use luna_vault::NoteType;
use serde::Serialize;
use specta::Type;
use tauri::Manager as _;

use super::backend_copy::{coded_error_args_with, coded_error_with, BackendCopy};
use super::transcribe::{
    chosen_asr_models, emit_processing_queue, media_import_kind, on_blocking_pool,
    start_processing_worker_if_idle, MediaImportOptionDto,
};
use super::{note_type_dir, AppState};
use crate::folder_import::{
    by_reason, scan, FolderImportDto, Found, ReasonGroupDto, ScanError, SkipReason, MAX_FILES,
    MAX_IMPORTS,
};
use crate::processing_queue::ProcTaskKind;

/// 盘点一个文件夹的结果：导入之前给用户看的清单。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Type)]
pub(crate) struct FolderScanDto {
    pub name: String,
    /// 笔记会放进哪个文件夹（库相对路径）。
    pub folder: String,
    /// 可以导入的文档份数。
    pub documents: u32,
    /// 可以转写的音视频（绝对路径），供任务前预估与逐个改参数。
    pub media: Vec<String>,
    pub skipped: Vec<ReasonGroupDto>,
}

/// 盘点结果，原因已经配好文案。
struct FolderPlan {
    found: Found,
    /// 落点里那个文件夹。
    folder: String,
    skipped: Vec<ReasonGroupDto>,
}

/// 用户指定的落点：库里的文件夹，或当场起名的新文件夹（这里不建，第一份文件落下时才有）。
/// 没指定原样交回。
///
/// # Errors
/// 名字不能用，或那里已经有一个同名文件。
pub(crate) fn checked_destination(
    state: &AppState,
    into: Option<String>,
) -> Result<Option<String>, String> {
    let Some(into) = into else {
        return Ok(None);
    };
    let folder = match luna_sync_core::naming::check_vault_path(&into) {
        Ok(()) => state.with_vault("main", |vault| Ok(folder_on_disk(vault.root(), into)))?,
        Err(_) => None,
    };
    folder
        .map(Some)
        .ok_or_else(|| coded_error_with(state.copy(), "IMPORT_DESTINATION", "import-destination"))
}

/// 已有的文件夹按磁盘上的名字写：打成 `sales` 而库里是 `Sales` 时，索引里不能出现两种写法。
/// 还没有的原样交回；`None` = 那里是个文件。
fn folder_on_disk(root: &Path, folder: String) -> Option<String> {
    let path = root.join(&folder);
    if !path.exists() {
        return Some(folder);
    }
    if !path.is_dir() {
        return None;
    }
    let real = std::fs::canonicalize(&path).ok().and_then(|path| {
        let rel = path.strip_prefix(std::fs::canonicalize(root).ok()?).ok()?;
        Some(rel.to_str()?.replace('\\', "/"))
    });
    // 文件夹是指到库外的链接时没有库内的真名，照原样用。
    Some(real.filter(|rel| !rel.is_empty()).unwrap_or(folder))
}

/// 没指定落点时放进文档文件夹（选了当前空间就是空间里的）。
fn material_dir(state: &AppState, into: Option<String>) -> Result<String, String> {
    Ok(checked_destination(state, into)?
        .unwrap_or_else(|| note_type_dir(&state.landing_settings("main"), NoteType::Document)))
}

/// 盘点 `path`。`asr_ready` 只在里面有音视频时才问：转写此刻做不了就把它们列为跳过。
fn plan(
    state: &AppState,
    path: &Path,
    into: Option<String>,
    asr_ready: impl FnOnce() -> Result<(), String>,
) -> Result<FolderPlan, String> {
    let base = material_dir(state, into)?;
    let library = state.with_vault("main", |vault| Ok(vault.root().to_path_buf()))?;
    let mut found = scan(path, &library).map_err(|error| scan_error(state.copy(), &error))?;
    let mut skipped: Vec<(String, String)> = found
        .skipped
        .iter()
        .map(|(rel, reason)| (rel.clone(), skip_text(state.copy(), *reason)))
        .collect();
    if !found.media.is_empty() {
        if let Err(reason) = asr_ready() {
            skipped.extend(found.media.drain(..).map(|file| (file.rel, reason.clone())));
        }
    }
    Ok(FolderPlan {
        folder: format!("{base}/{}", found.name),
        found,
        skipped: by_reason(skipped),
    })
}

impl FolderPlan {
    fn dto(self) -> FolderScanDto {
        FolderScanDto {
            name: self.found.name,
            folder: self.folder,
            documents: self.found.documents.len() as u32,
            media: self
                .found
                .media
                .iter()
                .map(|file| file.path.to_string_lossy().into_owned())
                .collect(),
            skipped: self.skipped,
        }
    }

    /// 文档在前、音视频在后；`None` = 没有一份可以导入。
    fn enqueue(
        self,
        state: &AppState,
        options: &[MediaImportOptionDto],
        asr_models: &[String],
    ) -> Option<FolderImportDto> {
        let Found {
            name,
            documents,
            media,
            ..
        } = self.found;
        // `folder` 的末段就是所选文件夹名，`FoundFile::folder` 也从它起头。
        let base = self
            .folder
            .strip_suffix(&name)
            .unwrap_or_default()
            .to_owned();
        let documents = documents.into_iter().map(|file| {
            let kind = ProcTaskKind::ImportDocument {
                path: file.path,
                folder: Some(format!("{base}{}", file.folder)),
                link_from: None,
            };
            (kind, file.rel)
        });
        let media = media.into_iter().map(|file| {
            let folder = Some(format!("{base}{}", file.folder));
            let kind = media_import_kind(options, asr_models, file.path, folder, None);
            (kind, file.rel)
        });
        let tasks: Vec<_> = documents.chain(media).collect();
        if tasks.is_empty() {
            return None;
        }
        Some(
            state
                .processing
                .enqueue_folder(name, self.folder, tasks, self.skipped),
        )
    }
}

fn scan_error(copy: BackendCopy<'_>, error: &ScanError) -> String {
    match error {
        ScanError::InLibrary => {
            coded_error_with(copy, "FOLDER_IN_LIBRARY", "folder-import-in-library")
        }
        ScanError::TooMany => coded_error_args_with(
            copy,
            "FOLDER_TOO_MANY",
            "folder-import-too-many",
            &[
                ("imports", MAX_IMPORTS.to_string()),
                ("files", MAX_FILES.to_string()),
            ],
        ),
        ScanError::Unreadable(error) => {
            eprintln!("[folder-import] 读文件夹失败：{:?}", error.kind());
            coded_error_with(copy, "FOLDER_UNREADABLE", "folder-import-unreadable")
        }
    }
}

/// 跳过的原因；与单个文件导入失败时说的是同一句话。
fn skip_text(copy: BackendCopy<'_>, reason: SkipReason) -> String {
    let (code, key) = match reason {
        SkipReason::Unsupported => ("DOC_UNSUPPORTED", "folder-import-unsupported"),
        SkipReason::LegacyPowerPoint => ("DOC_LEGACY_PPT", "doc-import-legacy-ppt"),
        SkipReason::NeedsMacos => ("DOC_NEEDS_MACOS", "doc-import-needs-macos"),
        SkipReason::TooLarge => ("DOC_TOO_LARGE", "doc-import-too-large"),
        SkipReason::NotDownloaded => ("DOC_NOT_DOWNLOADED", "folder-import-not-downloaded"),
        SkipReason::Link => ("FOLDER_LINK", "folder-import-link"),
        SkipReason::Unreadable => ("DOC_READ_FAILED", "doc-import-read-failed"),
        SkipReason::Library => ("FOLDER_LIBRARY", "folder-import-library"),
    };
    coded_error_with(copy, code, key)
}

/// 盘点一个文件夹：几份文档、哪些音视频、哪些会跳过和原因。只看，不导入。
/// `into` = 放进库里哪个文件夹，可以是还没建的（`None` = 文档文件夹）。
///
/// # Errors
/// 没打开库、落点的名字不能用、文件夹读不了、文件太多，或选的就是当前笔记库里的文件夹。
#[tauri::command]
#[specta::specta]
pub(crate) async fn scan_import_folder(
    app: tauri::AppHandle,
    path: String,
    into: Option<String>,
) -> Result<FolderScanDto, String> {
    on_blocking_pool(app, move |app, state| {
        let plan = plan(state, Path::new(&path), into, || {
            state.check_batch_asr_ready(app)
        })?;
        Ok(plan.dto())
    })
    .await
}

/// 导入一个文件夹：保留层级，逐份排进处理队列。`options` 是音视频逐个的参数。
///
/// # Errors
/// 同 [`scan_import_folder`]；里面没有一份可以导入时也返回错误。
#[tauri::command]
#[specta::specta]
pub(crate) async fn import_folder(
    app: tauri::AppHandle,
    path: String,
    into: Option<String>,
    options: Vec<MediaImportOptionDto>,
) -> Result<FolderImportDto, String> {
    on_blocking_pool(app, move |app, state| {
        let plan = plan(state, Path::new(&path), into, || {
            state.check_batch_asr_ready(app)
        })?;
        let import = plan
            .enqueue(state, &options, &chosen_asr_models(app, state, &options))
            .ok_or_else(|| {
                coded_error_with(state.copy(), "FOLDER_NOTHING", "folder-import-nothing")
            })?;
        emit_processing_queue(app);
        start_processing_worker_if_idle(app);
        Ok(import)
    })
    .await
}

/// 每次文件夹导入的进度或结果，最近的在前；队列有变化时重新取。
#[tauri::command]
#[specta::specta]
pub(crate) fn folder_imports(state: tauri::State<'_, AppState>) -> Vec<FolderImportDto> {
    state.processing.folder_imports()
}

/// 停下一次文件夹导入：还没做的不做了，正在做的那份取消；已导入的留着。
#[tauri::command]
#[specta::specta]
pub(crate) fn cancel_folder_import(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: u32,
) {
    if state.processing.cancel_folder_import(id) {
        emit_processing_queue(&app);
    }
}

/// 刚结束的文件夹导入各发一条通知，只报份数。
pub(super) fn notify_finished(app: &tauri::AppHandle, ended: &[FolderImportDto]) {
    if let Some(center) = app.try_state::<crate::notifications::NotificationCenter>() {
        for import in ended {
            center.publish(finished_event(import), app);
        }
    }
}

fn finished_event(import: &FolderImportDto) -> crate::notifications::NotificationEvent {
    use crate::notifications::{
        NotificationEvent, NotificationKind, NotificationTarget, PrivatePayload,
    };
    let files = |groups: &[ReasonGroupDto]| {
        groups
            .iter()
            .map(|group| group.files.len())
            .sum::<usize>()
            .to_string()
    };
    NotificationEvent::completion(
        NotificationKind::BackgroundDone,
        NotificationTarget::Queue,
        PrivatePayload::new(String::new()),
    )
    .in_context("folder_import")
    .with_param("imported", import.imported.to_string())
    .with_param("existing", import.existing.to_string())
    .with_param("failed", files(&import.failed))
    .with_param("skipped", files(&import.skipped))
}

#[cfg(test)]
mod tests {
    use super::super::spaces::tests::state_with_spaces;
    use super::*;

    fn folder_with(files: &[&str]) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        for rel in files {
            let path = dir.path().join("资料").join(rel);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "x").unwrap();
        }
        dir
    }

    fn into(folder: &str) -> Option<String> {
        Some(folder.to_owned())
    }

    #[tokio::test]
    async fn a_folder_lands_in_the_documents_folder_or_where_the_user_says() {
        let (_dir, state) = state_with_spaces();
        let source = folder_with(&["a.md", "子/b.pdf"]);
        let scan = |into| {
            plan(&state, &source.path().join("资料"), into, || Ok(())).map(|plan| plan.dto().folder)
        };
        assert_eq!(scan(None).unwrap(), "Documents/资料");
        state.switch_space(Some("工作".into())).unwrap();
        assert_eq!(scan(None).unwrap(), "工作/Documents/资料");
        assert_eq!(scan(into("个人/子")).unwrap(), "个人/子/资料");
        // 当场起名的新文件夹：先不建，第一份文件落下时才有。
        assert_eq!(scan(into("个人/新的")).unwrap(), "个人/新的/资料");
        let root = state
            .with_vault("main", |vault| Ok(vault.root().to_path_buf()))
            .unwrap();
        assert!(!root.join("个人/新的").exists());
        // 打的名字和已有文件夹只差大小写：用已有的那个，索引里不能出现两种写法。
        std::fs::create_dir(root.join("个人/Sales")).unwrap();
        if root.join("个人/sales").is_dir() {
            assert_eq!(scan(into("个人/sales")).unwrap(), "个人/Sales/资料");
        }

        for wrong in [
            "",
            "../外面",
            ".luna",
            "个人/.藏",
            "工作/甲.md",
            "/个人",
            "个人/a\\b",
        ] {
            let error = scan(into(wrong)).unwrap_err();
            assert!(
                error.starts_with("IMPORT_DESTINATION: "),
                "{wrong} → {error}"
            );
        }
    }

    #[tokio::test]
    async fn every_file_becomes_a_task_in_its_own_folder() {
        let (_dir, state) = state_with_spaces();
        let source = folder_with(&["子/录音.m4a", "会议.mp4", "子/b.pdf", "a.md", "图.png"]);
        let root = source.path().join("资料");
        let options = [MediaImportOptionDto {
            path: root.join("会议.mp4").to_string_lossy().into_owned(),
            lang: "ja".into(),
            translate_to: Some("zh".into()),
            asr_model: None,
        }];
        let plan = plan(&state, &root, into("个人"), || Ok(())).unwrap();
        let import = plan.enqueue(&state, &options, &[]).unwrap();
        assert_eq!((import.pending, import.folder.as_str()), (4, "个人/资料"));
        assert_eq!(import.skipped[0].files, ["图.png"]);

        let rows = state.processing.snapshot();
        let placed: Vec<(String, String)> = rows
            .iter()
            .map(|row| {
                let folder = state.processing.folder_of(row.id.parse().unwrap());
                (row.label.clone(), folder.unwrap())
            })
            .collect();
        assert_eq!(
            placed,
            [
                ("a.md", "个人/资料"),
                ("b.pdf", "个人/资料/子"),
                ("会议.mp4", "个人/资料"),
                ("录音.m4a", "个人/资料/子"),
            ]
            .map(|(label, folder)| (label.to_owned(), folder.to_owned())),
            "文档在前，音视频在后"
        );
        let facts = crate::processing_queue::HoldFacts::default();
        assert!(state.processing.try_claim_worker());
        let kinds: Vec<ProcTaskKind> = std::iter::from_fn(|| {
            let (id, kind, _) = state.processing.next_or_release(&facts)?;
            state
                .processing
                .set_status(id, crate::processing_queue::ProcStatus::Cancelled);
            Some(kind)
        })
        .collect();
        assert!(matches!(
            &kinds[2],
            ProcTaskKind::Import { lang: Some(lang), translate_to: Some(to), .. }
                if lang == "ja" && to == "zh"
        ));
        assert!(matches!(&kinds[3], ProcTaskKind::Import { lang: None, .. }));
    }

    #[tokio::test]
    async fn media_waits_for_no_one_when_transcription_is_unavailable() {
        let (_dir, state) = state_with_spaces();
        let source = folder_with(&["a.md", "录音.m4a"]);
        let missing = || Err("MODEL_MISSING: 没有转写模型".to_owned());
        let root = source.path().join("资料");
        let scan = plan(&state, &root, None, missing).unwrap().dto();
        assert_eq!((scan.documents, scan.media.len()), (1, 0));
        assert_eq!(
            scan.skipped,
            [ReasonGroupDto {
                reason: "MODEL_MISSING: 没有转写模型".into(),
                files: vec!["录音.m4a".into()],
            }]
        );

        std::fs::remove_file(root.join("a.md")).unwrap();
        let empty = plan(&state, &root, None, missing).unwrap();
        assert!(empty.enqueue(&state, &[], &[]).is_none());
        assert!(state.processing.folder_imports().is_empty(), "不留空账");
    }

    /// 账要的三处接线都在要 `AppHandle` 的函数里，用例跑不到，只能看源码。
    #[test]
    fn the_queue_worker_reports_to_the_ledger() {
        let documents = include_str!("doc_import.rs");
        assert_eq!(documents.matches("return Ok(Some(existing));").count(), 2);
        assert_eq!(
            documents
                .matches(".mark_already_imported(task_id);")
                .count(),
            2
        );
        assert!(include_str!("transcribe.rs")
            .split("fn emit_processing_queue(")
            .nth(1)
            .and_then(|body| body.split("\n}\n").next())
            .is_some_and(|body| body.contains("take_finished_folder_imports()")
                && body.contains("notify_finished(")));
        assert!(include_str!("processing.rs").contains("if completed && !in_folder_import {"));
    }

    #[test]
    fn every_reason_reads_in_both_languages() {
        for language in ["zh-CN", "en-US"] {
            let i18n = crate::i18n::BackendI18n::new(language);
            use SkipReason::*;
            for reason in [
                Unsupported,
                LegacyPowerPoint,
                NeedsMacos,
                TooLarge,
                NotDownloaded,
                Link,
                Unreadable,
                Library,
            ] {
                let text = skip_text(Some(&i18n), reason);
                let (_, said) = text.split_once(": ").unwrap();
                assert!(!said.is_empty(), "{language} {reason:?}");
            }
            let too_many =
                scan_error(Some(&i18n), &ScanError::TooMany).replace(['\u{2068}', '\u{2069}'], "");
            assert!(
                too_many.contains("1000") && too_many.contains("5000"),
                "{too_many}"
            );
        }
    }

    #[test]
    fn the_notification_only_carries_counts() {
        let group = |files: &[&str]| ReasonGroupDto {
            reason: "X: y".into(),
            files: files.iter().map(|f| (*f).to_owned()).collect(),
        };
        let event = finished_event(&FolderImportDto {
            id: 1,
            name: "客户合同".into(),
            folder: "Documents/客户合同".into(),
            pending: 0,
            imported: 5,
            existing: 1,
            cancelled: 0,
            failed: vec![group(&["a.pdf"])],
            skipped: vec![group(&["b.png", "c.png"]), group(&["d.ppt"])],
        });
        let dto = crate::notifications::NotificationEventDto::from(event);
        for (key, value) in [
            ("context", "folder_import"),
            ("imported", "5"),
            ("existing", "1"),
            ("failed", "1"),
            ("skipped", "3"),
        ] {
            assert_eq!(dto.params[key], value);
        }
        assert!(!serde_json::to_string(&dto).unwrap().contains("客户合同"));

        for copy in [
            include_str!("../../../apps/desktop/src/i18n/locales/zh-CN/notifications.json"),
            include_str!("../../../apps/desktop/src/i18n/locales/en-US/notifications.json"),
        ] {
            let copy: serde_json::Value = serde_json::from_str(copy).unwrap();
            let copy = &copy["background_done"];
            assert!(copy["title_folder_import"].is_string());
            let body = copy["body_folder_import"].as_str().unwrap_or_default();
            for count in ["imported", "existing", "failed", "skipped"] {
                assert!(
                    body.contains(&format!("{{{{{count}}}}}")),
                    "{count}: {body}"
                );
            }
        }
    }
}
