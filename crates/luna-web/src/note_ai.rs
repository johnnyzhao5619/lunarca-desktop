//! 网页版的笔记 AI 核心动作（TDD-17 §5.8）：只走云端（`POST /inference/v1/jobs`），请求体由
//! `luna_core::note_ai` 组装——与桌面悬浮菜单同一份代码，夹具 `luna-core/tests/fixtures/note-ai-v1.json`
//! 钉住两端逐字节一致。

use luna_core::note_ai::{cloud_request, NoteAiInput};
use wasm_bindgen::prelude::*;

use crate::code;

/// 输入 JSON（`NoteAiInput`：动作、作用域、正文、指令、前后文、子菜单选择、偏好、短任务上限）→
/// `{ body, landing, truncated }`：`body` 是原样 POST 的请求体字符串。
///
/// # Errors
/// `invalid_input`（JSON 形状不对）/ `empty_instruction`（自定义指令为空）。
#[wasm_bindgen]
pub fn note_ai_request(input_json: &str) -> Result<String, JsError> {
    let input: NoteAiInput = serde_json::from_str(input_json).map_err(|_| code("invalid_input"))?;
    let request =
        cloud_request(luna_core::prompt::registry(), input).map_err(|e| code(e.code()))?;
    serde_json::to_string(&request).map_err(|_| code("invalid_input"))
}

/// 这篇笔记标了「只在本机处理」吗（ADR-042 ①）：标了的网页版不给 AI 动作。与桌面同一条规则
/// （`luna_sync_core::luna_fields::content_local_only`）。
#[wasm_bindgen]
#[must_use]
pub fn note_local_only(content: &str) -> bool {
    luna_sync_core::luna_fields::content_local_only(content)
}
