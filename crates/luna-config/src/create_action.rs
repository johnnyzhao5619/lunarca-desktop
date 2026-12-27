//! 创建动作目录（PRD-07-067/068 / TDD-05 §7.5a）：**唯一动作词表**，顶栏「新建」照这个顺序列出。
//!
//! 纯数据：图标与文案在前端，可用性与修复动作在 `ipc/create_actions.rs`。

/// 全部动作 id，顺序即呈现顺序：两个速记最前（最高频、最低成本），新建笔记居中，资料入口在后；
/// 开始录音是分钟级的持续动作，排最后。
pub const CREATE_ACTION_IDS: &[&str] = &[
    "text_quick_note",
    "voice_quick_note",
    "new_note",
    "import_material",
    "start_recording",
];
