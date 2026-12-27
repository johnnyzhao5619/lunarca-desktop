//! 导出设置注册表元数据为 JSON（供 CI 的 PRD-09 一致性检查消费，TDD-13）。
//!
//! 与生成 TS 绑定同纪律：注册表是唯一事实源，CI 据此校验它与双语文案、前端信息架构不漂移。
//!
//! 输出的是**注册表元数据**——去处（页 / 节 / 现场）、i18n key、控件契约（选项集合与取值区间）等。
//! 控件契约随之导出，CI 才能校验「每个选项都有本地化标签」（否则下拉里会出现裸取值）；去处随之
//! 导出，CI 才能校验页名、节名与地点名都有文案。
//!
//! **这里没有任何用户的东西**：`min` / `max` 与 `options` 都是注册表里写死的**常量约束**
//! （「这一项合法取值是哪些、区间到哪里」），与用户此刻存了什么值无关；用户的取值
//! （`current_value`）不在导出面上，配置文件与钥匙串更不在。这一句要写清楚，否则加了
//! `min`/`max` 之后"仅输出元数据、不含任何用户值"读起来像自相矛盾。

use luna_config::{SettingControl, SETTINGS};
use serde::Serialize;

#[derive(Serialize)]
struct SettingMeta {
    key: &'static str,
    /// 设置中心的页与节（不在设置中心为 `None`）。
    page: Option<&'static str>,
    section: Option<&'static str>,
    folded: bool,
    scope: &'static str,
    i18n_key: &'static str,
    desc_i18n_key: String,
    control: &'static str,
    options: Vec<&'static str>,
    /// 有序开关列表的选项（id / 名字键 / 是否锁定）。名字键是 `ns:key`，CI 据此校验它在
    /// 两种语言的对应命名空间里真的存在——这种控件**不用** `option.<key>.<id>` 标签，
    /// 它复用各对象已有的那一个名字（PRD-07-003）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    toggle_options: Vec<ToggleOptionMeta>,
    /// 取值下界（`Number` 的区间下限 / 有序开关列表至少显示几项）。
    ///
    /// 注册表常量，不是用户值——见文件头。`None` = 该控件没有这个约束。
    #[serde(skip_serializing_if = "Option::is_none")]
    min: Option<i64>,
    /// 取值上界（同上）。
    #[serde(skip_serializing_if = "Option::is_none")]
    max: Option<i64>,
    requires_restart: bool,
    /// `row` / `panel` / `in_place` / `internal`——见 `luna_config::SettingSurface`。
    surface: &'static str,
    /// 在哪个现场改（文案 `place.<名>`）。
    place: Option<&'static str>,
}

#[derive(Serialize)]
struct ToggleOptionMeta {
    id: &'static str,
    label_key: &'static str,
    locked: bool,
    default_visible: bool,
}

fn main() {
    let metas: Vec<SettingMeta> = SETTINGS
        .iter()
        .map(|spec| {
            let section = luna_config::setting_section(spec.key);
            let surface = luna_config::setting_surface(spec.key);
            SettingMeta {
                key: spec.key,
                page: section.map(|section| section.page.as_str()),
                section: section.map(|section| section.id),
                folded: section.is_some_and(|section| section.folded),
                scope: spec.scope.as_str(),
                i18n_key: spec.i18n_key,
                desc_i18n_key: spec.desc_i18n_key(),
                control: spec.control.kind(),
                options: match spec.control {
                    SettingControl::Select { options, .. } => options.to_vec(),
                    _ => Vec::new(),
                },
                toggle_options: match spec.control {
                    SettingControl::OrderedToggleList { options, .. } => options
                        .iter()
                        .map(|o| ToggleOptionMeta {
                            id: o.id,
                            label_key: o.label_key,
                            locked: o.locked,
                            default_visible: o.default_visible,
                        })
                        .collect(),
                    _ => Vec::new(),
                },
                min: match spec.control {
                    SettingControl::Number { min, .. } => Some(min),
                    // 有序开关列表的下限是「至少显示几项」（看板至少一列，ADR-162）。
                    SettingControl::OrderedToggleList { min_visible, .. } => {
                        Some(min_visible as i64)
                    }
                    _ => None,
                },
                max: match spec.control {
                    SettingControl::Number { max, .. } => Some(max),
                    _ => None,
                },
                requires_restart: spec.requires_restart,
                surface: match surface {
                    luna_config::SettingSurface::Row => "row",
                    luna_config::SettingSurface::Panel => "panel",
                    luna_config::SettingSurface::InPlace(_) => "in_place",
                    luna_config::SettingSurface::Internal => "internal",
                },
                place: match surface {
                    luna_config::SettingSurface::InPlace(place) => Some(place.as_str()),
                    _ => None,
                },
            }
        })
        .collect();
    let json = serde_json::to_string_pretty(&metas).expect("序列化设置注册表失败");
    println!("{json}");
}
