//! 模型分配槽（设置 `ai.assignment.<slot>`）解析成目标的**唯一**一份（TDD-04 §2.4、ADR-059）：
//! 应用的 Provider 装配与 `luna` CLI 的缺省模型都问这里，两边对「这件事用哪个模型」说同一句话。
//!
//! 纯函数：设置值由调用方以读函数传入（本 crate 不依赖配置层），已装的引擎模型由调用方扫描后传入。
//! 解析只回答「目标是什么」，不检查装没装：显式选择与继承永远原样返回，绝不因为「那个模型
//! 没装」就换一个（TDD-04 §2.4「不暗换模型」）。

/// 随包转写档的目录 id（随 App 分发，不可删，TDD-04）。
pub const BUNDLED_WHISPER_ID: &str = "whisper-tiny-bundled";

/// 推荐的嵌入模型（默认嵌入槽的设备策略：bge-m3 Q8_0，ADR-145）。
pub const RECOMMENDED_EMBED: &str = "bge-m3-q8_0-gguf";

/// 「服务端转写」这一档的保留分配目标。
///
/// **是一个保留 id 而不是某个模型名**：服务端跑哪个模型由部署方决定、随时可换，
/// 客户端把它钉成具体模型就等于把运营决定写死在设备配置里。用户在这里选的是
/// **「交给谁做」**，不是「用哪个权重」。
///
/// 前缀 `service:` 与模型 id 的命名空间（目录条目 id / `whisper-*`）不重叠，故老配置
/// 不可能意外落进这一档；反过来，认不出这个前缀的旧客户端会把它当成"模型缺失"
/// 而如实报 `missing`——诚实降级，不是静默走本地。
pub const REMOTE_ASR_TARGET: &str = "service:asr";

/// 转写槽的设备策略档：随包最小档。
pub const DEVICE_POLICY_ASR: &str = BUNDLED_WHISPER_ID;

/// 唯一通过分块基准、可进生产索引的本机嵌入模型（应用嵌入域的 profile 表）。
///
/// 它**没有**对话槽那样的「退到已装的另一个」——生产可用的本机嵌入模型当前只有这一个，
/// 换一个就是换一个向量空间（`resolve_embedding_identity`：身份变即全库重建）。所以嵌入
/// 这一档拿不到时唯一诚实的答案是「去装 bge-m3」，而不是随手换一个能返回向量的模型。
pub const DEVICE_POLICY_EMBED: &str = RECOMMENDED_EMBED;

/// 模型分配槽：`(槽位, 设置键, 继承自, 所需能力)`。键与继承关系只在此处定义，所有
/// Provider / IPC / 设置投影 / CLI 共用。
pub const SLOTS: &[(&str, &str, Option<&str>, &str)] = &[
    ("default_llm", "ai.assignment.default_llm", None, "chat"),
    // 「翻译与实时档」：全部翻译都落这里（D3），故要的是翻译能力——专用翻译模型（Hy-MT2）
    // 只声明 translate，通用对话模型四种都声明。
    (
        "realtime_llm",
        "ai.assignment.realtime_llm",
        Some("default_llm"),
        "translate",
    ),
    (
        "realtime_asr",
        "ai.assignment.realtime_asr",
        None,
        "transcribe",
    ),
    (
        "batch_asr",
        "ai.assignment.batch_asr",
        Some("realtime_asr"),
        "transcribe",
    ),
    (
        "default_embedding",
        "ai.assignment.default_embedding",
        None,
        "embed",
    ),
];

/// 槽位 → `(设置键, 继承自, 所需能力)`；不认识的槽位为 `None`。
#[must_use]
pub fn slot_meta(slot: &str) -> Option<(&'static str, Option<&'static str>, &'static str)> {
    SLOTS
        .iter()
        .find(|(candidate, ..)| *candidate == slot)
        .map(|(_, key, inherits, capability)| (*key, *inherits, *capability))
}

/// 设置的读函数：键 → 字符串值（没有为 `None`）。
pub type ReadSetting<'a> = dyn Fn(&str) -> Option<String> + 'a;

/// 用户在这个槽位上显式写入的目标（去空白；空值 = 没选）。
#[must_use]
pub fn configured(read: &ReadSetting<'_>, slot: &str) -> Option<String> {
    let (key, _, _) = slot_meta(slot)?;
    read(key)
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
}

/// 这条继承链上（本槽或任一祖先）是否存在显式选择。
#[must_use]
pub fn chain_configured(read: &ReadSetting<'_>, slot: &str) -> bool {
    if configured(read, slot).is_some() {
        return true;
    }
    slot_meta(slot)
        .and_then(|(_, parent, _)| parent)
        .is_some_and(|parent| chain_configured(read, parent))
}

/// 槽位目标的来历：`explicit`（本槽显式选过）/ `inherited`（跟随上一级槽位）/
/// `device_policy`（设备策略）。字符串即模型分配 DTO 的 `source`。
#[must_use]
pub fn source(read: &ReadSetting<'_>, slot: &str) -> &'static str {
    if configured(read, slot).is_some() {
        "explicit"
    } else if slot_meta(slot)
        .and_then(|(_, inherits, _)| inherits)
        .is_some()
    {
        "inherited"
    } else {
        "device_policy"
    }
}

/// 引擎里一个已装模型的身份（Provider 装配据此把裸 id 目标认成「随包引擎条目」）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineModelRef {
    /// 目录条目 / 导入条目 id，也是 preset 节名与请求里的 `model`。
    pub id: String,
    /// 用途。
    pub kind: EngineModelKind,
    /// 权重 sha256（安装 / 导入时记下的那个）。嵌入索引身份的 `runtime_digest` 取它：
    /// 换了权重（更新、换量化）就是换了向量空间。
    pub digest: Option<String>,
    /// 专用翻译模型（目录声明，Hy-MT2）：只进「翻译与实时档」，不当对话模型。
    pub translation_only: bool,
    /// 权重文件字节数（设备策略「挑最小的」用；读不到为 0，排在最前不冒充小——见调用处）。
    pub size_bytes: u64,
}

/// 引擎条目的用途。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EngineModelKind {
    /// 对话 / 翻译。
    Chat,
    /// 嵌入。
    Embed,
}

/// 通用对话模型承担的文本能力。
pub const GENERAL_LLM_CAPABILITIES: [&str; 4] = ["chat", "translate", "summarize", "refine"];

/// 一类资产（`Task::as_str`：`asr` / `llm` / …）声明的能力。随包引擎（ADR-143）：通用对话
/// 模型四种文本能力都承担；嵌入模型只嵌入。
#[must_use]
pub fn kind_capabilities(asset_kind: &str) -> &'static [&'static str] {
    match asset_kind {
        "asr" => &["transcribe"],
        "diarize" => &["diarize"],
        "vad" => &["vad"],
        "llm" => &GENERAL_LLM_CAPABILITIES,
        "embed" => &["embed"],
        _ => &[],
    }
}

/// 目录条目声明的能力：专用翻译模型（Hy-MT）只声明「翻译」——它不是对话模型，进了
/// 对话 / 总结的候选就会被用户选上、然后答非所问。
#[must_use]
pub fn entry_capabilities(entry: &crate::ModelEntry) -> &'static [&'static str] {
    if entry
        .gguf
        .as_ref()
        .is_some_and(|gguf| gguf.translation_only)
    {
        return &["translate"];
    }
    kind_capabilities(entry.task.as_str())
}

/// 设备策略档的本机 LLM：在**已装清单**里挑一个，而不是报一个可能不在机器上的名字。
///
/// 设备策略是「用户没有显式选过时，这个槽位落在哪」。它此前是一个常量，于是一台装了 4B、
/// 没装那个常量的机器上，分配槽解析出一个没装的目标、每个本机 LLM 任务都以「模型不存在」
/// 失败（ADR-059 的第二条根因）。只对**设备策略**成立：用户显式 pin 了一个没装的模型时
/// 如实报缺，不在这里暗换（TDD-04 §2.4）。
///
/// 默认只承担云端不可达时的可用性兜底，因此恒取**已安装、能力已确认的最小 Chat 模型**；
/// 专用翻译模型（Hy-MT）不参选——它只会翻译，当成对话默认档就会答非所问。
///
/// `None` = 这台机器一个可用的本机对话模型都没有。那时「未配置」是**诚实**的。
#[must_use]
pub fn device_policy_llm(installed: &[EngineModelRef]) -> Option<String> {
    smallest(installed, |m| !m.translation_only)
}

/// 「翻译与实时档」的设备策略：已装的专用翻译模型里最小的一个；没有则 `None`
/// （调用方据此回落继承默认对话档）。
#[must_use]
pub fn device_policy_translation(installed: &[EngineModelRef]) -> Option<String> {
    smallest(installed, |m| m.translation_only)
}

/// 已装对话模型里满足条件的最小一个。体积读不到（0）的排在最后——不冒充最小，否则
/// 一个读不到体积的大模型会永远胜出；同体积按 id 排，结果稳定。
fn smallest(
    installed: &[EngineModelRef],
    keep: impl Fn(&EngineModelRef) -> bool,
) -> Option<String> {
    installed
        .iter()
        .filter(|m| m.kind == EngineModelKind::Chat && keep(m))
        .min_by_key(|m| (m.size_bytes == 0, m.size_bytes, m.id.clone()))
        .map(|m| m.id.clone())
}

/// 用户没有显式选过时，这个槽位默认落在哪。
///
/// 默认值跟着**算力落点**走，但只有转写需要在这里表达（对话与嵌入的落点由端点决定，槽位存的
/// 是发给端点的 model 串）。转写的默认值**额外要求一次同意**（ADR-038 ④）：
/// `transcribe_on_server` = 同意开着、没开严格本地、运行方式不是「本机」；否则默认仍是随包的
/// 本机兜底模型。对话档**按已装清单挑**（ADR-059/072）。
#[must_use]
pub fn device_policy_target(
    installed: &[EngineModelRef],
    transcribe_on_server: bool,
    slot: &str,
) -> Option<String> {
    match slot {
        "default_llm" => device_policy_llm(installed),
        // 「翻译与实时档」：装了专用翻译模型才有自己的设备策略，否则继承默认档（见调用处）。
        "realtime_llm" => device_policy_translation(installed),
        "realtime_asr" if transcribe_on_server => Some(REMOTE_ASR_TARGET.to_owned()),
        "realtime_asr" => Some(DEVICE_POLICY_ASR.to_owned()),
        "default_embedding" => Some(DEVICE_POLICY_EMBED.to_owned()),
        _ => None,
    }
}

/// 解析配置、继承和设备策略后的目标；不检查安装 / 能力。
///
/// `installed` 只喂给设备策略那一层：**显式选择与继承永远原样返回**。
#[must_use]
pub fn effective_target(
    read: &ReadSetting<'_>,
    installed: &[EngineModelRef],
    transcribe_on_server: bool,
    slot: &str,
) -> Option<String> {
    if let Some(target) = configured(read, slot) {
        return Some(target);
    }
    // 「翻译与实时档」的设备策略先于继承：装了专用翻译模型就用它（ADR-145 推荐槽位）。
    if slot == "realtime_llm" {
        if let Some(target) = device_policy_target(installed, transcribe_on_server, slot) {
            return Some(target);
        }
    }
    if let Some((_, Some(parent), _)) = slot_meta(slot) {
        return effective_target(read, installed, transcribe_on_server, parent);
    }
    device_policy_target(installed, transcribe_on_server, slot)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn reader(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<String, String> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |key| map.get(key).cloned()
    }

    fn chat(id: &str, size_bytes: u64, translation_only: bool) -> EngineModelRef {
        EngineModelRef {
            id: id.to_owned(),
            kind: EngineModelKind::Chat,
            digest: None,
            translation_only,
            size_bytes,
        }
    }

    #[test]
    fn explicit_choice_wins_then_inheritance_then_device_policy() {
        let installed = [chat("small", 10, false), chat("big", 20, false)];
        let none = reader(&[]);
        assert_eq!(
            effective_target(&none, &installed, false, "default_llm").as_deref(),
            Some("small")
        );
        // 实时档没装专用翻译模型 → 继承默认档。
        assert_eq!(
            effective_target(&none, &installed, false, "realtime_llm").as_deref(),
            Some("small")
        );
        // 批量转写继承实时转写；同意开着时落到服务端。
        assert_eq!(
            effective_target(&none, &[], false, "batch_asr").as_deref(),
            Some(BUNDLED_WHISPER_ID)
        );
        assert_eq!(
            effective_target(&none, &[], true, "batch_asr").as_deref(),
            Some(REMOTE_ASR_TARGET)
        );
        // 显式选择原样返回，哪怕没装。
        let pinned = reader(&[("ai.assignment.default_llm", " not-installed ")]);
        assert_eq!(
            effective_target(&pinned, &installed, false, "realtime_llm").as_deref(),
            Some("not-installed")
        );
        assert!(chain_configured(&pinned, "realtime_llm"));
        assert!(!chain_configured(&none, "realtime_llm"));
        // 装了专用翻译模型：实时档先取它，不继承。
        let with_mt = [chat("small", 10, false), chat("mt", 5, true)];
        assert_eq!(
            effective_target(&none, &with_mt, false, "realtime_llm").as_deref(),
            Some("mt")
        );
        assert_eq!(effective_target(&none, &[], false, "unknown"), None);
    }
}
