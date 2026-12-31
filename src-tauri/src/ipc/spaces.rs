//! 库内空间（PRD-06-066、ADR-195）：名单与当前空间的接口，以及「新内容存进哪个空间」。
//!
//! 名单与归属判定在 `luna_vault::spaces`；当前空间是这台设备的选择（ADR-140 ①）。落点只有一种
//! 算法：把各类型目录改到空间文件夹下（[`settings_in_space`]），取目录的函数照旧。

use super::*;
use crate::device_state::DeviceStateKind;

/// 名单文件的库内路径（与前端认出这次变更的常量同一契约）。
const SPACES_REL: &str = ".luna/spaces.json";

/// 不随当前空间改的目录：对话与「关于我」全库一份，模板不是内容；主题页、地图与人物页跟着自己的空间走
/// （[`knowledge_dir_in`]）。
const SHARED_DIRS: &[&str] = &[
    "vault.chats_dir",
    "vault.knowledge_dir",
    "vault.templates_dir",
];

/// 空间名单与当前空间。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub struct VaultSpacesDto {
    pub spaces: Vec<String>,
    /// 其中只照资料答的那几个（ADR-199）。
    pub strict: Vec<String>,
    /// 新内容存进哪个空间；`null` = 不分空间（存进库顶层的类型文件夹）。
    pub current: Option<String>,
    /// 空库、没有空间、也没关掉过：空白标签上问一句用来放什么。
    pub ask_purpose: bool,
}

/// 各类型目录改到 `space` 下的设置快照：只拿来取落点，不存盘。
fn settings_in_space(mut settings: Settings, spaces: &[String], space: &str) -> Settings {
    for (key, dir) in type_dirs(&settings) {
        if SHARED_DIRS.contains(&key) {
            continue;
        }
        settings.set(key, dir_in_space(spaces, &dir, space));
    }
    settings
}

/// 类型目录自己已在某个空间里（用户把它拖了进去）时去掉那一级，不叠出 `个人/工作/Notes`。
fn dir_outside_spaces<'a>(spaces: &[String], dir: &'a str) -> &'a str {
    match luna_vault::space_of(spaces, dir) {
        Some(_) => dir.split_once('/').map_or("", |(_, rest)| rest),
        None => dir,
    }
}

fn dir_in_space(spaces: &[String], dir: &str, space: &str) -> String {
    match dir_outside_spaces(spaces, dir) {
        "" => space.to_owned(),
        own => format!("{space}/{own}"),
    }
}

/// `space` 的主题页、知识地图与人物页放在哪个文件夹；`None` = 不在任何空间的那一份（ADR-195 ⑧）。
pub(crate) fn knowledge_dir_in(
    settings: &Settings,
    spaces: &[String],
    space: Option<&str>,
) -> String {
    let dir = knowledge_product_dir(settings);
    match space {
        Some(space) => dir_in_space(spaces, &dir, space),
        None => match dir_outside_spaces(spaces, &dir) {
            "" => "Knowledge".to_owned(),
            own => own.to_owned(),
        },
    }
}

/// 按类型存放内容的目录设置与此刻的取值（非法值已回退默认）。
fn type_dirs(settings: &Settings) -> Vec<(&'static str, String)> {
    luna_config::SETTINGS
        .iter()
        .filter(|spec| spec.key.starts_with("vault.") && spec.key.ends_with("_dir"))
        .filter_map(|spec| match spec.default {
            luna_config::SettingDefault::Str(fallback) => Some((
                spec.key,
                safe_vault_relative_dir(settings, spec.key, fallback),
            )),
            _ => None,
        })
        .collect()
}

/// 主库此刻的空间名单与当前空间。
pub(crate) type SpacesNow = (Vec<String>, Option<String>);

/// 这几篇都在的那个空间；不在同一个、或有一篇不在任何空间时 `None`。
fn shared_space<'a>(spaces: &'a [String], notes: &[impl AsRef<str>]) -> Option<&'a str> {
    let mut homes = notes
        .iter()
        .map(|rel| luna_vault::space_of(spaces, rel.as_ref()));
    let first = homes.next()??;
    homes.all(|home| home == Some(first)).then_some(first)
}

impl AppState {
    /// 库没打开或名单读不了时都是空的。会锁库。
    pub(crate) fn spaces_now(&self) -> SpacesNow {
        let read = || {
            let guard = self.vault.lock().ok()?;
            let vault = guard.as_ref()?;
            Some((vault.id(), vault.spaces().ok()?))
        };
        let Some((id, spaces)) = read() else {
            return SpacesNow::default();
        };
        let current = self
            .device_state
            .read::<Option<String>>(id, DeviceStateKind::Space)
            .flatten()
            .and_then(|space| luna_vault::space_of(&spaces, &space).map(str::to_owned));
        (spaces, current)
    }

    /// 只照资料答的空间。名单读不了时当作全是：宁可少答，不能不声不响放宽。会锁库。
    pub(crate) fn strict_spaces(&self) -> Vec<String> {
        self.with_vault("main", |vault| {
            Ok(vault
                .strict_spaces()
                .unwrap_or_else(|_| vault.spaces().unwrap_or_default()))
        })
        .unwrap_or_default()
    }

    /// 主库此刻的当前空间；没选、或它已不是空间，都是 `None`。会锁库。
    pub(crate) fn current_space(&self) -> Option<String> {
        self.spaces_now().1
    }

    /// 给这几篇找参考时在哪个空间里找：它们所在的那个，不在同一个空间就用当前空间（ADR-195 ⑦）。会锁库。
    pub(crate) fn reference_space(&self, notes: &[&str]) -> Option<String> {
        let (spaces, current) = self.spaces_now();
        shared_space(&spaces, notes).map(str::to_owned).or(current)
    }

    /// 用户此刻新建的内容用的设置。副库窗口没有当前空间。会锁库。
    pub(crate) fn landing_settings(&self, window_label: &str) -> Settings {
        if Self::is_secondary_window(window_label) {
            return self.settings_snapshot();
        }
        self.landing_settings_in(self.current_space().as_deref())
    }

    /// 动作开始时记下的空间（语音速记）；它已不是空间就落库顶层。会锁库。
    pub(crate) fn landing_settings_in(&self, space: Option<&str>) -> Settings {
        let settings = self.settings_snapshot();
        let Some(space) = space else {
            return settings;
        };
        let spaces = self
            .vault
            .lock()
            .ok()
            .and_then(|guard| guard.as_ref()?.spaces().ok())
            .unwrap_or_default();
        if spaces.iter().any(|existing| existing == space) {
            settings_in_space(settings, &spaces, space)
        } else {
            settings
        }
    }

    /// 由已有笔记生成的内容：来源都在同一个空间就进那个空间，否则落库顶层。
    pub(crate) fn landing_settings_for(
        &self,
        vault: &Vault,
        sources: &[impl AsRef<str>],
    ) -> Settings {
        let settings = self.settings_snapshot();
        let spaces = vault.spaces().unwrap_or_default();
        match shared_space(&spaces, sources) {
            Some(space) => settings_in_space(settings, &spaces, space),
            None => settings,
        }
    }

    /// 进队列的任务要写死的目标文件夹；没有当前空间时 `None`，执行时照旧读设置。会锁库。
    pub(crate) fn current_space_dir(&self, note_type: NoteType) -> Option<String> {
        let space = self.current_space()?;
        Some(note_type_dir(
            &self.landing_settings_in(Some(&space)),
            note_type,
        ))
    }

    /// 这一类内容在其他空间里的文件夹（可能还没建）；没分空间、或全库共用一份的类型为空。会锁库。
    fn type_dirs_elsewhere(&self, note_type: NoteType) -> Vec<String> {
        let (spaces, current) = self.spaces_now();
        let here = note_type_dir(&self.landing_settings_in(current.as_deref()), note_type);
        let settings = self.settings_snapshot();
        spaces
            .iter()
            .map(|space| {
                note_type_dir(
                    &settings_in_space(settings.clone(), &spaces, space),
                    note_type,
                )
            })
            .filter(|dir| *dir != here)
            .collect()
    }

    fn spaces_dto(&self, window_label: &str) -> Result<VaultSpacesDto, String> {
        let main = !Self::is_secondary_window(window_label);
        let (spaces, strict, ask_purpose) = self.with_vault(window_label, |vault| {
            let spaces = vault.spaces().map_err(vault_err)?;
            let told_not_to = || {
                self.device_state
                    .read(vault.id(), DeviceStateKind::PurposeAsked)
                    .unwrap_or(false)
            };
            let ask = main && spaces.is_empty() && !told_not_to() && vault.has_no_files();
            let strict = vault.strict_spaces().map_err(vault_err)?;
            Ok((spaces, strict, ask))
        })?;
        let current = main.then(|| self.current_space()).flatten();
        Ok(VaultSpacesDto {
            spaces,
            strict,
            current,
            ask_purpose,
        })
    }

    /// 「不分空间」的内容就落在这些文件夹里，指定成空间等于把它们全算进去（ADR-195 ⑥）。
    fn refuse_type_folder(&self, folder: &str) -> Result<(), String> {
        let taken = type_dirs(&self.settings_snapshot())
            .iter()
            .any(|(_, dir)| dir.eq_ignore_ascii_case(folder));
        if taken {
            return Err(coded_error_with(
                self.copy(),
                "SPACE_TYPE_FOLDER",
                "space-type-folder",
            ));
        }
        Ok(())
    }

    /// 在主库顶层建几个同名文件夹并设为空间，已有的文件夹直接用；`enter` = 把第一个设为当前空间。
    /// 有一个名字不能用就一个都不建。会锁库。
    fn add_spaces(&self, names: &[String], enter: bool) -> Result<(), String> {
        let mut folders = Vec::new();
        for name in names {
            // 空间只能在顶层：带 `/` 的当作不能用的名字。
            let name = if name.contains('/') { "" } else { name.trim() };
            let folder = super::folder_import::checked_destination(self, Some(name.to_owned()))?
                .unwrap_or_default();
            self.refuse_type_folder(&folder)?;
            folders.push(folder);
        }
        self.with_vault("main", |vault| {
            for folder in &folders {
                if !vault.root().join(folder).is_dir() {
                    vault.create_dir(folder).map_err(vault_err)?;
                }
                vault.set_space(folder, true).map_err(vault_err)?;
            }
            Ok(())
        })?;
        match folders.into_iter().next() {
            Some(first) if enter => self.switch_space(Some(first)),
            _ => Ok(()),
        }
    }

    /// 这个库在这台设备上不再问用来放什么。会锁库。
    fn stop_asking_purpose(&self) -> Result<(), String> {
        let id = self.with_vault("main", |vault| Ok(vault.id()))?;
        self.device_state
            .write(id, DeviceStateKind::PurposeAsked, &true)
    }

    fn set_space(&self, window_label: &str, folder: &str, on: bool) -> Result<(), String> {
        if on {
            self.refuse_type_folder(folder)?;
        }
        self.with_vault(window_label, |vault| {
            vault.set_space(folder, on).map(|_| ()).map_err(vault_err)
        })
    }

    pub(super) fn switch_space(&self, space: Option<String>) -> Result<(), String> {
        let id = {
            let guard = self.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
            let vault = guard.as_ref().ok_or_else(|| self.vault_not_open())?;
            if let Some(space) = &space {
                if !vault.spaces().map_err(vault_err)?.contains(space) {
                    return Err(vault_err(VaultError::NotFound(space.into())));
                }
            }
            vault.id()
        };
        self.device_state.write(id, DeviceStateKind::Space, &space)
    }
}

/// 改名、移动之后，当前空间与开着的对话跟到新名字。
pub(crate) fn follow_current_space(state: &AppState, moved: &[MovedPathDto]) {
    state.follow_chat_spaces(moved);
    let Some(id) = open_vault_id(state) else {
        return;
    };
    let _ = state
        .device_state
        .update::<Option<String>>(id, DeviceStateKind::Space, |space| {
            *space = space.take().map(|space| moved_path(&space, moved));
        });
}

/// 这个库的空间与当前空间（副库窗口没有当前空间）。
#[tauri::command]
#[specta::specta]
pub(crate) fn vault_spaces(
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
) -> Result<VaultSpacesDto, String> {
    state.spaces_dto(window.label())
}

/// 清单里的「移动到」：这一类内容在其他空间里的文件夹，还没建的也给（移过去时才建）。
#[tauri::command]
#[specta::specta]
pub(crate) fn note_type_dirs_elsewhere(
    state: tauri::State<'_, AppState>,
    note_type: NoteTypeDto,
) -> Vec<String> {
    state.type_dirs_elsewhere(note_type.into())
}

/// 把一个顶层文件夹指定为空间，或取消；不动任何文件。
#[tauri::command]
#[specta::specta]
pub(crate) fn set_vault_space(
    app: tauri::AppHandle,
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    path: String,
    on: bool,
) -> Result<VaultSpacesDto, String> {
    state.set_space(window.label(), &path, on)?;
    emit_vault_changed(&app, SPACES_REL, false);
    state.spaces_dto(window.label())
}

/// 打开或关掉一个空间的「只照资料答」（ADR-199）；从下一问起生效。
#[tauri::command]
#[specta::specta]
pub(crate) fn set_strict_space(
    app: tauri::AppHandle,
    window: tauri::Window,
    state: tauri::State<'_, AppState>,
    space: String,
    on: bool,
) -> Result<VaultSpacesDto, String> {
    state.with_vault("main", |vault| {
        vault.set_strict_space(&space, on).map_err(vault_err)
    })?;
    emit_vault_changed(&app, SPACES_REL, false);
    state.spaces_dto(window.label())
}

/// 加几个空间：在库顶层各建一个同名文件夹，已有的直接用；`enter` = 把第一个设为当前空间。
#[tauri::command(async)]
#[specta::specta]
pub(crate) fn add_spaces(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    names: Vec<String>,
    enter: bool,
) -> Result<VaultSpacesDto, String> {
    state.add_spaces(&names, enter)?;
    emit_vault_changed(&app, SPACES_REL, false);
    state.spaces_dto("main")
}

/// 关掉空库的「用来放什么」：这个库在这台设备上不再出现。
#[tauri::command]
#[specta::specta]
pub(crate) fn stop_asking_purpose(
    state: tauri::State<'_, AppState>,
) -> Result<VaultSpacesDto, String> {
    state.stop_asking_purpose()?;
    state.spaces_dto("main")
}

/// 切换当前空间；`null` = 不分空间。只影响之后新建的内容，已有的与已经开始的都不动。
#[tauri::command]
#[specta::specta]
pub(crate) fn set_current_space(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    space: Option<String>,
) -> Result<VaultSpacesDto, String> {
    state.switch_space(space)?;
    emit_vault_changed(&app, SPACES_REL, false);
    state.spaces_dto("main")
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    /// 库里有「工作」「个人」两个空间，当前没选；返回的目录要拿住。
    pub(in crate::ipc) fn state_with_spaces() -> (tempfile::TempDir, AppState) {
        let dir = tempfile::tempdir().unwrap();
        let state = crate::ipc::providers::build_state_with_settings_persistence(
            Settings::with_defaults(),
            SettingsPersistence::Writable(dir.path().join("config.toml")),
            luna_vault::UsageStore::open(dir.path().join("usage-device.sqlite")).unwrap(),
            None,
        );
        let root = dir.path().join("vault");
        std::fs::create_dir_all(&root).unwrap();
        let vault = Vault::open(&root).unwrap();
        for rel in [
            "工作/甲.md",
            "个人/乙.md",
            "个人/子/丙.md",
            "其他/丁.md",
            "Notes/戊.md",
        ] {
            vault.write(rel, "正文\n").unwrap();
        }
        *state.vault.lock().unwrap() = Some(vault);
        state.set_space("main", "工作", true).unwrap();
        state.set_space("main", "个人", true).unwrap();
        (dir, state)
    }

    fn switch(state: &AppState, space: &str) {
        state.switch_space(Some(space.to_owned())).unwrap();
    }

    fn set(state: &AppState, key: &str, dir: &str) {
        state.settings.lock().unwrap().set(key, dir);
    }

    /// 全部库内目录设置（含 AI 结果、译境这些不是笔记类型的），用来证明「一个都没变」。
    fn all_dirs(settings: &Settings) -> Vec<(&'static str, Option<String>)> {
        luna_config::SETTINGS
            .iter()
            .filter(|spec| spec.key.starts_with("vault."))
            .map(|spec| (spec.key, settings.get_str(spec.key)))
            .collect()
    }

    #[tokio::test]
    async fn without_a_current_space_every_folder_stays_where_it_was() {
        let (_dir, state) = state_with_spaces();
        let before = all_dirs(&state.settings_snapshot());
        assert_eq!(all_dirs(&state.landing_settings("main")), before);
        assert_eq!(state.current_space_dir(NoteType::Transcript), None);
        assert_eq!(state.spaces_dto("main").unwrap().current, None);
        // 选过再选回「不分空间」也一样。
        switch(&state, "工作");
        state.switch_space(None).unwrap();
        assert_eq!(all_dirs(&state.landing_settings("main")), before);
    }

    #[tokio::test]
    async fn new_content_lands_in_the_current_space_by_type() {
        let (_dir, state) = state_with_spaces();
        switch(&state, "工作");
        let settings = state.landing_settings("main");
        for (note_type, dir) in [
            (NoteType::Note, "工作/Notes"),
            (NoteType::QuickNote, "工作/QuickNotes"),
            (NoteType::Recording, "工作/Recordings"),
            (NoteType::Transcript, "工作/Transcripts"),
            (NoteType::Document, "工作/Documents"),
            (NoteType::VideoProject, "工作/Creator"),
            (NoteType::Swipe, "工作/Creator/Swipe"),
            // 对话全库共用一份。
            (NoteType::Chat, "Chats"),
        ] {
            assert_eq!(note_type_dir(&settings, note_type), dir);
        }
        // 「关于我」全库一页，留在库顶层；主题页、地图与人物页各在自己的空间里。
        assert_eq!(knowledge_product_dir(&settings), "Knowledge");
        assert_eq!(ai_artifact_rel_path(&settings, "x"), "工作/AI/x.md");
        assert_eq!(
            state.current_space_dir(NoteType::Transcript).as_deref(),
            Some("工作/Transcripts")
        );
        // 副库窗口建的东西落它自己的库，主库的当前空间管不着。
        assert_eq!(
            note_type_dir(&state.landing_settings("vault-window-0"), NoteType::Note),
            "Notes"
        );
    }

    /// 主题页放在它所属空间的知识文件夹；用户把知识文件夹拖进了某个空间，别处的也不会跟着落进去。
    #[test]
    fn knowledge_pages_land_in_the_folder_of_their_own_space() {
        let spaces = ["工作".to_owned(), "个人".to_owned()];
        let mut settings = Settings::with_defaults();
        for (own, work, top) in [
            ("Knowledge", "工作/Knowledge", "Knowledge"),
            ("资料/主题", "工作/资料/主题", "资料/主题"),
            ("个人/主题", "工作/主题", "主题"),
            ("个人", "工作", "Knowledge"),
        ] {
            settings.set("vault.knowledge_dir", own);
            assert_eq!(knowledge_dir_in(&settings, &spaces, Some("工作")), work);
            assert_eq!(knowledge_dir_in(&settings, &spaces, None), top);
            assert_eq!(
                knowledge_dir_in(&settings, &[], None),
                own,
                "没分空间时就是设置里那个"
            );
        }
    }

    /// 用户改过类型文件夹的名字、把它拖进了某个空间，或直接拿空间当笔记文件夹：都不叠出第二层空间。
    #[tokio::test]
    async fn a_type_folder_already_inside_a_space_is_not_nested_again() {
        let (_dir, state) = state_with_spaces();
        switch(&state, "工作");
        set(&state, "vault.recordings_dir", "录音/会议");
        set(&state, "vault.transcripts_dir", "个人/稿子");
        set(&state, "vault.documents_dir", "工作/资料");
        set(&state, "vault.notes_dir", "个人");
        let settings = state.landing_settings("main");
        assert_eq!(
            [
                NoteType::Recording,
                NoteType::Transcript,
                NoteType::Document,
                NoteType::Note
            ]
            .map(|t| note_type_dir(&settings, t)),
            ["工作/录音/会议", "工作/稿子", "工作/资料", "工作"]
        );
    }

    #[tokio::test]
    async fn the_current_space_follows_a_rename_and_lapses_when_it_is_no_longer_a_space() {
        let (_dir, state) = state_with_spaces();
        switch(&state, "工作");
        let rename = |from: &str, to: &str| {
            let guard = state.vault.lock().unwrap();
            guard.as_ref().unwrap().move_(from, to).unwrap();
            drop(guard);
            follow_current_space(
                &state,
                &[MovedPathDto {
                    from: from.to_owned(),
                    to: to.to_owned(),
                }],
            );
        };
        rename("工作", "公司");
        assert_eq!(state.current_space().as_deref(), Some("公司"));
        rename("公司", "其他/公司");
        assert_eq!(state.current_space(), None, "不在库顶层就不是空间");
        rename("其他/公司", "公司");
        assert_eq!(state.current_space().as_deref(), Some("公司"));
        state.set_space("main", "公司", false).unwrap();
        assert_eq!(
            state.spaces_dto("main").unwrap(),
            VaultSpacesDto {
                spaces: vec!["个人".to_owned()],
                strict: vec![],
                current: None,
                ask_purpose: false,
            }
        );
        assert!(state.switch_space(Some("公司".to_owned())).is_err());
    }

    /// 名单坏了当作每个空间都只照资料答：不能不声不响放宽（ADR-199）。
    #[tokio::test]
    async fn an_unreadable_strict_list_never_loosens_a_space() {
        let (dir, state) = state_with_spaces();
        assert!(state.strict_spaces().is_empty());
        state
            .with_vault("main", |vault| {
                vault.set_strict_space("工作", true).map_err(vault_err)
            })
            .unwrap();
        assert_eq!(state.strict_spaces(), ["工作"]);
        assert_eq!(state.spaces_dto("main").unwrap().strict, ["工作"]);
        std::fs::write(dir.path().join("vault/.luna/strict_spaces.json"), "{坏了").unwrap();
        assert_eq!(state.strict_spaces().len(), 2);
    }

    #[tokio::test]
    async fn results_made_from_notes_follow_their_sources() {
        let (_dir, state) = state_with_spaces();
        switch(&state, "工作");
        let guard = state.vault.lock().unwrap();
        let vault = guard.as_ref().unwrap();
        for (sources, dir) in [
            (vec!["个人/Recordings/会.md"], "个人/Notes"),
            (vec!["个人/乙.md", "个人/子/丙.md"], "个人/Notes"),
            (vec!["个人/乙.md", "工作/甲.md"], "Notes"),
            (vec!["个人/乙.md", "其他/丁.md"], "Notes"),
            (vec!["Recordings/会.md"], "Notes"),
            (vec![], "Notes"),
        ] {
            let settings = state.landing_settings_for(vault, &sources);
            assert_eq!(note_type_dir(&settings, NoteType::Note), dir, "{sources:?}");
        }
    }

    /// 写作带的参考：在所写那篇的空间里找；它不在任何空间、或同时写几处时，用当前空间。
    #[tokio::test]
    async fn a_writing_reference_searches_where_the_note_lives() {
        let (_dir, state) = state_with_spaces();
        switch(&state, "工作");
        for (notes, space) in [
            (vec!["个人/乙.md"], "个人"),
            (vec!["个人/乙.md", "个人/子/丙.md"], "个人"),
            (vec!["个人/乙.md", "工作/甲.md"], "工作"),
            (vec!["Notes/戊.md"], "工作"),
            (vec![], "工作"),
        ] {
            let found = state.reference_space(&notes);
            assert_eq!(found.as_deref(), Some(space), "{notes:?}");
        }
        state.switch_space(None).unwrap();
        assert_eq!(state.reference_space(&["Notes/戊.md"]), None);
    }

    /// 口述途中切到别的空间：落在开始说话时的那个。
    #[tokio::test]
    async fn a_dictation_lands_in_the_space_it_started_in() {
        let (_dir, state) = state_with_spaces();
        switch(&state, "工作");
        let started_in = state.current_space();
        switch(&state, "个人");
        let dir = |space: Option<&str>| {
            note_type_dir(&state.landing_settings_in(space), NoteType::QuickNote)
        };
        assert_eq!(dir(started_in.as_deref()), "工作/QuickNotes");
        assert_eq!(dir(None), "QuickNotes", "开始时没分空间，就不进此刻的空间");
        state.set_space("main", "工作", false).unwrap();
        assert_eq!(dir(started_in.as_deref()), "QuickNotes");
    }

    /// 每个会新建内容的入口都按空间取落点：少改一处，那一类内容就悄悄落回库顶层。
    #[test]
    fn every_entry_that_creates_content_takes_its_folder_from_the_space() {
        let current = "landing_settings(";
        let source = "landing_settings_for(";
        let queued = "current_space_dir(";
        for (file, src, start, needle) in [
            (
                "switcher",
                include_str!("switcher.rs"),
                "fn create_note_named(",
                current,
            ),
            (
                "notes",
                include_str!("notes.rs"),
                "fn create_note_from_template(",
                current,
            ),
            (
                "notes",
                include_str!("notes.rs"),
                "fn note_type_archive_dir(",
                current,
            ),
            (
                "notes",
                include_str!("notes.rs"),
                "fn create_note(",
                current,
            ),
            (
                "creator",
                include_str!("creator.rs"),
                "fn create_project(",
                current,
            ),
            (
                "voice",
                include_str!("voice.rs"),
                "fn voice_quick_note_saver(",
                "current_space()",
            ),
            (
                "transcribe",
                include_str!("transcribe.rs"),
                "fn enqueue_media_imports(",
                queued,
            ),
            (
                "transcribe",
                include_str!("transcribe.rs"),
                "fn enqueue_media_url(",
                queued,
            ),
            (
                "doc_import",
                include_str!("doc_import.rs"),
                "fn enqueue_document_imports(",
                queued,
            ),
            (
                "folder_import",
                include_str!("folder_import.rs"),
                "fn material_dir(",
                current,
            ),
            (
                "distill",
                include_str!("distill.rs"),
                "fn run_merge(",
                source,
            ),
        ] {
            let body = src
                .split(start)
                .nth(1)
                .unwrap_or_else(|| panic!("{file}.rs 里找不到 {start}"))
                .split("\n}\n")
                .next()
                .unwrap_or_default();
            assert!(body.contains(needle), "{file}.rs {start} 不再按空间取落点");
        }
        // 直接按设置取目录的只剩两个文件：对话全库共用一份（把一段对话存成笔记也还在库顶层）；
        // 队列里没写死文件夹的任务。
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/ipc");
        let mut direct: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().path())
            .filter(|path| {
                std::fs::read_to_string(path).is_ok_and(|src| {
                    source_without_tests(&src)
                        .split_whitespace()
                        .collect::<String>()
                        .contains("note_type_dir(&state.settings_snapshot()")
                })
            })
            .map(|path| path.file_name().unwrap().to_string_lossy().into_owned())
            .collect();
        direct.sort();
        assert_eq!(direct, ["chat.rs", "processing.rs"]);
    }

    /// 拿笔记当依据的每条路都限定空间：漏一处，别的空间的内容就从那里进来。
    #[test]
    fn every_way_to_ground_an_answer_is_limited_to_a_space() {
        let retrieval = "fn retrieve_passages(";
        for (src, start, needle) in [
            (
                include_str!("chat.rs"),
                "fn run_chat_turn(",
                ".within(space, evidence.notes())",
            ),
            (
                include_str!("reference.rs"),
                "fn library_reference(",
                ".within(state.reference_space(notes)",
            ),
            (
                include_str!("knowledge.rs"),
                retrieval,
                "..overrides.options()",
            ),
            (
                include_str!("knowledge.rs"),
                retrieval,
                "options.in_space(path)",
            ),
        ] {
            let body = src
                .split(start)
                .nth(1)
                .unwrap()
                .split("\n}\n")
                .next()
                .unwrap();
            assert!(body.contains(needle), "{start} 少了 {needle}");
        }
    }

    /// 录音、速记能移到别的空间的同类文件夹（还没建的也给）；对话全库一份，没有别处。
    #[tokio::test]
    async fn the_same_kind_of_folder_in_other_spaces_is_offered_as_a_place_to_move_to() {
        let (_dir, state) = state_with_spaces();
        let elsewhere = |note_type| state.type_dirs_elsewhere(note_type);
        assert_eq!(
            elsewhere(NoteType::Recording),
            ["工作/Recordings", "个人/Recordings"],
            "不分空间时两个空间都是别处"
        );
        switch(&state, "工作");
        assert_eq!(elsewhere(NoteType::Recording), ["个人/Recordings"]);
        assert_eq!(elsewhere(NoteType::QuickNote), ["个人/QuickNotes"]);
        assert!(elsewhere(NoteType::Chat).is_empty());
        for space in ["工作", "个人"] {
            state.set_space("main", space, false).unwrap();
        }
        assert!(
            elsewhere(NoteType::Recording).is_empty(),
            "没分空间就没有别处"
        );
    }

    /// 空库才问「用来放什么」：有了文件或空间、关掉过，都不再问。
    #[tokio::test]
    async fn an_empty_library_asks_what_it_is_for_until_it_is_used_or_told_not_to() {
        let (dir, state) = state_with_spaces();
        let asks = |state: &AppState| state.spaces_dto("main").unwrap().ask_purpose;
        let open = |name: &str| {
            let root = dir.path().join(name);
            std::fs::create_dir_all(root.join("Notes/空的")).unwrap();
            std::fs::write(root.join(".DS_Store"), "x").unwrap();
            *state.vault.lock().unwrap() = Some(Vault::open(&root).unwrap());
        };
        assert!(!asks(&state), "已经有空间和笔记");
        open("新库");
        assert!(asks(&state), "空文件夹和隐藏文件不算有内容");

        state
            .add_spaces(&["工作".into(), "个人".into()], true)
            .unwrap();
        assert_eq!(
            state.spaces_dto("main").unwrap(),
            VaultSpacesDto {
                spaces: vec!["工作".into(), "个人".into()],
                strict: vec![],
                current: Some("工作".into()),
                ask_purpose: false,
            }
        );
        assert!(dir.path().join("新库/个人").is_dir());

        open("又一个");
        assert!(asks(&state), "每个库各问各的");
        std::fs::write(dir.path().join("又一个/Notes/资料.pdf"), "x").unwrap();
        assert!(!asks(&state), "只放了一份资料也不再是空的");

        open("第三个");
        state.stop_asking_purpose().unwrap();
        assert!(!asks(&state));
    }

    #[tokio::test]
    async fn adding_a_space_makes_its_folder_or_takes_the_one_already_there() {
        let (dir, state) = state_with_spaces();
        let root = dir.path().join("vault");
        let add = |name: &str| state.add_spaces(&[name.into()], false);
        add(" 学习 ").unwrap();
        add("其他").unwrap();
        add("工作").unwrap();
        let now = state.spaces_dto("main").unwrap();
        assert_eq!(now.spaces, ["工作", "个人", "学习", "其他"]);
        assert_eq!(now.current, None, "加一个空间不替人切过去");
        assert!(root.join("其他/丁.md").is_file(), "已有的文件夹原样");

        for bad in ["", "  ", "工作/子", ".藏", "a\\b"] {
            let error = add(bad).unwrap_err();
            assert!(error.starts_with("IMPORT_DESTINATION: "), "{bad:?} {error}");
        }
        // 有一个不能用就一个都不建；类型文件夹还没建出来也认得。
        for taken in ["Recordings", "recordings"] {
            let error = state
                .add_spaces(&["新的".into(), taken.into()], false)
                .unwrap_err();
            assert!(error.starts_with("SPACE_TYPE_FOLDER"), "{error}");
        }
        assert!(!root.join("新的").exists());
        assert!(!root.join("Recordings").exists());
        assert_eq!(state.spaces_dto("main").unwrap().spaces.len(), 4);
    }

    #[tokio::test]
    async fn folders_that_hold_a_type_of_content_cannot_be_spaces() {
        let (_dir, state) = state_with_spaces();
        let error = state.set_space("main", "Notes", true).unwrap_err();
        assert!(error.starts_with("SPACE_TYPE_FOLDER"), "{error}");
        // 改过名的归档文件夹同样；只是装着归档文件夹的不拦。
        set(&state, "vault.recordings_dir", "其他");
        assert!(state.set_space("main", "其他", true).is_err());
        set(&state, "vault.recordings_dir", "其他/录音");
        state.set_space("main", "其他", true).unwrap();
        // 取消从不拦。
        set(&state, "vault.recordings_dir", "其他");
        state.set_space("main", "其他", false).unwrap();
    }
}
