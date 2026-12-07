//! 常用句（PRD-22-064，TDD-18 §6.8）的命令边界：增删改排序按账户存本机（`voice_clone::phrases`），
//! 「填入」交给会议分身编排（只在当前槽空着时生效，不出声）。

use super::*;

use crate::voice_clone::phrases::{self, Phrase, PhraseError};
use crate::voice_clone::twin_runtime::{disclosure_phrase, TwinController, TwinSnapshot};

fn phrase_error(app: &tauri::AppHandle, err: PhraseError) -> String {
    match err {
        PhraseError::Invalid => coded_error(
            app,
            "VOICE_CLONE_PHRASE_INVALID",
            "voice-clone-phrase-invalid",
        ),
        PhraseError::Full => {
            coded_error(app, "VOICE_CLONE_PHRASES_FULL", "voice-clone-phrases-full")
        }
        PhraseError::Missing => coded_error(
            app,
            "VOICE_CLONE_PHRASE_MISSING",
            "voice-clone-phrase-missing",
        ),
    }
}

fn local_state_error(app: &tauri::AppHandle) -> String {
    coded_error(
        app,
        "VOICE_CLONE_LOCAL_STATE_FAILED",
        "voice-clone-local-state-failed",
    )
}

/// 读本账户的常用句（第一次读时预置披露句）。未登录没有账户目录：空列表。
fn load(app: &tauri::AppHandle) -> Result<Option<(std::path::PathBuf, Vec<Phrase>)>, String> {
    let Some(dir) = crate::voice_clone::speak_io::account_dir(app) else {
        return Ok(None);
    };
    let list =
        phrases::load_or_init(&dir, &disclosure_phrase(app)).map_err(|_| local_state_error(app))?;
    Ok(Some((dir, list)))
}

/// 改一次并写回，回改后的列表。
fn change(
    app: &tauri::AppHandle,
    edit: impl FnOnce(&mut Vec<Phrase>) -> Result<(), PhraseError>,
) -> Result<Vec<Phrase>, String> {
    let Some((dir, mut list)) = load(app)? else {
        return Err(local_state_error(app));
    };
    edit(&mut list).map_err(|err| phrase_error(app, err))?;
    phrases::save(&dir, &list).map_err(|_| local_state_error(app))?;
    Ok(list)
}

/// 本账户的常用句。
///
/// # Errors
/// 应用未生效；第一次初始化写不下（`VOICE_CLONE_LOCAL_STATE_FAILED`）。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_phrases_list(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<Phrase>, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    Ok(load(&app)?.map(|(_, list)| list).unwrap_or_default())
}

/// 加一条（末尾）。
///
/// # Errors
/// 应用未生效；正文为空或过长、已满 30 条；写入失败。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_phrases_add(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    text: String,
) -> Result<Vec<Phrase>, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    change(&app, |list| phrases::add(list, &text))
}

/// 改一条。
///
/// # Errors
/// 应用未生效；正文为空或过长、这一条已删；写入失败。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_phrases_update(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
    text: String,
) -> Result<Vec<Phrase>, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    change(&app, |list| phrases::update(list, &id, &text))
}

/// 删一条（已删即成功）。
///
/// # Errors
/// 应用未生效；写入失败。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_phrases_remove(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<Vec<Phrase>, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    change(&app, |list| {
        phrases::remove(list, &id);
        Ok(())
    })
}

/// 把一条挪到 `to`（越界即放到末尾）。
///
/// # Errors
/// 应用未生效；这一条已删；写入失败。
#[tauri::command]
#[specta::specta]
pub(crate) fn voice_clone_phrases_move(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
    to: u32,
) -> Result<Vec<Phrase>, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    let to = usize::try_from(to).unwrap_or(usize::MAX);
    change(&app, |list| phrases::move_to(list, &id, to))
}

/// 把一条填进当前槽（只在本场中、当前槽空着时生效；不出声，点「说出」才说）。离开主线程等编排
/// 线程回话（理由同 `ipc/voice_clone_twin.rs`）。
///
/// # Errors
/// 应用未生效；这一条已删；编排未装配。
#[tauri::command]
#[specta::specta]
pub(crate) async fn voice_clone_phrases_fill(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<TwinSnapshot, String> {
    require_app(&app, &state, crate::voice_clone::APP_ID)?;
    let text = load(&app)?
        .and_then(|(_, list)| list.into_iter().find(|p| p.id == id))
        .map(|p| p.text)
        .ok_or_else(|| phrase_error(&app, PhraseError::Missing))?;
    if app.try_state::<TwinController>().is_none() {
        return Err("voice clone twin is not assembled".to_owned());
    }
    let app = app.clone();
    tauri::async_runtime::spawn_blocking(move || app.state::<TwinController>().fill(&app, text))
        .await
        .map_err(|e| e.to_string())
}
