//! 从系统拖进来的文件（PRD-07-008，笔记库对标轮 W5a）：哪些要先问转成资料笔记还是只存文件，以及
//! 原样复制进某个文件夹。复制规则在 `luna_vault::file_import`；这里只按窗口路由到对应的库、把结果
//! 交给界面、广播变更。

use luna_docimport::DocFormat;

use super::*;

/// 拖进来的文档怎么办（设置 `vault.dropped_documents`）。
#[derive(Debug, Clone, Copy, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DroppedDocuments {
    Ask,
    Convert,
    Copy,
}

/// 拖进来的一批文件。
#[derive(Debug, Clone, Serialize, Type)]
pub struct DropPlanDto {
    /// 能转成资料笔记的文档：先问怎么办。
    pub documents: Vec<String>,
    /// 其余的，照落点原来的规则处理。
    pub rest: Vec<String>,
    /// 不指定落点时文档放进哪个文件夹（库相对路径，可能还没建）。
    pub documents_dir: String,
    pub remembered: DroppedDocuments,
}

/// 转换得了、又不在库里的文档才问：笔记本来就是笔记，库里的文件拖进来是要移动。
fn asks_first(root: &Path, path: &Path) -> bool {
    let convertible = DocFormat::from_path(path).is_some_and(|format| {
        format.available_here() && !matches!(format, DocFormat::Markdown | DocFormat::Ppt)
    });
    convertible
        && path.is_file()
        && !path
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with('.'))
        && !std::fs::canonicalize(path).is_ok_and(|real| real.starts_with(root))
}

fn plan_drop(state: &AppState, paths: Vec<String>) -> Result<DropPlanDto, String> {
    let root = state.with_vault("main", |vault| Ok(vault.root().to_path_buf()))?;
    let (documents, rest) = paths
        .into_iter()
        .partition(|path| asks_first(&root, Path::new(path)));
    let remembered = state.settings_snapshot().get_str("vault.dropped_documents");
    Ok(DropPlanDto {
        documents,
        rest,
        documents_dir: note_type_dir(&state.landing_settings("main"), NoteType::Document),
        remembered: match remembered.as_deref() {
            Some("convert") => DroppedDocuments::Convert,
            Some("copy") => DroppedDocuments::Copy,
            _ => DroppedDocuments::Ask,
        },
    })
}

/// 看从系统拖进来的一批文件哪些要先问；只看，不导入。
///
/// # Errors
/// 没打开库。
#[tauri::command(async)]
#[specta::specta]
pub(crate) fn drop_plan(
    state: tauri::State<'_, AppState>,
    paths: Vec<String>,
) -> Result<DropPlanDto, String> {
    plan_drop(&state, paths)
}

/// 一个文件没被复制进来的理由（界面按它说人话）。
#[derive(Debug, Clone, Copy, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ImportSkipDto {
    NotAFile,
    Hidden,
    InsideVault,
    NotUtf8,
    Failed,
}

impl From<luna_vault::ImportSkip> for ImportSkipDto {
    fn from(skip: luna_vault::ImportSkip) -> Self {
        match skip {
            luna_vault::ImportSkip::NotAFile => Self::NotAFile,
            luna_vault::ImportSkip::Hidden => Self::Hidden,
            luna_vault::ImportSkip::InsideVault => Self::InsideVault,
            luna_vault::ImportSkip::NotUtf8 => Self::NotUtf8,
            luna_vault::ImportSkip::Failed => Self::Failed,
        }
    }
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct ImportSkippedDto {
    /// 文件名（不是绝对路径：界面只说「哪一个」）。
    pub name: String,
    pub reason: ImportSkipDto,
}

#[derive(Debug, Clone, Serialize, Type)]
pub struct ImportReportDto {
    /// 复制进来的文件（库相对路径）。
    pub imported: Vec<String>,
    pub skipped: Vec<ImportSkippedDto>,
}

/// 复制进 `folder`；还没有的（文档文件夹，或当场起的名）先建好。
fn copy_into(
    state: &AppState,
    window_label: &str,
    sources: &[PathBuf],
    folder: String,
) -> Result<luna_vault::ImportReport, String> {
    let there = state.with_vault(window_label, |vault| {
        Ok(vault.root().join(&folder).is_dir())
    })?;
    let folder = if there {
        folder
    } else {
        super::folder_import::checked_destination(state, Some(folder))?.unwrap_or_default()
    };
    state.with_vault(window_label, |vault| {
        if !vault.root().join(&folder).is_dir() {
            vault.create_dir(&folder).map_err(vault_err)?;
        }
        vault.import_files(sources, &folder).map_err(vault_err)
    })
}

/// 把系统拖进来的文件复制进 `folder`（库相对路径，`""` = 库根；还没有就建）。`paths` 是系统给的
/// 绝对路径，原样转发；收不收、叫什么名字全在 Rust 判。
#[tauri::command]
#[specta::specta]
pub(crate) fn import_files_into_folder(
    app: tauri::AppHandle,
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    paths: Vec<String>,
    folder: String,
) -> Result<ImportReportDto, String> {
    let sources: Vec<PathBuf> = paths.into_iter().map(PathBuf::from).collect();
    let report = copy_into(&state, window.label(), &sources, folder)?;
    if !report.imported.is_empty() {
        emit_vault_changes_in_scope(
            &app,
            report.imported.iter().map(|path| (path.clone(), false)),
            VaultChangeScope::for_window(window.label()),
        );
    }
    Ok(ImportReportDto {
        imported: report.imported,
        skipped: report
            .skipped
            .into_iter()
            .map(|(name, reason)| ImportSkippedDto {
                name,
                reason: reason.into(),
            })
            .collect(),
    })
}

#[cfg(test)]
mod tests {
    use super::super::spaces::tests::state_with_spaces;
    use super::*;

    fn file(dir: &Path, name: &str) -> String {
        let path = dir.join(name);
        std::fs::write(&path, "x").unwrap();
        path.to_string_lossy().into_owned()
    }

    #[tokio::test]
    async fn only_documents_that_can_become_notes_are_asked_about() {
        let (dir, state) = state_with_spaces();
        let vault_root = dir.path().join("vault");
        let outside = tempfile::tempdir().unwrap();
        let asked: Vec<String> = ["合同.pdf", "表.csv", "随记.txt"]
            .map(|name| file(outside.path(), name))
            .to_vec();
        let rest: Vec<String> = ["笔记.md", "电话.m4a", "图.png", "旧稿.ppt", ".藏.txt"]
            .map(|name| file(outside.path(), name))
            .into_iter()
            .chain([
                file(&vault_root, "已在库里.pdf"),
                outside
                    .path()
                    .join("没有.pdf")
                    .to_string_lossy()
                    .into_owned(),
            ])
            .collect();
        let paths: Vec<String> = asked.iter().chain(&rest).cloned().collect();

        let plan = plan_drop(&state, paths.clone()).unwrap();
        assert_eq!((plan.documents, plan.rest), (asked, rest));
        assert_eq!(plan.documents_dir, "Documents");
        assert_eq!(plan.remembered, DroppedDocuments::Ask);

        state.switch_space(Some("工作".into())).unwrap();
        state
            .settings
            .lock()
            .unwrap()
            .set("vault.dropped_documents", "copy");
        let plan = plan_drop(&state, paths).unwrap();
        assert_eq!(plan.documents_dir, "工作/Documents");
        assert_eq!(plan.remembered, DroppedDocuments::Copy);
    }

    #[tokio::test]
    async fn copying_makes_the_folder_it_was_told_to_use() {
        let (_dir, state) = state_with_spaces();
        let outside = tempfile::tempdir().unwrap();
        let sources = [PathBuf::from(file(outside.path(), "合同.pdf"))];
        for folder in ["工作/Documents", "工作/Documents", "个人"] {
            copy_into(&state, "main", &sources, folder.into()).unwrap();
        }
        let report = copy_into(&state, "main", &sources, String::new()).unwrap();
        assert_eq!(report.imported, ["合同.pdf"], "库最外层照旧能放");
        let root = state
            .with_vault("main", |vault| Ok(vault.root().to_path_buf()))
            .unwrap();
        for rel in [
            "工作/Documents/合同.pdf",
            "工作/Documents/合同-1.pdf",
            "个人/合同.pdf",
        ] {
            assert!(root.join(rel).is_file(), "{rel}");
        }
        let error = copy_into(&state, "main", &sources, "工作/.藏".into()).unwrap_err();
        assert!(error.starts_with("IMPORT_DESTINATION: "), "{error}");
        assert!(!root.join("工作/.藏").exists());
    }
}
