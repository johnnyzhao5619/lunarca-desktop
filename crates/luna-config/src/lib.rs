//! `luna-config` — 配置与设置注册表（单一来源）+ 本机密钥保险箱。
//!
//! 事实源：TDD-05 §7（设置注册表 / 分层 / 迁移 / 导入导出）、TDD-12 §2（钥匙串里只有一条主密钥，
//! 其余密钥逐条加密落盘）。
//! Phase 2 落地：[`registry`] 注册表 + [`Settings`] TOML 持久化（带 `schema_version`）+
//! [`SecretVault`] 保险箱。完整的 Vault 级存储 / 导入导出 / CI 一致性校验为后续增量。
// 唯一的例外是 `handoff` 取代码签名要求的两个系统调用，逐处写明 SAFETY。
#![deny(unsafe_code)]

pub mod app_lock;
pub mod apps;
pub mod create_action;
pub mod creator_board;
pub mod handoff;
pub mod identity;
pub mod layout;
pub mod registry;
mod retired;
pub mod settings;
pub mod shortcut;
pub mod value;
pub mod vault;
pub mod workspace_space;

pub use create_action::CREATE_ACTION_IDS;
pub use handoff::{Handoff, HandoffError};
pub use layout::{
    is_app_state, is_internal, setting_section, setting_surface, SettingPage, SettingPlace,
    SettingSurface, IN_PLACE, LAYOUT, SETTINGS_PAGES,
};
pub use registry::{
    normalize, spec, validate, ModelSlot, NumberStyle, PathKind, Rejection, SelectStyle,
    SettingControl, SettingDefault, SettingScope, SettingSpec, SettingUnit, ShortcutScope,
    TextFormat, CURRENT_SCHEMA_VERSION, SETTINGS, TRANSCRIBE_LANG_HINTS, TRANSLATE_TARGET_LANGS,
};
pub use retired::{
    has_retired_keys, keep_semantic_local, take_permanent_delete, vault_tags_turned_off,
    RETIRED_KEYS,
};
pub use settings::{
    parse_export_toml, AutoOrganize, ConfigError, DroppedValue, LoadOutcome, Settings,
    SettingsImport, DEVICE_CONFIG_FILENAME, EXPORT_APP_TAG,
};
pub use value::SettingValue;
pub use vault::{
    KeyringBackend, KeyringCall, MemoryKeyring, SecretError, SecretVault, SystemKeyring,
    VaultError, MASTER_KEY_ACCOUNT, MASTER_KEY_SERVICE, VAULT_FILE,
};
