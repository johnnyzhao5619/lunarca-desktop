//! 模型管理命令域（PRD-10/TDD-04，IPC 层，从 `ipc/mod.rs` 纵切）。
//!
//! 职责边界：模型目录与就绪度、逐槽位分配、算力落点状态、安装与删除的计划与执行。
//! 权重与目录事实源在 [`crate::model_store`]，本模块只做 IPC 面与装配刷新。
//!
//! 跨模块可见性：命令与本域 DTO `pub(crate)`；共享 helper 经 `use super::*` 从 `mod.rs` 取。

use super::*;

/// 该不该问一次「要用云端转写吗」：服务端此刻肯为这个账户跑转写、用户还没同意、这台服务端
/// 也还没问过。`bucket` 空 = 没连服务端。只前置**询问**，不改默认——不答就是没同意。
pub(crate) fn transcription_offer_due(
    blocker: Option<TranscriptionServerBlocker>,
    transcribe_offer: crate::ipc::ServerOffer,
    consented: bool,
    bucket: &str,
    asked_for: &str,
) -> bool {
    blocker.is_none()
        && transcribe_offer == crate::ipc::ServerOffer::Serves
        && !consented
        && !bucket.is_empty()
        && asked_for != bucket
}

/// 服务端转写此刻用不了的原因——算力卡的同意项按它置灰。
pub(crate) fn transcription_server_blocker(
    location: crate::cloud::ComputeLocation,
    local_mode: bool,
    transcribe_offer: crate::ipc::ServerOffer,
) -> Option<TranscriptionServerBlocker> {
    // 账户会话是转写这条路的凭据来源（`CloudBearer`）；没有它，勾上也只会拿到
    // `not_logged_in`。判据落在 Rust 是因为「凭据从哪来」是装配知识，不是界面知识。
    if !location.is_server() {
        Some(TranscriptionServerBlocker::NoServer)
    } else if local_mode {
        Some(TranscriptionServerBlocker::LocalMode)
    } else {
        match transcribe_offer {
            crate::ipc::ServerOffer::NotConfigured => {
                Some(TranscriptionServerBlocker::ServerNotConfigured)
            }
            crate::ipc::ServerOffer::Exhausted => Some(TranscriptionServerBlocker::QuotaExhausted),
            crate::ipc::ServerOffer::Serves | crate::ipc::ServerOffer::NotAllowed => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ModelExecutionLocation {
    Device,
    Server,
}

/// 一条能力此刻的**有效执行位置 + 为什么是它 + 从哪儿改**（ADR-059 ④）。
///
/// # 为什么「为什么」必须一起下发
///
/// 算力卡此前只说「服务端 / 这台设备」。同样是「这台设备」，背后可能是四件完全不同的事：
/// 用户自己选的、隐私档压的、还没同意把麦克风交出去、或者服务端根本不提供这条能力。
/// 它们的下一步动作互不相同，而卡片给的是同一个词——于是用户只能逐个槽位去翻设置，
/// 才能发现「原来是我某次自己钉的」。同行做法（Cursor / Copilot / Raycast）一律把有效
/// 位置与理由摆在一起，并就地给切换入口。
///
/// 判定全在 Rust（ADR-003）：前端拿 `reason` 取一句文案，不自己推。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ComputeRouteDto {
    /// `chat` / `embedding` / `transcription`。前端按它取标题，不解析槽位名。
    pub capability: String,
    /// 此刻**实际**在哪跑。
    pub location: ModelExecutionLocation,
    /// 为什么是这个位置。
    pub reason: ComputeRouteReason,
}

/// 「为什么是这个执行位置」。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ComputeRouteReason {
    /// 「仅本地」隐私档硬拦：任何服务端选择此刻都不生效（ADR-038 ④）。
    StrictLocal,
    /// 没人选过，服务端在，按「连上即用」落到服务端（ADR-037）。
    ServerDefault,
    /// 没人选过，也没有可用服务端，落到设备策略档（ADR-059 起按已装清单挑）。
    DevicePolicy,
    /// 差一次单独同意才会上服务端（麦克风与会议录音，ADR-038 ④）。
    NeedsConsent,
    /// 服务端不提供这条能力（或此刻用不了），退到本机。
    ServerUnavailable,
    /// 已登录，但这台服务端没给这项能力配上游（ADR-041 ①），在本机跑。
    ServerNotConfigured,
    /// 已登录，但账户所在组织没开放这项能力（配额策略的能力开关，统一登录 R4b），在本机跑。
    ServerNotAllowed,
    /// 这一类能力的云端额度用完了，改在本机运行（ADR-193 ③）。
    QuotaExhausted,
    /// 运行方式选了「本机」（或「自定义」里这一格选了本机）：连着服务端也不外发。
    ModeLocal,
    /// 这一项（短的翻译与措辞、语义索引）按任务表先在本机执行（ADR-187）。
    TaskLocal,
    /// 同上，但本机没有可用模型，暂由服务端执行。
    TaskLocalUnavailable,
    /// 平常先在本机执行，这台电脑过热，暂由服务端执行（ADR-193 ⑤）。
    DeviceHot,
    /// 同上，原因是电量低。
    DeviceLowPower,
    /// 本机装了嵌入模型，但当前库的语义索引建在服务端，继续由它生成
    /// （换落点 = 全库重建，由用户在知识库页发起，ADR-187 ⑦）。
    IndexOnServer,
}

/// 本机候选的实际就绪结论。前端只渲染此枚举，不由模型名或 Provider 前缀反推。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum LocalCandidateReadiness {
    Ready,
    ModelMissing,
    RuntimeUnavailable,
    NotApplicable,
}

/// 一条能力在服务端路径上的本机候选及下一步动作（ADR-038 / ADR-085）。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LocalCandidateDto {
    /// `chat` / `translate` / `embedding` / `transcription`。与 [`ComputeRouteDto`] 共用稳定能力名；
    /// `translate` 只有候选、没有单独的去向（它跟着对话走）。
    pub capability: String,
    /// 已解析的本机候选展示名；没有候选时为空，绝不打印内部 target id。
    pub model_name: Option<String>,
    /// 真实就绪结论及不可用原因。
    pub readiness: LocalCandidateReadiness,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ModelManagementSnapshotDto {
    pub models: Vec<ModelEntryDto>,
    pub storage: StorageInfoDto,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ModelInstallPlanDto {
    pub plan_id: String,
    pub model_id: String,
    pub name: String,
    /// 这次**还要**下载的字节：续传时已扣掉暂存区里断点的那部分。
    pub download_bytes: Option<f64>,
    /// 续传：暂存区里已下好的字节（`None` = 从头下载）。确认卡据此写「还需下载 / 已下」。
    pub resumed_bytes: Option<f64>,
    pub estimated_on_disk_bytes: Option<f64>,
    pub available_bytes: Option<f64>,
    pub remaining_after_bytes: Option<f64>,
    pub license_label: String,
    pub strict_local_blocked: bool,
    pub can_start: bool,
    pub blocking_reason: Option<String>,
    /// 计划时运行时摘要；执行前用于识别目录已变化。LunaManaged 可为空。
    pub runtime_digest: Option<String>,
    /// 这是一次**更新**：下完、通过核对后替换已装的旧版本（ADR-145 ④：从不静默替换，
    /// 这张确认卡就是那次确认）。
    pub replaces_installed: bool,
    /// 更新的是嵌入模型：换了权重，向量空间就变了，库内索引要全量重建一次（ADR-027）。
    pub requires_reindex: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ModelDeletePlanDto {
    pub plan_id: String,
    pub model_id: String,
    pub name: String,
    pub release_bytes: Option<f64>,
    pub permanent: bool,
    pub can_delete: bool,
    pub blocking_reason: Option<String>,
    pub runtime_digest: Option<String>,
}

/// 服务端转写此刻可用吗。
///
/// 判据只有一条：**开关开着**。不查登录态：未登录时 Provider 自己会以「需要登录」
/// 收尾，那是可执行的提示；而把它做成"没登录就看不见这个选项"，用户连"原来可以用
/// 服务端"都不知道。
#[must_use]
pub(crate) fn remote_asr_available(settings: &Settings) -> bool {
    settings.remote_asr_enabled()
}

/// 运行方式与「自定义」三格的唯一读点。
#[must_use]
pub(crate) fn compute_choice(
    settings: &Settings,
) -> (luna_core::ComputeMode, luna_core::CustomChoices) {
    use luna_core::{CustomChoice, CustomChoices};
    let read = |key: &str| settings.get_str(key).unwrap_or_default();
    let choice = |key: &str| CustomChoice::parse(&read(key));
    (
        settings.compute_mode(),
        CustomChoices {
            quick: choice("ai.compute_custom_quick"),
            organize: choice("ai.compute_custom_organize"),
            interactive: choice("ai.compute_custom_interactive"),
        },
    )
}

/// 转写允许交给服务端：同意开着、没开严格本地、运行方式不是「本机」。额度够不够另问
/// [`AppState::server_offer`]。
///
/// 三个闸各自独立，判定只在这一处：装配与算力卡都问它，否则会出现「界面说服务端转写、路由却把那条腿拦掉」。
#[must_use]
pub(crate) fn server_transcription_allowed(settings: &Settings) -> bool {
    settings.server_transcription_allowed()
}

/// 默认档 LLM 该打哪个端点（见 [`crate::cloud::ComputeEndpoint`]）。
///
/// 登录了哪台服务器，AI 就由谁提供；未登录或严格本地全在本机（ADR-155）。地址是云客户端
/// 派生出来的事实（[`crate::cloud::ServerRef`]），这里不自己解析——对话、账户、目录、制品、
/// 转写打的必须是同一台，两处解析迟早分叉成「卡片写着 A、字节发往 B」。
#[must_use]
pub(crate) fn compute_endpoint_source(
    availability: crate::cloud::CloudAvailability,
    server: &crate::cloud::ServerRef,
) -> crate::cloud::ComputeEndpoint {
    use crate::cloud::ComputeEndpoint;
    // 严格本地与未登录：**没有**远端端点可言，对话回到本机随包引擎。
    //
    // 与 ADR-038 ④ 修订同一条纪律——「路由按 location 过滤」只是两半里的一半，装配
    // 那一半得在这里成立：严格本地下若仍按远端端点构造 Provider，随后被路由拦掉，而本机
    // 那一个从来没被注册过——对话直接无候选可用（真机坐实 2026-08-08）。
    if !availability.allowed() {
        return ComputeEndpoint::OnDevice;
    }
    if server.official {
        ComputeEndpoint::OfficialCloud(server.origin.clone())
    } else {
        ComputeEndpoint::LunarcaServer(server.origin.clone())
    }
}

/// 本机跑这个槽位时用的那个模型，此刻能不能用。
pub(crate) fn assignment_readiness(
    store: &ModelStore,
    slot: &str,
    target: Option<&str>,
    required_capability: &str,
) -> &'static str {
    let Some(target) = target else {
        return "unresolved";
    };
    let Some(entry) = store.entry(target) else {
        return "missing";
    };
    if entry.status != "installed" && entry.status != "bundled" {
        return "missing";
    }
    if !entry
        .effective_capabilities
        .iter()
        .any(|capability| capability == required_capability)
    {
        return "incompatible";
    }
    if slot == "default_embedding" && !embed::assignment_target_supported(target) {
        return "profile_unverified";
    }
    "ready"
}

/// 装着且声明了这项能力的本机模型（导入卡片的逐文件模型，PRD-05-003）。
pub(crate) fn installed_with_capability(entry: &ModelEntryDto, capability: &str) -> bool {
    (entry.status == "installed" || entry.status == "bundled")
        && entry
            .effective_capabilities
            .iter()
            .any(|declared| declared == capability)
}

/// 用户能改的槽位：`(设置键, 所需能力)`。
fn writable_assignment(slot: &str) -> Result<(&'static str, &'static str), String> {
    match assignment_meta(slot) {
        Some((Some(key), _, capability)) => Ok((key, capability)),
        _ => Err(format!("MODEL_ASSIGNMENT_SLOT_UNKNOWN: {slot}")),
    }
}

/// 每个本机模型此刻担着哪些槽位：清单标「使用中」、首页与对话页取本机模型名都读它。
/// 只说本机跑的时候用谁，与此刻是不是由服务端执行无关（那归 [`compute_status`]）。
fn slots_by_model(
    settings: &Settings,
    store: &ModelStore,
    installed: &[crate::local_engine::EngineModelRef],
) -> BTreeMap<String, Vec<String>> {
    let mut result: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (slot, _, _, capability) in MODEL_ASSIGNMENT_SLOTS {
        let target = effective_assignment_target_with(settings, installed, slot);
        if assignment_readiness(store, slot, target.as_deref(), capability) == "ready" {
            if let Some(target) = target {
                result.entry(target).or_default().push((*slot).to_owned());
            }
        }
    }
    result
}

/// 「AI 在哪跑」的一次性快照——设置首屏与首启引导**共用同一份事实**。
///
/// 由 Rust 一次算清，而不是前端拿四个设置项自己拼（ADR-003 前端零业务）。
/// 此前「算力在哪」没有名字，谁想知道就各组合一遍 `strict_local` + 登录态 +
/// `api_base` + 转写开关——于是同一件事在不同界面上说法不同，而没有任何东西会变红。
#[derive(Debug, Clone, serde::Serialize, specta::Type)]
pub struct ComputeStatusDto {
    /// 算力此刻落在哪。
    pub location: crate::cloud::ComputeLocation,
    /// 三条能力此刻的**有效执行位置 + 为什么是它 + 从哪儿改**（ADR-059 ④）。
    ///
    /// 取代此前的三个布尔（`chat_on_server` / `embedding_on_server` /
    /// `transcription_on_server`）。布尔只说得出「在不在服务端」，而同一个「在这台设备」
    /// 背后有四种互不相同的原因与四种不同的下一步动作；用户于是只能逐个槽位去翻设置，
    /// 才能发现是自己某次钉的。同一事实不留两种表示（ADR-046）。
    pub routes: Vec<ComputeRouteDto>,
    /// 每条能力在本机跑时用哪个模型、此刻能不能用。
    pub local_candidates: Vec<LocalCandidateDto>,
    /// `managed_service` / `on_device`。
    /// 前端据此选择展示文案，不得再从本机模型目录推断当前执行路径。
    pub chat_route_kind: ChatRouteKind,
    /// 服务端转写此刻为什么用不了；`None` = 能用，同意项可以勾。
    ///
    /// 结论连同原因一起下发：界面按原因换说明，不拿 `signed_in` + `location` 自己拼（ADR-003）。
    pub transcription_server_blocker: Option<TranscriptionServerBlocker>,
    /// 此刻该不该问一次「要用云端转写吗」（ADR-187 ⑤ / PRD-04-070）：登录成功后的账户页与
    /// 第一次录音时的面板读的是这同一个布尔，应答走 `compute_resolve_transcription_offer`。
    /// 同意本身不变（ADR-038 ④）：不答 = 没同意 = 音频不外发。
    pub transcription_offer: bool,
    /// 运行方式此刻实际生效的档（`local` / `auto` / `cloud` / `custom`）：套餐没开「云端」时与
    /// 设置里存的那个可以不同。
    pub mode: String,
    /// 「云端」「自定义」两档能不能选。
    pub cloud_modes: CloudModesAvailability,
    /// 云端额度用完的那几类；空 = 都还能用。
    pub exhausted: Vec<ComputeExhaustedDto>,
    /// 连着的服务端一个上游都没登记（ADR-041 ①）：卡头如实说「尚未配置算力，在本机运行」，
    /// 而不是「请求发往服务端」。
    pub server_setup_incomplete: bool,
}

/// 「云端」「自定义」两档此刻能不能选（ADR-193 ①）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum CloudModesAvailability {
    Available,
    /// 没连服务端（未登录 / 严格本地）。
    NoServer,
    /// 套餐没开。
    NotInPlan,
}

/// 一类能力的云端额度用完了：为什么、什么时候自己恢复。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Type)]
pub struct ComputeExhaustedDto {
    /// `text` / `transcription`。
    pub group: String,
    /// `quota` / `spend_cap` / `free_quota_withheld`。
    pub reason: String,
    /// RFC 3339；`None` = 不会自己恢复。
    pub resets_at: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum ChatRouteKind {
    ManagedService,
    OnDevice,
}

/// 服务端转写此刻用不了的原因（见 [`ComputeStatusDto::transcription_server_blocker`]）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Type)]
#[serde(rename_all = "snake_case")]
pub enum TranscriptionServerBlocker {
    /// 没有服务端可言（未登录 / 严格本地）。
    NoServer,
    /// 运行方式选了「本机」。
    LocalMode,
    /// 这台服务端没给转写配上游（ADR-041 ①）。
    ServerNotConfigured,
    /// 云端转写额度用完（ADR-193 ③）。
    QuotaExhausted,
}

/// 此刻**对话能力**的真实算力落点；上下文窗、模型推荐与本机就绪提醒都必须问这一个事实。
pub(crate) fn current_chat_compute_location(
    app: &tauri::AppHandle,
    state: &tauri::State<'_, AppState>,
) -> crate::cloud::ComputeLocation {
    let availability = crate::cloud::evaluate_for(app);
    let connected = chat_compute_location(availability, &state.cloud_server());
    // 连着服务端、但对话此刻按运行方式或额度在本机跑：窗、就绪提醒与推荐都按本机说。
    if connected.is_server()
        && !llm_capability_on_server(app, state, "chat", luna_core::ComputeTask::Interactive)
    {
        return crate::cloud::ComputeLocation::OnDevice;
    }
    connected
}

/// 对话连着哪台服务端：登录了哪台就是哪台，未登录或严格本地为本机。
#[must_use]
pub(crate) fn chat_compute_location(
    availability: crate::cloud::CloudAvailability,
    server: &crate::cloud::ServerRef,
) -> crate::cloud::ComputeLocation {
    let endpoint = compute_endpoint_source(availability, server);
    crate::cloud::compute_location(availability, &endpoint)
}

/// 一项文本生成能力（对话 / 摘要 / 改写…）此刻是不是交给服务端跑——设置页算力卡与任务前预估
/// （PRD-13-040 ②，`ipc::estimate`）问的同一个问题，判据只此一份。
///
/// 去向问 [`luna_core::ComputePolicy::placement`]，与 Router 同一个函数；这里只补上装配事实：端点是
/// 不是服务端、本机有没有腿、服务端肯不肯跑这一项。
pub(crate) fn llm_leg_on_server(
    endpoint: &crate::cloud::ComputeEndpoint,
    placement: luna_core::Placement,
    local_leg: bool,
    server_serves: bool,
) -> bool {
    use luna_core::Placement;
    endpoint.is_server()
        && server_serves
        && match placement {
            Placement::LocalOnly => false,
            Placement::LocalFirst => !local_leg,
            Placement::CloudFirst => true,
        }
}

/// 同 [`llm_leg_on_server`]，从运行态取齐输入（门控、端点、本机腿、组织开放清单）。
///
/// 本机腿 = 默认对话档解析得出本机模型；翻译另算上为短翻译装配的专用翻译模型——
/// 与 `register_llm_provider` / `refresh_realtime_llm_provider` 同一判据。
pub(crate) fn llm_capability_on_server(
    app: &tauri::AppHandle,
    state: &AppState,
    capability: &str,
    task: luna_core::ComputeTask,
) -> bool {
    let placement = state
        .compute_policy(&state.settings_snapshot())
        .placement(task);
    llm_legs(app, state, capability, placement).1
}

/// 这项文本能力此刻本机与服务端都做得了。
pub(crate) fn local_and_server_both_ready(
    app: &tauri::AppHandle,
    state: &AppState,
    capability: &str,
) -> bool {
    llm_legs(app, state, capability, luna_core::Placement::CloudFirst) == (true, true)
}

/// （本机有没有能做它的模型，按这个去向是不是由服务端做）。
fn llm_legs(
    app: &tauri::AppHandle,
    state: &AppState,
    capability: &str,
    placement: luna_core::Placement,
) -> (bool, bool) {
    let settings = state.settings_snapshot();
    let availability = crate::cloud::evaluate_for(app);
    let server = state.cloud_server();
    let endpoint = compute_endpoint_source(availability, &server);
    let installed = state.engine_models_snapshot();
    let local_leg = crate::ipc::local_llm_for_slot(&settings, &installed, "default_llm").is_some()
        || (capability == "translate"
            && crate::ipc::short_task_translator(&installed, availability, &server).is_some());
    let on_server = llm_leg_on_server(
        &endpoint,
        placement,
        local_leg,
        state.server_serves(capability),
    );
    (local_leg, on_server)
}

/// 算力的去向可能变了（额度状态、本机忙不忙）：算力卡与状态栏据此重取。
#[derive(Debug, Clone, Serialize, Deserialize, Type, tauri_specta::Event)]
#[tauri_specta(event_name = "compute://changed")]
pub struct ComputeStatusChanged {}

pub(crate) fn emit_compute_status_changed(app: &tauri::AppHandle) {
    use tauri_specta::Event as _;
    let _ = ComputeStatusChanged {}.emit(app);
}

/// 算力卡上「翻译与措辞（短文本）」那一格的能力名（ADR-187 ⑤）。
const SHORT_TEXT_ROUTE: &str = "short_text";

/// 一条能力此刻的执行位置与理由（ADR-059 ④）。只把已经算出来的答案翻译成一句用户读得懂的理由，
/// 不引入第二套判定。
fn compute_route(
    settings: &Settings,
    policy: &luna_core::ComputePolicy,
    endpoint: &crate::cloud::ComputeEndpoint,
    capability: &str,
    on_server: bool,
    local_leg: bool,
    offer: crate::ipc::ServerOffer,
) -> ComputeRouteDto {
    use crate::ipc::ServerOffer;
    use luna_core::{ComputeMode, ComputeTask, Placement, RouteReason};
    // 转写另需 ADR-038 的单独同意，那由 `on_server` 回答；这里只问端点是不是服务端、
    // 以及服务端肯不肯跑这项能力（部署配没配上游 ADR-041 ①、组织开没开放 R4b）。
    let server_can_serve = endpoint.is_server() && offer == ServerOffer::Serves;
    let placement = match capability {
        "chat" => policy.placement(ComputeTask::Interactive),
        SHORT_TEXT_ROUTE => policy.placement(ComputeTask::Quick),
        // 向量默认本机（ADR-187 ⑦），只有「云端」把它也交出去。
        "embedding" => match policy.effective_mode() {
            ComputeMode::Local => Placement::LocalOnly,
            ComputeMode::Cloud => Placement::CloudFirst,
            ComputeMode::Auto | ComputeMode::Custom => Placement::LocalFirst,
        },
        _ if policy.mode == ComputeMode::Local => Placement::LocalOnly,
        _ => Placement::CloudFirst,
    };
    let kept_local = placement == Placement::LocalOnly;
    // 因本机忙改走了服务端，平常仍是先在本机。
    let strained = match capability {
        "chat" => policy.diverted(ComputeTask::Interactive),
        SHORT_TEXT_ROUTE => policy.diverted(ComputeTask::Quick),
        _ => None,
    }
    .filter(|reason| *reason != RouteReason::QuotaExhausted);
    let prefers_local = placement == Placement::LocalFirst || strained.is_some();
    // 顺序即优先级，与 Router 一致：隐私闸 > 额度 > 运行方式 > 转写同意 > 连上即用。
    let reason = if settings.strict_local() {
        ComputeRouteReason::StrictLocal
    } else if endpoint.is_server() && offer == ServerOffer::NotConfigured {
        ComputeRouteReason::ServerNotConfigured
    } else if endpoint.is_server() && offer == ServerOffer::NotAllowed {
        ComputeRouteReason::ServerNotAllowed
    } else if endpoint.is_server()
        && offer == ServerOffer::Exhausted
        && policy.mode != ComputeMode::Local
    {
        ComputeRouteReason::QuotaExhausted
    } else if on_server {
        if prefers_local && !local_leg {
            ComputeRouteReason::TaskLocalUnavailable
        } else if let Some(reason) = strained {
            if reason == RouteReason::Heat {
                ComputeRouteReason::DeviceHot
            } else {
                ComputeRouteReason::DeviceLowPower
            }
        } else if prefers_local && capability == "embedding" {
            // 本机有模型却仍在服务端：只剩「这个库的索引建在服务端」这一种。
            ComputeRouteReason::IndexOnServer
        } else {
            ComputeRouteReason::ServerDefault
        }
    } else if kept_local && endpoint.is_server() {
        ComputeRouteReason::ModeLocal
    } else if prefers_local && server_can_serve {
        ComputeRouteReason::TaskLocal
    } else if capability == "transcription" && server_can_serve {
        // 转写没上服务端，唯一的原因就是那次同意还没给。
        ComputeRouteReason::NeedsConsent
    } else if server_can_serve {
        ComputeRouteReason::ServerDefault
    } else if matches!(endpoint, crate::cloud::ComputeEndpoint::OnDevice) {
        ComputeRouteReason::DevicePolicy
    } else {
        ComputeRouteReason::ServerUnavailable
    };
    ComputeRouteDto {
        capability: capability.to_owned(),
        location: if on_server {
            ModelExecutionLocation::Server
        } else {
            ModelExecutionLocation::Device
        },
        reason,
    }
}

/// 本机对话模型的两种用法：`chat`（默认对话槽）与 `translate`（实时翻译槽，没装专用翻译模型时与
/// 默认对话槽是同一个）。
fn local_llm_candidate(
    capability: &str,
    engine_tripped: bool,
    store: &ModelStore,
    target: Option<String>,
) -> LocalCandidateDto {
    let model_name = target
        .as_deref()
        .and_then(|target| store.entry(target))
        .map(|entry| entry.name);
    let slot = if capability == "translate" {
        "realtime_llm"
    } else {
        "default_llm"
    };
    let readiness = match assignment_readiness(store, slot, target.as_deref(), capability) {
        // 模型装着、引擎却熔断了：不是「未安装」——把它说成缺模型会把用户带去重新下载，
        // 而真正的动作是看引擎为什么起不来（「设置 › AI」的「高级」里有原因与重启）。
        "ready" if engine_tripped => LocalCandidateReadiness::RuntimeUnavailable,
        "ready" => LocalCandidateReadiness::Ready,
        _ => LocalCandidateReadiness::ModelMissing,
    };
    LocalCandidateDto {
        capability: capability.to_owned(),
        model_name,
        readiness,
    }
}

fn local_transcription_candidate(local_weight: Option<&std::path::Path>) -> LocalCandidateDto {
    LocalCandidateDto {
        capability: "transcription".to_owned(),
        model_name: local_weight.map(crate::ipc::processing::model_display_name),
        readiness: if local_weight.is_some() {
            LocalCandidateReadiness::Ready
        } else {
            LocalCandidateReadiness::ModelMissing
        },
    }
}

fn local_embedding_candidate(
    endpoint: &crate::cloud::ComputeEndpoint,
    task_local: bool,
    engine_tripped: bool,
    store: &ModelStore,
    target: Option<String>,
) -> LocalCandidateDto {
    // 嵌入不参与自动换腿：连着服务端而向量没有默认落在本机（`task_local`，ADR-187 ⑦）时由服务端
    // 产出——不能因为设备策略能给出 bge-m3 就把它说成「本机已配置」。
    if !task_local && endpoint.is_server() {
        return LocalCandidateDto {
            capability: "embedding".to_owned(),
            model_name: None,
            readiness: LocalCandidateReadiness::NotApplicable,
        };
    }

    let model_name = target
        .as_deref()
        .and_then(|target| store.entry(target))
        .map(|entry| entry.name);
    let readiness =
        match assignment_readiness(store, "default_embedding", target.as_deref(), "embed") {
            // 同对话：装着而引擎熔断 = 运行时不可用，不是没装。
            "ready" if engine_tripped => LocalCandidateReadiness::RuntimeUnavailable,
            "ready" => LocalCandidateReadiness::Ready,
            _ => LocalCandidateReadiness::ModelMissing,
        };
    LocalCandidateDto {
        capability: "embedding".to_owned(),
        model_name,
        readiness,
    }
}

/// 设置首屏与首启引导共用的算力状态。
#[tauri::command]
#[specta::specta]
pub(crate) fn compute_status(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<ComputeStatusDto, String> {
    let settings = state.settings_snapshot();
    // 门控与状态共用同一套判据——各算一遍必然有一天两处说不一样的话。
    let availability = crate::cloud::evaluate_for(&app);
    let endpoint = compute_endpoint_source(availability, &state.cloud_server());
    let mut policy = state.compute_policy(&settings);
    // 「前面还有一件」转眼就过，不写进一张取一次就停在那里的卡片。
    policy.busy = policy.strained();
    let local_only = policy.mode == luna_core::ComputeMode::Local;
    // 本机对话腿存不存在，与 `register_llm_provider` 同一判据：有效分配解析得出本机对话目标。
    // 有这条腿时本机优先的策略才改得了去向；没有它，Router 手里只有服务端那一个候选。
    let local_chat_leg =
        crate::ipc::local_llm_for_slot(&settings, &state.engine_models_snapshot(), "default_llm")
            .is_some();
    // 账户所在组织开放了哪几项（R4b）：没开放的一律在本机跑，与 Provider 装配同一份清单。
    let chat_offer = state.server_offer("chat");
    let embed_offer = state.server_offer("embed");
    let transcribe_offer = state.server_offer("transcribe");
    let serves_chat = chat_offer == crate::ipc::ServerOffer::Serves;
    let serves_transcribe = transcribe_offer == crate::ipc::ServerOffer::Serves;
    let chat_on_server = llm_leg_on_server(
        &endpoint,
        policy.placement(luna_core::ComputeTask::Interactive),
        local_chat_leg,
        serves_chat,
    );
    // 与装配同一个判据（`embedding_uses_server`）：它已含组织开放清单与库的索引身份。
    let embedding_assembled_on_server =
        crate::ipc::embed::embedding_uses_server(&state, &settings, &endpoint);
    let embedding_on_server = embedding_assembled_on_server
        && !local_only
        && embed_offer == crate::ipc::ServerOffer::Serves;
    let local_embed_leg = crate::ipc::embed::local_embedding_installed(&state);
    // 连着服务端、没人显式选过，而向量落在本机：本机那个模型就是此刻的执行者。
    let embedding_task_local = local_embed_leg && !embedding_assembled_on_server;
    let location = crate::cloud::compute_location(availability, &endpoint);
    // 兜底模型问的是「装配**会**用哪一个」，不是「此刻装了哪一个」——故直接问装配
    // 的输入（`desired_stream_asr_shape`，纯函数），而不是问已装的 Provider。ASR 是懒加载
    // 的：冷启动到首次转写之间它恒为 `None`，问它会把随包 tiny 说成用户的兜底档，录一次音
    // 之后说法又变。服务端形态下退到随包模型这一档也在那个函数里（ADR-038 ⑤），
    // 在这里再写一遍就是第二处判据，迟早与装配分叉。
    let root = state.models_root(&app);
    let local_weight = state.desired_stream_asr_shape(&settings, &root).local;
    // `compute_status` 不主动探测/联网；运行态用最近一次启动或模型页探测的快照。这既不把
    // 设置渲染变成网络动作，也保留「问不到运行时」与「确认一个都没装」的事实差别。
    let local_store = ModelStore::load(root.clone());
    let engine_tripped = state.local_engine_tripped();
    let local_candidates = vec![
        local_llm_candidate(
            "chat",
            engine_tripped,
            &local_store,
            state.effective_assignment(&settings, "default_llm"),
        ),
        local_llm_candidate(
            "translate",
            engine_tripped,
            &local_store,
            state.effective_assignment(&settings, "realtime_llm"),
        ),
        local_embedding_candidate(
            &endpoint,
            embedding_task_local,
            engine_tripped,
            &local_store,
            state.effective_assignment(&settings, "default_embedding"),
        ),
        local_transcription_candidate(local_weight.as_deref()),
    ];
    let transcription_on_server =
        location.is_server() && server_transcription_allowed(&settings) && serves_transcribe;
    let chat_route = compute_route(
        &settings,
        &policy,
        &endpoint,
        "chat",
        chat_on_server,
        local_chat_leg,
        chat_offer,
    );
    let mut routes = vec![chat_route];
    // 短的翻译与措辞单列（ADR-187 ⑤）：只在它与对话那一格去向不同、或本机缺它要的模型时出现。
    // 没连服务端或严格本地时，两格是同一句话。
    if policy.placement_at_rest(luna_core::ComputeTask::Quick)
        != policy.placement_at_rest(luna_core::ComputeTask::Interactive)
        && endpoint.is_server()
        && !settings.strict_local()
    {
        let translate_offer = state.server_offer("translate");
        let short_leg = local_chat_leg
            || crate::ipc::short_task_translator(
                &state.engine_models_snapshot(),
                availability,
                &state.cloud_server(),
            )
            .is_some();
        routes.push(compute_route(
            &settings,
            &policy,
            &endpoint,
            SHORT_TEXT_ROUTE,
            llm_leg_on_server(
                &endpoint,
                policy.placement(luna_core::ComputeTask::Quick),
                short_leg,
                translate_offer == crate::ipc::ServerOffer::Serves,
            ),
            short_leg,
            translate_offer,
        ));
    }
    routes.extend([
        compute_route(
            &settings,
            &policy,
            &endpoint,
            "embedding",
            embedding_on_server,
            local_embed_leg,
            embed_offer,
        ),
        compute_route(
            &settings,
            &policy,
            &endpoint,
            "transcription",
            transcription_on_server,
            local_weight.is_some(),
            transcribe_offer,
        ),
    ]);
    let bucket = if endpoint.is_server() {
        luna_cloud::config::server_bucket(endpoint.url())
    } else {
        String::new()
    };
    let transcription_blocker =
        transcription_server_blocker(location, local_only, transcribe_offer);
    let transcription_offer = transcription_offer_due(
        transcription_blocker,
        transcribe_offer,
        remote_asr_available(&settings),
        &bucket,
        &settings
            .get_str("compute.handover_transcription_asked_for")
            .unwrap_or_default(),
    );
    Ok(ComputeStatusDto {
        location,
        routes,
        local_candidates,
        chat_route_kind: if chat_on_server {
            ChatRouteKind::ManagedService
        } else {
            ChatRouteKind::OnDevice
        },
        transcription_server_blocker: transcription_blocker,
        transcription_offer,
        mode: policy.effective_mode().as_str().to_owned(),
        cloud_modes: if !endpoint.is_server() {
            CloudModesAvailability::NoServer
        } else if policy.account.cloud_modes == Some(false) {
            CloudModesAvailability::NotInPlan
        } else {
            CloudModesAvailability::Available
        },
        exhausted: exhausted_groups(&crate::cloud::compute_facts(&app)),
        server_setup_incomplete: location.is_server() && state.server_setup_incomplete(),
    })
}

fn exhausted_groups(facts: &luna_cloud::usage::ComputeFacts) -> Vec<ComputeExhaustedDto> {
    [
        ("text", facts.account.text_exhausted, &facts.text_resets_at),
        (
            "transcription",
            facts.account.transcription_exhausted,
            &facts.transcription_resets_at,
        ),
    ]
    .into_iter()
    .filter_map(|(group, reason, resets_at)| {
        let reason = match reason? {
            luna_core::ExhaustedReason::Quota => "quota",
            luna_core::ExhaustedReason::SpendCap => "spend_cap",
            luna_core::ExhaustedReason::FreeQuotaWithheld => "free_quota_withheld",
        };
        Some(ComputeExhaustedDto {
            group: group.to_owned(),
            reason: reason.to_owned(),
            resets_at: resets_at.clone(),
        })
    })
    .collect()
}

/// 「试跑一次」的结果（ADR-126 第 8 条）。
#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SelfCheckResultDto {
    /// 跑通了没有。
    pub ok: bool,
    /// **实际**执行者的展示名（「Lunarca 云」/「本地 Whisper」…）。
    ///
    /// 由 Rust 从 Provider 描述符取，前端不从 id 猜——这一格的全部价值就是「说的那台
    /// 与真跑的那台是不是同一台」，让前端去翻译 id 等于把判据交回给猜。
    pub executed_by: Option<String>,
    /// 这一次在哪跑的（`device` / `local_service` / `cloud`）。与算力卡三格同一组取值。
    pub location: Option<String>,
    /// 端到端耗时（毫秒）——含排队。它回答的是「这条路此刻有多快」。
    pub duration_ms: u32,
    /// 失败的稳定错误码；成功恒为 `None`。前端翻成人话，**绝不裸显**（TDD-15 §4.3）。
    pub error_code: Option<String>,
}

/// 自检等多久算超时。
///
/// 端点不可达时 Provider 自己会超时收尾，但那条超时按「一次真实任务」定，可能长达一分钟；
/// 用户点的是一颗「试一下」，等到那时他早已认定这颗按钮坏了。超时本身也是一个答案。
const SELF_CHECK_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 「试跑一次」：走**同一条主干**发一个最小真实任务，如实回报谁跑的、多久、失败在哪
/// （ADR-126 第 8 条）。
///
/// # 为什么是一次真任务而不是一次探测
///
/// 「连接服务端」那一步的「测试连接」探的是控制面（`/healthz` 那一档）——它答得了
/// 「这台机器在不在」，答不了「对话真的跑得通吗」：鉴权、额度、模型分配、本机运行时
/// 是否就绪，全都不在那条路上。配置到第一次真用之间此前没有任何验证点，而第一次真用
/// 往往发生在用户正要做事的时候。
///
/// **走 `AIProvider + JobQueue`**（ADR-001 不另起调用栈）：于是它与真实任务共享路由、
/// 凭据、降级与记账——自检通过意味着真任务也通过，这正是它存在的理由。代价是它会在
/// 执行记录里留下一条（`JobOrigin::SelfCheck`），那是**有意**的：用户能在账上看到自己
/// 点过这一次。
///
/// 两个时机：用户改完「在哪里运行」之后试跑一次，与诊断里手动点。进入页面、启动与后台都不跑
/// （ADR-037 默认零云网络行为不变）。
#[tauri::command]
#[specta::specta]
pub(crate) async fn compute_self_check(
    state: tauri::State<'_, AppState>,
) -> Result<SelfCheckResultDto, String> {
    use luna_core::{Job, JobEvent, JobKind, JobOrigin, Lang, TextRef};
    use luna_jobqueue::JobSink;

    let started = std::time::Instant::now();
    // 最小的一次真实文本任务：三种落点都跑得了，token 消耗可忽略。
    let job = Job::new(
        JobKind::Translate {
            text: TextRef::Inline("Hello".to_owned()),
            source: None,
            target: Lang::from("zh"),
            instruction: None,
            template: None,
        },
        JobOrigin::SelfCheck,
    );
    let mut handle = state.queue_handle().submit(job);
    let registry = std::sync::Arc::clone(&state.provider_registry);
    let outcome = tokio::time::timeout(SELF_CHECK_TIMEOUT, async move {
        loop {
            let Some(event) = handle.recv().await else {
                // 通道提前关闭：队列已收尾而没有给出终态，这本身就是"没跑通"。
                return (false, None, None);
            };
            match event {
                JobEvent::Finished(result) => {
                    let descriptor = registry
                        .get(&result.provider_id)
                        .map(|provider| provider.descriptor());
                    return (
                        true,
                        descriptor.as_ref().map(|d| d.display_name.clone()),
                        descriptor.map(|d| d.location.as_str().to_owned()),
                    );
                }
                JobEvent::Failed(error) => return (false, Some(error.code().to_owned()), None),
                JobEvent::Cancelled => return (false, None, None),
                _ => {}
            }
        }
    })
    .await;

    #[allow(clippy::cast_possible_truncation)]
    let duration_ms = started.elapsed().as_millis().min(u128::from(u32::MAX)) as u32;
    Ok(match outcome {
        Ok((true, executed_by, location)) => SelfCheckResultDto {
            ok: true,
            executed_by,
            location,
            duration_ms,
            error_code: None,
        },
        // 失败那一支把错误码放在第二格（见上面的 `JobEvent::Failed`）。
        Ok((false, error_code, _)) => SelfCheckResultDto {
            ok: false,
            executed_by: None,
            location: None,
            duration_ms,
            error_code,
        },
        Err(_) => SelfCheckResultDto {
            ok: false,
            executed_by: None,
            location: None,
            duration_ms,
            // 超时是一个答案，不是"没结果"：它与"端点拒绝"指向完全不同的下一步。
            error_code: Some("SELF_CHECK_TIMEOUT".to_owned()),
        },
    })
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn list_models(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<ModelEntryDto>, String> {
    let store = ModelStore::load(state.models_root(&app));
    let settings = state.settings_snapshot();
    Ok(store.list_with_assignments(&slots_by_model(
        &settings,
        &store,
        &state.engine_models_snapshot(),
    )))
}

/// 本机模型清单的一致快照：条目（含是否适合这台电脑）与存储。
#[tauri::command]
#[specta::specta]
pub(crate) async fn model_management_snapshot(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<ModelManagementSnapshotDto, String> {
    let store = ModelStore::load(state.models_root(&app));
    let settings = state.settings_snapshot();
    let mut models = store.list_with_assignments(&slots_by_model(
        &settings,
        &store,
        &state.engine_models_snapshot(),
    ));
    let location = current_chat_compute_location(&app, &state);
    let second_pass = state.second_pass_models();
    let hardware = tokio::task::spawn_blocking(move || {
        crate::hardware::probe(location, second_pass.as_deref())
    })
    .await
    .map_err(|error| format!("设备能力探测任务失败：{error}"))?;
    // 每种落点都有本机 LLM 主力或最小兜底推荐；推荐清单不再用 `None` 隐藏云端用户的
    // 本地备用模型。
    let recommended = [
        hardware.recommended_asr_model_id,
        hardware.recommended_llm_model.as_str(),
        DEVICE_POLICY_EMBED,
    ];
    for model in &mut models {
        let enough_memory = model
            .estimated_memory_bytes
            .map(|required| hardware.memory_bytes >= required);
        model.device_fit = match enough_memory {
            Some(false) => "insufficient",
            // 推荐清单里的条目都是模型库 id（`whisper-small-ggml` / `bge-m3-q8_0-gguf`），
            // id 全等即推荐。
            Some(true) if recommended.iter().any(|target| *target == model.id) => "recommended",
            Some(true) => "supported",
            None => "unknown",
        }
        .to_owned();
    }
    Ok(ModelManagementSnapshotDto {
        storage: store.storage_info(),
        models,
    })
}

/// 归随包推理引擎跑的模型（目录里的 GGUF 与导入的 GGUF）。
fn runs_on_local_engine(model_id: &str) -> bool {
    remote_model_spec(model_id).is_some_and(|spec| spec.gguf.is_some())
        || model_id.starts_with(crate::model_import::IMPORTED_PREFIX)
}

/// 有任务在跑、现在不能删（PRD-10-013）。GGUF 按整个引擎认：删任何一个都会让引擎重新编排、
/// 打断在途请求，哪怕那个请求用的是另一个模型。
fn model_busy(store: &ModelStore, model_id: &str, engine_busy: bool) -> bool {
    if runs_on_local_engine(model_id) {
        engine_busy
    } else {
        store.in_use(model_id)
    }
}

/// 删除计划。正在用的也能删：选过它的那一项随删除清空，回到应用自己挑（[`execute_delete_model`]）。
pub(crate) fn delete_plan_for(
    store: &ModelStore,
    model_id: &str,
    engine_busy: bool,
) -> Result<ModelDeletePlanDto, String> {
    let entry = store
        .entry(model_id)
        .ok_or_else(|| format!("MODEL_NOT_FOUND: {model_id}"))?;
    let blocking_reason = if entry.status == "bundled" {
        Some("MODEL_BUNDLED_NOT_DELETABLE".to_owned())
    } else if entry.status != "installed" {
        Some("MODEL_NOT_INSTALLED".to_owned())
    } else if model_busy(store, model_id, engine_busy) {
        Some("MODEL_BUSY".to_owned())
    } else {
        None
    };
    Ok(ModelDeletePlanDto {
        plan_id: uuid::Uuid::now_v7().to_string(),
        model_id: entry.id,
        name: entry.name,
        release_bytes: entry.on_disk_bytes.or(entry.est_on_disk_bytes),
        permanent: true,
        can_delete: blocking_reason.is_none(),
        blocking_reason,
        runtime_digest: entry.runtime_digest,
    })
}

/// 只读删除计划；永久删除前必须先把释放空间呈现给用户。
#[tauri::command]
#[specta::specta]
pub(crate) async fn plan_delete_model(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<ModelDeletePlanDto, String> {
    let store = ModelStore::load(state.models_root(&app));
    let plan = delete_plan_for(&store, &model_id, state.local_engine().busy())?;
    if plan.can_delete {
        let mut plans = state
            .model_delete_plans
            .lock()
            .map_err(|_| "模型删除计划锁中毒".to_owned())?;
        plans.retain(|_, existing| existing.model_id != plan.model_id);
        plans.insert(plan.plan_id.clone(), plan.clone());
    }
    Ok(plan)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn start_delete_model(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    plan_id: String,
) -> Result<(), String> {
    let planned = state
        .model_delete_plans
        .lock()
        .map_err(|_| "模型删除计划锁中毒".to_owned())?
        .remove(&plan_id)
        .ok_or_else(|| coded_error(&app, "MODEL_PLAN_NOT_FOUND", "model-plan-not-found-delete"))?;
    let store = ModelStore::load(state.models_root(&app));
    let current = delete_plan_for(&store, &planned.model_id, state.local_engine().busy())?;
    // 确认卡打开之后才开始的任务，也要说清是它挡着。
    if current.blocking_reason.as_deref() == Some("MODEL_BUSY") {
        return Err(coded_error(&app, "MODEL_BUSY", "model-busy"));
    }
    if !current.can_delete
        || current.runtime_digest != planned.runtime_digest
        || current.release_bytes != planned.release_bytes
    {
        return Err(coded_error(
            &app,
            "MODEL_PLAN_STALE",
            "model-plan-stale-assignment",
        ));
    }
    execute_delete_model(&app, &state, &planned.model_id).await
}

async fn execute_delete_model(
    app: &tauri::AppHandle,
    state: &AppState,
    model_id: &str,
) -> Result<(), String> {
    // 选过它的那一项先清空：槽位不能指着一个已经不在的模型。先清再删，已加载的权重跟着换掉。
    let settings = state.settings_snapshot();
    for (slot, key, ..) in MODEL_ASSIGNMENT_SLOTS {
        if let (Some(key), Some(chosen)) = (key, configured_assignment(&settings, slot)) {
            if chosen == model_id {
                apply_model_assignment(app, state, key, "")?;
            }
        }
    }
    let mut store = ModelStore::load(state.models_root(app));
    store.delete(model_id).map_err(|e| e.to_string())?;
    // GGUF 条目被删 → 引擎按剩下的模型重新编排（没有了就停）。
    if runs_on_local_engine(model_id) {
        crate::local_engine::spawn_reconcile(app);
    }
    // 细分模型被删 → 约定路径不再齐备时立即下线 Provider（诚实无此能力，与热注册对称）。
    if remote_model_spec(model_id)
        .is_some_and(|spec| spec.task == crate::model_store::Task::Diarize)
        && !crate::diarize_provider::SherpaDiarizeProvider::models_present(&state.models_root(app))
    {
        state.provider_registry.remove(&luna_core::ProviderId::from(
            crate::diarize_provider::PROVIDER_ID,
        ));
    }
    Ok(())
}

/// 清除全部本地模型（PRD-09-026「清除全部模型」）：模型库里每一个已安装条目走与逐个
/// 删除**同一条**路径，捆绑模型不动。
/// 返回删除条数。
#[tauri::command]
#[specta::specta]
pub(crate) async fn clear_all_local_models(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<u32, String> {
    let store = ModelStore::load(state.models_root(&app));
    let ids: Vec<String> = store
        .list()
        .into_iter()
        .filter(|entry| entry.status == "installed")
        .map(|entry| entry.id)
        .collect();
    // 先查完再动手：有一个在跑就一个都不删，不留下删到一半的样子。
    let engine_busy = state.local_engine().busy();
    if ids.iter().any(|id| model_busy(&store, id, engine_busy)) {
        return Err(coded_error(&app, "MODEL_BUSY", "model-busy"));
    }
    let mut deleted = 0u32;
    for id in ids {
        execute_delete_model(&app, &state, &id).await?;
        deleted += 1;
    }
    state.evict_asr_caches();
    Ok(deleted)
}

fn persist_model_assignment(state: &AppState, key: &str, target: &str) -> Result<(), String> {
    let spec = setting_spec(key).ok_or_else(|| format!("Unknown setting: {key}"))?;
    if !matches!(
        spec.control,
        luna_config::SettingControl::ModelAssignment { .. }
    ) {
        return Err(coded_error_args_with(
            state.copy(),
            "SETTING_DOMAIN_CONTROL",
            "setting-domain-control-not-a-slot",
            &[("key", key.to_string())],
        ));
    }
    let value = SettingValue::Str(target.to_owned());
    luna_config::validate(spec, &value)
        .map_err(|rejection| format!("{}: {} {}", rejection.code(), key, rejection.reason()))?;
    let mut guard = state
        .settings
        .lock()
        .map_err(|_| "Settings 锁中毒".to_string())?;
    let mut next = guard.clone();
    next.set(key, value);
    persist_device_settings(&next, &state.settings_persistence)?;
    *guard = next;
    Ok(())
}

/// 一次性「要用云端转写吗」的两个出口（ADR-187 ⑤ / PRD-04-070）。
///
/// `use_server = true` → 打开转写同意：与算力卡上那个开关是同一个键、同一条写入路径，外发闸
/// 与 ASR 装配随之对齐；`false` → 什么都不改。两条路都记下「这台服务端已经问过」。
/// 此刻不该问（没连服务端 / 服务端不跑转写 / 已同意 / 已问过）时整条是空操作——音频外发的
/// 同意不能被一次过期的点击打开。
#[tauri::command]
#[specta::specta]
pub(crate) fn compute_resolve_transcription_offer(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    use_server: bool,
) -> Result<(), String> {
    if !compute_status(app.clone(), state.clone())?.transcription_offer {
        return Ok(());
    }
    let endpoint = compute_endpoint_source(crate::cloud::evaluate_for(&app), &state.cloud_server());
    let bucket = luna_cloud::config::server_bucket(endpoint.url());
    if use_server {
        super::settings::set_setting(
            app.clone(),
            state.clone(),
            "provider.remote_asr_enabled".to_owned(),
            SettingValueDto::Bool(true),
        )?;
    }
    super::settings::set_setting(
        app,
        state,
        "compute.handover_transcription_asked_for".to_owned(),
        SettingValueDto::Str(bucket),
    )?;
    Ok(())
}

/// 模型分配的唯一事务入口：配置落盘与 Provider 刷新必须同成同败。
fn apply_model_assignment(
    app: &tauri::AppHandle,
    state: &AppState,
    key: &str,
    target: &str,
) -> Result<(), String> {
    let previous = state.settings_snapshot().get_str(key).unwrap_or_default();
    persist_model_assignment(state, key, target)?;
    if let Err(apply_error) = refresh_model_assignment_consumers(app, state) {
        let rollback = persist_model_assignment(state, key, &previous)
            .and_then(|()| refresh_model_assignment_consumers(app, state));
        return match rollback {
            Ok(()) => Err(coded_error_args(
                app,
                "MODEL_ASSIGNMENT_APPLY_FAILED",
                "model-assignment-apply-failed",
                &[("error", apply_error.to_string())],
            )),
            Err(rollback_error) => Err(coded_error_args(
                app,
                "MODEL_ASSIGNMENT_ROLLBACK_FAILED",
                "model-assignment-rollback-failed",
                &[
                    ("error", apply_error.to_string()),
                    ("rollback", rollback_error.to_string()),
                ],
            )),
        };
    }
    let _ = (SettingsChanged {
        key: key.to_owned(),
    })
    .emit(app);
    Ok(())
}

fn refresh_model_assignment_consumers(
    app: &tauri::AppHandle,
    state: &AppState,
) -> Result<(), String> {
    // 落点没变（改的是模型），但端点与有效分配仍由装配函数从同一份设置快照解析；
    // 门控结论求一次、三处共用——各求各的迟早在翻严格本地的瞬间读出两个答案。
    let availability = crate::cloud::evaluate_for(app);
    let bearer: Arc<dyn luna_provider::asr_remote::BearerSource> =
        Arc::new(crate::cloud_bearer::CloudBearer::new(app.clone()));
    state.register_llm_provider(availability, Arc::clone(&bearer));
    state.refresh_realtime_llm_provider(availability);
    // 嵌入与对话共用同一台服务端、同一份账户会话。
    refresh_embed_provider(state, availability, bearer);
    // ASR 遵循懒加载纪律（providers.rs 顶注同一句话）：未加载 → 首个任务经
    // `ensure_asr_provider_ready` 按新分配读权重；已加载 → 只在解析路径**真的变化**时
    // 热替换（正在用的表面立刻切到新权重）。绝不为一次 LLM/嵌入分配顺手重读几百 MB
    // whisper 权重——那会把每次改分配都变成秒级的命令线程阻塞。
    state.refresh_asr_assembly(app)?;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        crate::local_engine::admit_chosen_chat(&app).await;
        chat::refresh_chat_context_window(&app).await;
    });
    Ok(())
}

/// 分配一个已就绪且能力匹配的模型。唯一写入口；路径和模型名解析都留在 Rust。
#[tauri::command]
#[specta::specta]
pub(crate) async fn assign_model(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    slot: String,
    target_id: String,
) -> Result<(), String> {
    let (key, required_capability) = writable_assignment(&slot)?;
    let store = ModelStore::load(state.models_root(&app));
    let readiness = assignment_readiness(&store, &slot, Some(&target_id), required_capability);
    if readiness != "ready" {
        return Err(coded_error_args(
            &app,
            "MODEL_ASSIGNMENT_NOT_READY",
            "model-assignment-not-ready",
            &[
                ("slot", slot.to_string()),
                ("capability", required_capability.to_string()),
                ("readiness", readiness.to_string()),
            ],
        ));
    }
    apply_model_assignment(&app, &state, key, &target_id)
}

const MODEL_INSTALL_FREE_SPACE_RESERVE: u64 = 512 * 1024 * 1024;

pub(crate) fn available_space_for(path: &Path) -> Option<u64> {
    let mut candidate = path;
    while !candidate.exists() {
        candidate = candidate.parent()?;
    }
    fs4::available_space(candidate).ok()
}

pub(super) fn install_plan_for(
    state: &AppState,
    root: &Path,
    store: &ModelStore,
    model_id: &str,
) -> Result<ModelInstallPlanDto, String> {
    let mut entry = store
        .entry(model_id)
        .ok_or_else(|| format!("MODEL_NOT_FOUND: {model_id}"))?;
    // 加速编码器随权重一起下（[`spawn_coreml_prepare`]），体积要算进确认卡。
    if let Some(encoder) = missing_coreml_encoder(root, model_id) {
        let extra = encoder.size_bytes as f64;
        entry.update_size_bytes = entry.update_size_bytes.map(|bytes| bytes + extra);
        entry.size_bytes = entry.size_bytes.map(|bytes| bytes + extra);
        entry.est_on_disk_bytes = entry.est_on_disk_bytes.map(|bytes| bytes + extra);
    }
    let luna_managed = entry.managed_by == "LunaManaged";
    let available = luna_managed.then(|| available_space_for(root)).flatten();
    let requires_reindex = remote_model_spec(model_id)
        .is_some_and(|spec| spec.task == crate::model_store::Task::Embed);
    let mut plan = install_plan_from_entry(entry, state.strict_local(), available);
    plan.requires_reindex = plan.replaces_installed && requires_reindex;
    Ok(plan)
}

pub(crate) fn install_plan_from_entry(
    entry: ModelEntryDto,
    strict_local_blocked: bool,
    available: Option<u64>,
) -> ModelInstallPlanDto {
    // 有更新的已装条目走同一张卡：下载体积取新版本，「已安装」不再拦。
    let replaces_installed = entry.status == "installed" && entry.update_size_bytes.is_some();
    // 续传：断点已经在盘上，下载量与还需的磁盘空间都扣掉它（P7 真机：继续下载时卡上仍写
    // 完整大小，与旁边「已下 451 MiB」对不上）。
    let resumed = entry.partial_bytes.filter(|bytes| *bytes > 0.0);
    let already = resumed.unwrap_or(0.0);
    let required = entry
        .est_on_disk_bytes
        .or(entry.size_bytes)
        .map(|bytes| (bytes - already).max(0.0));
    let remaining = available
        .zip(required)
        .map(|(free, bytes)| free as f64 - bytes);
    let disk_blocked = available
        .zip(required)
        .is_some_and(|(free, bytes)| free < bytes as u64 + MODEL_INSTALL_FREE_SPACE_RESERVE);
    let blocking_reason =
        if (entry.status == "installed" && !replaces_installed) || entry.status == "bundled" {
            Some("MODEL_ALREADY_INSTALLED".to_owned())
        } else if strict_local_blocked {
            Some("STRICT_LOCAL_BLOCKED".to_owned())
        } else if disk_blocked {
            Some("MODEL_DISK_SPACE_INSUFFICIENT".to_owned())
        } else if entry.status == "unavailable" {
            Some("MODEL_INSTALL_UNAVAILABLE".to_owned())
        } else {
            None
        };
    ModelInstallPlanDto {
        plan_id: uuid::Uuid::now_v7().to_string(),
        model_id: entry.id,
        name: entry.name,
        download_bytes: entry
            .update_size_bytes
            .or(entry.size_bytes)
            .map(|bytes| (bytes - already).max(0.0)),
        resumed_bytes: resumed,
        estimated_on_disk_bytes: entry.est_on_disk_bytes,
        available_bytes: available.map(|bytes| bytes as f64),
        remaining_after_bytes: remaining,
        license_label: entry.license_label,
        strict_local_blocked,
        can_start: blocking_reason.is_none(),
        blocking_reason,
        runtime_digest: entry.runtime_digest,
        replaces_installed,
        requires_reindex: false,
    }
}

/// 只读安装计划：联网、空间、License 与装机代价在开始下载前一次下发。
#[tauri::command]
#[specta::specta]
pub(crate) async fn plan_install_model(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<ModelInstallPlanDto, String> {
    let root = state.models_root(&app);
    let store = ModelStore::load(state.models_root(&app));
    let plan = install_plan_for(&state, &root, &store, &model_id)?;
    if plan.can_start {
        let mut plans = state
            .model_install_plans
            .lock()
            .map_err(|_| "模型安装计划锁中毒".to_owned())?;
        plans.retain(|_, existing| existing.model_id != plan.model_id);
        plans.insert(plan.plan_id.clone(), plan.clone());
    }
    Ok(plan)
}

#[tauri::command]
#[specta::specta]
pub(crate) async fn start_install_model(
    app: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    plan_id: String,
) -> Result<String, String> {
    let planned = state
        .model_install_plans
        .lock()
        .map_err(|_| "模型安装计划锁中毒".to_owned())?
        .remove(&plan_id)
        .ok_or_else(|| coded_error(&app, "MODEL_PLAN_NOT_FOUND", "model-plan-not-found-install"))?;
    let root = state.models_root(&app);
    let store = ModelStore::load(state.models_root(&app));
    let current = install_plan_for(&state, &root, &store, &planned.model_id)?;
    if !current.can_start
        || current.runtime_digest != planned.runtime_digest
        || current.estimated_on_disk_bytes != planned.estimated_on_disk_bytes
    {
        return Err(coded_error(
            &app,
            "MODEL_PLAN_STALE",
            "model-plan-stale-install",
        ));
    }
    execute_install_model(
        &app,
        &state,
        &planned.model_id,
        &luna_core::cancel::TaskCancel::default(),
        &|_| {},
    )
    .await
}

/// 安装编排的暂停外壳（PRD-14-020「可暂停」）：登记取消令牌，把真正的安装 future 与
/// 「令牌被取消」赛跑；令牌先到就**丢弃安装 future**——直连下载的 `.part` 留在暂存目录
/// （已写入的字节是连续的，下次 Range 从文件长度续）。
/// 不改 `ArtifactFetcher` 契约：三种取字节实现（直连 / 制品面 / 云感知）一律适用。
///
/// `cancel` / `on_bytes`：安装是某件队列任务的一步时，取消那件任务就是暂停这次下载，已下字节也报给它。
pub(super) async fn execute_install_model(
    app: &tauri::AppHandle,
    state: &AppState,
    model_id: &str,
    cancel: &luna_core::cancel::TaskCancel,
    on_bytes: &(dyn Fn(u64) + Send + Sync),
) -> Result<String, String> {
    let token = state.begin_model_install(model_id)?;
    cancel.arm(token.clone());
    // 通知里用展示名：`whisper-small-ggml` 是给解析器看的目录 id，不是给用户看的。
    let display_name = remote_model_spec(model_id)
        .map(|spec| spec.name.to_owned())
        .unwrap_or_else(|| model_id.to_owned());
    let outcome = tokio::select! {
        result = execute_install_model_inner(app, state, model_id, on_bytes) => result,
        () = wait_cancelled(&token) => {
            let _ = ModelDownloadProgress {
                model_id: model_id.to_owned(),
                downloaded_bytes: 0.0,
                total_bytes: 0.0,
                done: false,
                paused: true,
            }
            .emit(app);
            Ok(format!("MODEL_DOWNLOAD_PAUSED: {display_name}"))
        }
    };
    state.finish_model_install(model_id);
    outcome
}

/// 令牌被取消即返回；轮询间隔 200ms——暂停不是实时操作，省掉一条通知通道。
async fn wait_cancelled(token: &luna_core::CancelToken) {
    while !token.is_cancelled() {
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}

/// 暂停一次进行中的模型下载 / 拉取（PRD-14-020）。没有在装则如实报错。
#[tauri::command]
#[specta::specta]
pub(crate) fn pause_install_model(
    state: tauri::State<'_, AppState>,
    model_id: String,
) -> Result<(), String> {
    if state.pause_model_install(&model_id) {
        Ok(())
    } else {
        Err(format!("MODEL_INSTALL_NOT_RUNNING: {model_id}"))
    }
}

async fn execute_install_model_inner(
    app: &tauri::AppHandle,
    state: &AppState,
    model_id: &str,
    on_bytes: &(dyn Fn(u64) + Send + Sync),
) -> Result<String, String> {
    if state.strict_local() {
        if let Some(center) = app.try_state::<NotificationCenter>() {
            center.publish(NotificationEvent::strict_local_blocked(), app);
        }
        return Err(coded_error(
            app,
            "STRICT_LOCAL_BLOCKED",
            "strict-local-blocked-install",
        ));
    }
    // 下载前按龄刷新一次本地模型目录（ADR-145 ⑥）：未连接的纯本地用户只在这类显式动作里
    // 取官方签名目录，于是来源 / sha256 若已在服务端更新，这一次下载用的就是新的。超龄才真的
    // 拉（已连接的用户后台循环早已保持新鲜，这里多半是零网络）；失败不挡下载——随包目录在。
    if let Some(catalogs) = app.try_state::<luna_cloud::commands::Catalogs>() {
        let _ = catalogs
            .models
            .refresh_if_stale(luna_cloud::catalog::AUTO_REFRESH_MAX_AGE_SECS)
            .await;
    }
    if let Some(spec) = remote_model_spec(model_id) {
        let root = state.models_root(app);
        let fetcher = state.artifact_fetcher();
        let progress = TauriInstallProgressSink::new(app.clone(), &spec.id, on_bytes);
        // 阶段日志（真机 2026-09-06「进度 100% 后停住」无法定位）：只打阶段与耗时。
        let t0 = std::time::Instant::now();
        install_luna_managed_model(root.clone(), spec, &progress, fetcher.as_ref()).await?;
        eprintln!(
            "[install] {} 落盘完成，用时 {} ms；开始重装配消费者",
            spec.id,
            t0.elapsed().as_millis()
        );
        let t1 = std::time::Instant::now();
        refresh_model_assignment_consumers(app, state)?;
        eprintln!(
            "[install] {} 消费者重装配完成，用时 {} ms",
            spec.id,
            t1.elapsed().as_millis()
        );
        // 细分模型下载完成即热注册（两文件齐备才生效；先装一件时静默等待另一件）。
        if spec.task == crate::model_store::Task::Diarize {
            state.register_diarize_provider_if_available(app);
        }
        // GGUF 条目装好 / 更新好 → 引擎按新的已装集合编排并重启（更新时文件变了而 preset 没变）。
        if spec.gguf.is_some() {
            crate::local_engine::spawn_reconcile_restart(app);
        }
        spawn_coreml_prepare(app, model_id);
        return Ok(format!("MODEL_INSTALLED: {}", spec.name));
    }

    // 走到这里说明不是模型库里的已知条目（那一段在上面已 return）。
    Err(coded_error_args(
        app,
        "MODEL_INSTALL_UNSUPPORTED",
        "model-install-unsupported",
        &[("model", model_id.to_string())],
    ))
}

/// 这个模型还缺的加速编码器；没有编入 CoreML、目录没登记、或已经装好时为 `None`。
fn missing_coreml_encoder(
    root: &Path,
    model_id: &str,
) -> Option<&'static crate::model_store::Artifact> {
    if !luna_engine::COREML_COMPILED_IN
        || crate::model_store::coreml_encoder_installed(root, model_id)
    {
        return None;
    }
    crate::model_store::coreml_encoder_spec(model_id)
}

/// 装转写模型时一起备好 CoreML 编码器（ADR-115）：不问用户，失败只记日志——转写照常走 Metal/CPU。
///
/// shortcut: 升级前就装好、一直没有编码器的模型不自动补（那要再下几百 MB，没问过用户）；重装或更新
/// 那个模型时会一起备上。
fn spawn_coreml_prepare(app: &tauri::AppHandle, model_id: &str) {
    let app = app.clone();
    let model_id = model_id.to_owned();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let root = state.models_root(&app);
        let Some(spec) = missing_coreml_encoder(&root, &model_id) else {
            return;
        };
        // 登记成一次安装：备的这几分钟里不能搬模型库。
        let install_key = format!("{model_id}#coreml");
        if state.begin_model_install(&install_key).is_err() {
            return;
        }
        if let Err(error) = prepare_coreml_encoder(&app, &state, &root, &model_id, spec).await {
            eprintln!("[install] {model_id} 的 CoreML 编码器没备好，转写照常走 Metal/CPU：{error}");
        }
        state.finish_model_install(&install_key);
    });
}

/// 上次备到一半就退出的编码器接着备：体积在装模型时已经确认过。模型已经删掉的，把半截下载清掉。
pub(crate) fn resume_interrupted_coreml(app: &tauri::AppHandle) {
    let root = app.state::<AppState>().models_root(app);
    for spec in crate::model_store::remote_model_specs() {
        let staging = crate::model_store::coreml_staging_dir(&root, &spec.id);
        if !staging.is_dir() {
            continue;
        }
        if crate::model_store::luna_managed_weight_path(&root, &spec.id).is_file() {
            spawn_coreml_prepare(app, &spec.id);
        } else {
            let _ = std::fs::remove_dir_all(&staging);
        }
    }
}

/// 下载预转换 zip → 解压到权重旁 → 子进程探针（首次 ANE 编译在这里发生）→ 清 ASR 缓存，
/// 让下一次加载用上。
async fn prepare_coreml_encoder(
    app: &tauri::AppHandle,
    state: &AppState,
    root: &Path,
    model_id: &str,
    spec: &'static crate::model_store::Artifact,
) -> Result<(), String> {
    use crate::model_store::{
        coreml_encoder_path, coreml_staging_dir, extract_mlmodelc_zip, luna_managed_weight_path,
        COREML_ENCODER_DISABLED_DIR, INSTALL_PART_FILE,
    };
    if state.strict_local() {
        return Err(coded_error(
            app,
            "STRICT_LOCAL_BLOCKED",
            "strict-local-blocked-install",
        ));
    }
    let staging = coreml_staging_dir(root, model_id);
    tokio::fs::create_dir_all(&staging)
        .await
        .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
    let part = staging.join(INSTALL_PART_FILE);
    if let Err(err) = state
        .artifact_fetcher()
        .fetch(
            crate::artifact_fetcher::ArtifactRequest {
                urls: &spec.urls(),
                dest: &part,
                expected_size_bytes: spec.size_bytes,
                expected_sha256: &spec.sha256,
            },
            &|_| {},
        )
        .await
    {
        let _ = tokio::fs::remove_dir_all(&staging).await;
        return Err(err);
    }

    let extracted = staging.join("encoder.mlmodelc");
    let _ = tokio::fs::remove_dir_all(&extracted).await;
    {
        let archive = part.clone();
        let out = extracted.clone();
        tokio::task::spawn_blocking(move || extract_mlmodelc_zip(&archive, &out))
            .await
            .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?
            .map_err(|e| e.to_string())?;
    }
    let dest = coreml_encoder_path(root, model_id);
    let _ = tokio::fs::remove_dir_all(&dest).await;
    let _ = tokio::fs::remove_dir_all(root.join(model_id).join(COREML_ENCODER_DISABLED_DIR)).await;
    tokio::fs::rename(&extracted, &dest)
        .await
        .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
    let _ = tokio::fs::remove_dir_all(&staging).await;

    // 首次 ANE 编译发生在第一次 create_state，可达数分钟；放进子进程探针里做，native crash
    // 打不崩主进程。
    let weight = luna_managed_weight_path(root, model_id);
    let probe_weight = weight.clone();
    let passed =
        tokio::task::spawn_blocking(move || crate::whisper_backend::reprobe(&probe_weight))
            .await
            .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
    if !passed {
        // 探针没过：把编码器挪开，转写照常走 Metal/CPU。
        let disabled = root.join(model_id).join(COREML_ENCODER_DISABLED_DIR);
        let _ = tokio::fs::remove_dir_all(&disabled).await;
        let _ = tokio::fs::rename(&dest, &disabled).await;
        let _ = tokio::task::spawn_blocking(move || crate::whisper_backend::reprobe(&weight)).await;
        return Err(format!("COREML_PROBE_FAILED: {model_id}"));
    }
    state.evict_asr_caches();
    Ok(())
}

/// 生产进度出口：把编排的类型化阶段翻译成既有的 `model://download-progress` 事件。
///
/// **翻译是有损的，而这份有损是 wire 的属性、不是编排的属性**：现行事件只有
/// 「已下载 / 总量 / 是否完成」三个数字，没有能表示阶段的字段，故 `Started` /
/// `Extracting` / `Finalizing` 在这里**如实丢弃**，而不是伪造成一帧 `done: false` 的
/// 百分之百。`Started` 尤其不能补帧：为它发一帧 `downloaded_bytes: 0` 会让**续传**的
/// 进度条先跳回 0 再弹到断点，那是肉眼可见的行为变化。
/// 哪天事件补上阶段字段，要改的只有这一个 impl——编排一行都不用动。
pub(crate) struct TauriInstallProgressSink<'a> {
    app: tauri::AppHandle,
    /// 模型身份在此绑定：一次安装 = 一个 sink = 一个模型（故阶段事件本身不带 id）。
    model_id: String,
    /// 累计已下字节，同时报给发起这次安装的任务。
    on_bytes: &'a (dyn Fn(u64) + Send + Sync),
}

impl<'a> TauriInstallProgressSink<'a> {
    pub(crate) fn new(
        app: tauri::AppHandle,
        model_id: &str,
        on_bytes: &'a (dyn Fn(u64) + Send + Sync),
    ) -> Self {
        Self {
            app,
            model_id: model_id.to_owned(),
            on_bytes,
        }
    }

    /// 阶段 → wire 帧的**纯**翻译。`None` = 现行事件没有能表示这个阶段的字段，如实丢弃。
    ///
    /// 抽成纯函数是为了让「哪些阶段上 wire、上成什么样」可以在没有 Tauri app 的情况下被钉住
    /// ——`emit` 本身要 app，翻译规则不要。
    fn wire_frame(
        model_id: &str,
        progress: crate::model_store::ModelInstallProgress,
    ) -> Option<ModelDownloadProgress> {
        use crate::model_store::ModelInstallProgress as Stage;
        let (downloaded_bytes, total_bytes, done) = match progress {
            Stage::Downloading {
                received_bytes,
                total_bytes,
            } => (received_bytes, total_bytes, false),
            Stage::Installed { total_bytes } => (total_bytes, total_bytes, true),
            Stage::Started { .. } | Stage::Extracting | Stage::Finalizing => return None,
        };
        Some(ModelDownloadProgress {
            model_id: model_id.to_owned(),
            downloaded_bytes: downloaded_bytes as f64,
            total_bytes: total_bytes as f64,
            done,
            paused: false,
        })
    }
}

impl crate::model_store::ModelInstallProgressSink for TauriInstallProgressSink<'_> {
    fn report(&self, progress: crate::model_store::ModelInstallProgress) {
        if let crate::model_store::ModelInstallProgress::Downloading { received_bytes, .. } =
            progress
        {
            (self.on_bytes)(received_bytes);
        }
        if let Some(frame) = Self::wire_frame(&self.model_id, progress) {
            let _ = frame.emit(&self.app);
        }
    }
}

/// LunaManaged 模型的安装编排（TDD-04 §2.3/§2.4）：下载 → 校验 → 提取 → 落地。定义在
/// `luna-model-fetch`，`luna model download` 走同一条（PRD-08-002）。
pub(crate) use luna_model_fetch::install::install_luna_managed_model;

#[cfg(test)]
mod gguf_header_check_tests {
    use crate::model_store::check_gguf_header;
    use luna_model_catalog::{Gguf, GgufRole, Pooling};

    /// 最小 GGUF 头：架构 + 上下文 + 可选池化 + 可选模板。
    fn header(arch: &str, pooling: Option<u32>, template: bool) -> Vec<u8> {
        let mut kv: Vec<u8> = Vec::new();
        let mut n = 0u64;
        let mut key = |kv: &mut Vec<u8>, k: &str, ty: u32| {
            kv.extend_from_slice(&(k.len() as u64).to_le_bytes());
            kv.extend_from_slice(k.as_bytes());
            kv.extend_from_slice(&ty.to_le_bytes());
            n += 1;
        };
        key(&mut kv, "general.architecture", 8);
        kv.extend_from_slice(&(arch.len() as u64).to_le_bytes());
        kv.extend_from_slice(arch.as_bytes());
        key(&mut kv, &format!("{arch}.context_length"), 4);
        kv.extend_from_slice(&8192u32.to_le_bytes());
        if let Some(p) = pooling {
            key(&mut kv, &format!("{arch}.pooling_type"), 4);
            kv.extend_from_slice(&p.to_le_bytes());
        }
        if template {
            key(&mut kv, "tokenizer.chat_template", 8);
            kv.extend_from_slice(&2u64.to_le_bytes());
            kv.extend_from_slice(b"{}");
        }
        let mut out = b"GGUF".to_vec();
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&n.to_le_bytes());
        out.extend_from_slice(&kv);
        out
    }

    fn check(bytes: &[u8], role: GgufRole) -> Result<(), String> {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("weights.gguf");
        std::fs::write(&path, bytes).unwrap();
        check_gguf_header(
            &path,
            &Gguf {
                engine_min_build: 1,
                quant: "Q8_0".into(),
                max_context: 8192,
                role,
                translation_only: false,
            },
        )
    }

    const CHAT: GgufRole = GgufRole::Chat { thinking: false };
    const CLS: GgufRole = GgufRole::Embed {
        pooling: Pooling::Cls,
        encoder: true,
    };

    #[test]
    fn accepts_headers_that_match_the_catalog() {
        assert!(check(&header("qwen35", None, true), CHAT).is_ok());
        assert!(check(&header("bert", Some(2), false), CLS).is_ok());
    }

    #[test]
    fn rejects_headers_that_contradict_the_catalog() {
        // 对话模型没有模板
        assert!(check(&header("qwen35", None, false), CHAT)
            .unwrap_err()
            .contains("chat template"));
        // 登记为对话，文件却是嵌入模型
        assert!(check(&header("bert", Some(2), true), CHAT).is_err());
        // 嵌入池化对不上（文件是 LAST，目录写 CLS）
        assert!(check(&header("qwen3", Some(3), true), CLS)
            .unwrap_err()
            .contains("pooling"));
        // 根本不是 GGUF
        assert!(check(b"not a gguf at all", CHAT).is_err());
    }
}

#[cfg(test)]
mod delete_plan_tests {
    use super::*;

    fn blocked(store: &ModelStore, id: &str, engine_busy: bool) -> Option<String> {
        let plan = delete_plan_for(store, id, engine_busy).unwrap();
        assert_eq!(plan.can_delete, plan.blocking_reason.is_none());
        plan.blocking_reason
    }

    /// 有任务在跑的模型不能删（PRD-10-013）：转写与说话人区分按各自那份权重认，别的照样能删。
    #[test]
    fn a_model_with_a_running_job_cannot_be_deleted() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ModelStore::for_test_root(dir.path());
        store.add_downloaded_fixture("whisper-a").unwrap();
        store.add_downloaded_fixture("whisper-b").unwrap();
        let job = luna_engine::ModelHold::new(&store.weight_path_for_target("whisper-a").unwrap());
        assert_eq!(
            blocked(&store, "whisper-a", false).as_deref(),
            Some("MODEL_BUSY")
        );
        assert_eq!(blocked(&store, "whisper-b", false), None);
        drop(job);
        assert_eq!(blocked(&store, "whisper-a", false), None);
    }

    /// 删任何一个 GGUF 都会重启随包引擎，所以引擎有任务在跑就都不能删；不归它跑的模型不受影响。
    #[test]
    fn engine_models_cannot_be_deleted_while_the_engine_is_busy() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = ModelStore::for_test_root(dir.path());
        store.add_engine_fixture(DEVICE_POLICY_EMBED);
        store.add_downloaded_fixture("whisper-a").unwrap();
        assert_eq!(
            blocked(&store, DEVICE_POLICY_EMBED, true).as_deref(),
            Some("MODEL_BUSY")
        );
        assert_eq!(blocked(&store, DEVICE_POLICY_EMBED, false), None);
        assert_eq!(blocked(&store, "whisper-a", true), None);
    }
}

#[cfg(test)]
mod install_orchestration_tests {
    use super::*;
    use crate::artifact_fetcher::{ArtifactFetcher, ArtifactProgress, ArtifactRequest};
    use crate::model_store::{
        install_staging_dir, weight_manifest_path, ModelInstallProgress as Stage,
        ModelInstallProgressSink, INSTALL_DIR_MANIFEST_FILE, INSTALL_PART_FILE,
        LUNA_MANAGED_WEIGHT_FILE,
    };
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Mutex;

    /// 夹具归档里的成员路径（sherpa 发布物同形：顶层包目录 + model.onnx）。
    const FIXTURE_ARCHIVE_MEMBER: &str = "fixture-pkg/model.onnx";
    /// 夹具权重字节。落地后逐字节比对——只断言「文件在」会让「装了个空文件」照样绿。
    const FIXTURE_WEIGHT: &[u8] = b"fixture-onnx-weight-bytes";
    /// 夹具 sha256 占位：真正的摘要终验归 `ArtifactFetcher`（本层桩不校验），
    /// 但它必须原样出现在 manifest 里，故仍是被断言的值。
    const FIXTURE_SHA256: &str = "1111111111111111111111111111111111111111111111111111111111111111";

    /// 归档腿 + 文件式落地（真实对应细分-分割模型）。
    static ARCHIVE_FILE_SPEC: std::sync::LazyLock<crate::model_store::ModelEntry> =
        std::sync::LazyLock::new(|| crate::model_store::ModelEntry {
            id: "fixture-diarize-segmentation".to_owned(),
            name: "Fixture Segmentation".to_owned(),
            task: crate::model_store::Task::Diarize,
            weights: crate::model_store::Artifact {
                sources: vec![luna_model_catalog::Source::Url {
                    url: "https://example.invalid/fixture.tar.bz2".to_owned(),
                }],
                sha256: FIXTURE_SHA256.to_owned(),
                size_bytes: 4096,
                archive_member: Some(FIXTURE_ARCHIVE_MEMBER.to_owned()),
            },
            est_on_disk_bytes: 4096,
            license: luna_model_catalog::License {
                label: "MIT".to_owned(),
                upstream: None,
                quantized_by: None,
            },
            weight_rel: Some("diarize/segmentation.onnx".to_owned()),
            coreml_encoder: None,
            gguf: None,
            bundled: false,
            min_client_version: None,
            files: Vec::new(),
            peak_mib: None,
        });

    /// 直下腿 + 文件式落地（真实对应细分-声纹嵌入模型）。
    static DIRECT_FILE_SPEC: std::sync::LazyLock<crate::model_store::ModelEntry> =
        std::sync::LazyLock::new(|| crate::model_store::ModelEntry {
            id: "fixture-diarize-embedding".to_owned(),
            name: "Fixture Embedding".to_owned(),
            task: crate::model_store::Task::Diarize,
            weights: crate::model_store::Artifact {
                sources: vec![luna_model_catalog::Source::Url {
                    url: "https://example.invalid/fixture.onnx".to_owned(),
                }],
                sha256: FIXTURE_SHA256.to_owned(),
                size_bytes: 4096,
                archive_member: None,
            },
            est_on_disk_bytes: 4096,
            license: luna_model_catalog::License {
                label: "Apache-2.0".to_owned(),
                upstream: None,
                quantized_by: None,
            },
            weight_rel: Some("diarize/embedding.onnx".to_owned()),
            coreml_encoder: None,
            gguf: None,
            bundled: false,
            min_client_version: None,
            files: Vec::new(),
            peak_mib: None,
        });

    /// 直下腿 + 目录式落地（真实对应 whisper 惯例 `<id>/weights.bin`）。
    static DIRECT_DIR_SPEC: std::sync::LazyLock<crate::model_store::ModelEntry> =
        std::sync::LazyLock::new(|| crate::model_store::ModelEntry {
            id: "fixture-whisper".to_owned(),
            name: "Fixture Whisper".to_owned(),
            task: crate::model_store::Task::Asr,
            weights: crate::model_store::Artifact {
                sources: vec![luna_model_catalog::Source::Url {
                    url: "https://example.invalid/ggml-fixture.bin".to_owned(),
                }],
                sha256: FIXTURE_SHA256.to_owned(),
                size_bytes: 4096,
                archive_member: None,
            },
            est_on_disk_bytes: 4096,
            license: luna_model_catalog::License {
                label: "MIT".to_owned(),
                upstream: None,
                quantized_by: None,
            },
            weight_rel: None,
            coreml_encoder: None,
            gguf: None,
            bundled: false,
            min_client_version: None,
            files: Vec::new(),
            peak_mib: None,
        });

    /// 运行时构造 tar.bz2 夹具——仓库里不塞二进制。
    fn tar_bz2_with(member: &str, payload: &[u8]) -> Vec<u8> {
        let encoder = bzip2::write::BzEncoder::new(Vec::new(), bzip2::Compression::fast());
        let mut builder = tar::Builder::new(encoder);
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder.append_data(&mut header, member, payload).unwrap();
        builder.into_inner().unwrap().finish().unwrap()
    }

    /// 下载桩的一次行为。三档刻意与 `DirectArtifactFetcher` 对 `.part` 的处置同口径：
    /// 校验失败它**删**、网络中断它**留**——编排的清理规则正是建立在这个分工上。
    enum Outcome {
        /// 成功：把这些字节写进 `dest`（摘要终验由真实 fetcher 负责，此处不重复实现）。
        Wrote(Vec<u8>),
        /// 大小/摘要不符：删掉 `.part` 后报错。
        ChecksumFailed,
        /// 网络中断：留下部分字节供下次续传。
        Interrupted(Vec<u8>),
    }

    /// 不联网的下载桩：让整条安装编排在没有 Tauri app、也没有网络的情况下跑完。
    struct StubFetcher {
        outcome: Outcome,
        calls: AtomicUsize,
    }

    impl StubFetcher {
        fn new(outcome: Outcome) -> Self {
            Self {
                outcome,
                calls: AtomicUsize::new(0),
            }
        }

        fn calls(&self) -> usize {
            self.calls.load(Ordering::SeqCst)
        }
    }

    #[async_trait::async_trait]
    impl ArtifactFetcher for StubFetcher {
        async fn fetch(
            &self,
            request: ArtifactRequest<'_>,
            on_progress: &ArtifactProgress<'_>,
        ) -> Result<(), String> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            // 既有节奏：开始一次 + 每 chunk 一次。桩用「0 → 全量」两帧代表它。
            on_progress(0);
            match &self.outcome {
                Outcome::Wrote(bytes) => {
                    tokio::fs::write(request.dest, bytes).await.unwrap();
                    on_progress(bytes.len() as u64);
                    Ok(())
                }
                Outcome::ChecksumFailed => {
                    let _ = tokio::fs::remove_file(request.dest).await;
                    Err("MODEL_CHECKSUM_FAILED: sha256 校验失败".to_owned())
                }
                Outcome::Interrupted(partial) => {
                    tokio::fs::write(request.dest, partial).await.unwrap();
                    on_progress(partial.len() as u64);
                    Err("MODEL_DOWNLOAD_FAILED: 连接中断".to_owned())
                }
            }
        }
    }

    /// 记录型进度出口：把阶段序列原样收下，供断言。
    #[derive(Default)]
    struct RecordingSink(Mutex<Vec<Stage>>);

    impl RecordingSink {
        fn stages(&self) -> Vec<Stage> {
            self.0.lock().unwrap().clone()
        }
    }

    impl ModelInstallProgressSink for RecordingSink {
        fn report(&self, progress: Stage) {
            self.0.lock().unwrap().push(progress);
        }
    }

    /// `root` 下当前有哪些条目（排序后比对；「零残留」要看的就是这张表）。
    fn entries(root: &std::path::Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(root)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    fn manifest_of(path: &std::path::Path) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap()
    }

    /// 归档腿 + 文件式落地：权重提取到约定路径、边车 manifest 内容如实、暂存目录清空。
    #[tokio::test]
    async fn archive_leg_extracts_member_to_the_conventional_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let fetcher = StubFetcher::new(Outcome::Wrote(tar_bz2_with(
            FIXTURE_ARCHIVE_MEMBER,
            FIXTURE_WEIGHT,
        )));
        let sink = RecordingSink::default();

        install_luna_managed_model(root.clone(), &ARCHIVE_FILE_SPEC, &sink, &fetcher)
            .await
            .expect("夹具归档必须能装完");

        let weight = root.join("diarize/segmentation.onnx");
        assert_eq!(
            std::fs::read(&weight).unwrap(),
            FIXTURE_WEIGHT,
            "落地的必须是归档**成员**的字节，而不是归档本身"
        );
        let manifest = manifest_of(&weight_manifest_path(&weight));
        assert_eq!(manifest["id"], ARCHIVE_FILE_SPEC.id);
        assert_eq!(manifest["sha256"], FIXTURE_SHA256);
        assert_eq!(manifest["license"], "MIT");
        assert_eq!(manifest["size_bytes"], ARCHIVE_FILE_SPEC.weights.size_bytes);
        assert!(
            !install_staging_dir(&root, &ARCHIVE_FILE_SPEC.id).exists(),
            "暂存目录必须清掉——留着会在下次安装时被当成可续传的残骸"
        );
        assert_eq!(entries(&root), vec!["diarize".to_owned()]);
    }

    /// 直下腿 + 文件式落地：`.part` 改名即权重，同目录可与别的细分件并存。
    #[tokio::test]
    async fn direct_leg_renames_part_into_the_file_shaped_landing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let fetcher = StubFetcher::new(Outcome::Wrote(FIXTURE_WEIGHT.to_vec()));
        let sink = RecordingSink::default();

        install_luna_managed_model(root.clone(), &DIRECT_FILE_SPEC, &sink, &fetcher)
            .await
            .expect("直下件必须能装完");

        let weight = root.join("diarize/embedding.onnx");
        assert_eq!(std::fs::read(&weight).unwrap(), FIXTURE_WEIGHT);
        assert_eq!(
            manifest_of(&weight_manifest_path(&weight))["license"],
            "Apache-2.0"
        );
        assert!(!install_staging_dir(&root, &DIRECT_FILE_SPEC.id).exists());
    }

    /// 直下腿 + 目录式落地（whisper 惯例）：整个暂存目录改名成 `<id>/`，
    /// 内含 `weights.bin` 与目录内 `manifest.json`——与文件式是两段不同的代码。
    #[tokio::test]
    async fn direct_leg_renames_the_whole_staging_dir_for_directory_shaped_landing() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let fetcher = StubFetcher::new(Outcome::Wrote(FIXTURE_WEIGHT.to_vec()));
        let sink = RecordingSink::default();

        install_luna_managed_model(root.clone(), &DIRECT_DIR_SPEC, &sink, &fetcher)
            .await
            .expect("whisper 惯例件必须能装完");

        let install_dir = root.join(&DIRECT_DIR_SPEC.id);
        assert_eq!(
            std::fs::read(install_dir.join(LUNA_MANAGED_WEIGHT_FILE)).unwrap(),
            FIXTURE_WEIGHT
        );
        assert_eq!(
            manifest_of(&install_dir.join(INSTALL_DIR_MANIFEST_FILE))["name"],
            DIRECT_DIR_SPEC.name
        );
        assert!(
            !install_dir.join(INSTALL_PART_FILE).exists(),
            "`.part` 不得随目录一起落地"
        );
        assert_eq!(entries(&root), vec![DIRECT_DIR_SPEC.id.to_owned()]);
    }

    /// **原子性：损坏归档不得留下半成品。**
    ///
    /// 此前编排的所有失败路径都不清理暂存目录，于是这里会留下一个 `.part`——它的大小
    /// 与摘要都恰好满足期望（坏的是归档结构，不是字节完整性），下次安装会直接从它续传、
    /// 重放同一个失败。用户于是**永远装不上**，而界面只会一遍遍说「安装失败」。
    #[tokio::test]
    async fn a_corrupt_archive_leaves_nothing_behind() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let fetcher = StubFetcher::new(Outcome::Wrote(b"this is not a bzip2 stream".to_vec()));
        let sink = RecordingSink::default();

        let err = install_luna_managed_model(root.clone(), &ARCHIVE_FILE_SPEC, &sink, &fetcher)
            .await
            .expect_err("归档损坏必须失败");

        assert!(err.starts_with("MODEL_INSTALL_FAILED"), "错误码：{err}");
        assert_eq!(entries(&root), Vec::<String>::new(), "root 下必须零残留");
        assert!(!crate::model_store::spec_weight_path(&root, &ARCHIVE_FILE_SPEC).exists());
    }

    /// **原子性：归档缺成员同样不得留下半成品**（发布物换了内部结构时的真实形态）。
    #[tokio::test]
    async fn an_archive_missing_the_member_leaves_nothing_behind() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let fetcher = StubFetcher::new(Outcome::Wrote(tar_bz2_with(
            "fixture-pkg/some-other-file.onnx",
            FIXTURE_WEIGHT,
        )));
        let sink = RecordingSink::default();

        install_luna_managed_model(root.clone(), &ARCHIVE_FILE_SPEC, &sink, &fetcher)
            .await
            .expect_err("成员缺失必须失败");

        assert_eq!(entries(&root), Vec::<String>::new(), "root 下必须零残留");
    }

    /// **原子性：校验失败不得留下一个空壳暂存目录。**
    ///
    /// fetcher 在摘要不符时已删掉 `.part`，但暂存目录本身此前无人清理——它会以
    /// `.<id>.download` 的形态长期躺在模型根下（目录扫描刻意看不见它，所以也没人会发现）。
    #[tokio::test]
    async fn a_checksum_failure_leaves_nothing_behind() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let fetcher = StubFetcher::new(Outcome::ChecksumFailed);
        let sink = RecordingSink::default();

        let err = install_luna_managed_model(root.clone(), &DIRECT_DIR_SPEC, &sink, &fetcher)
            .await
            .expect_err("摘要不符必须失败");

        assert!(err.starts_with("MODEL_CHECKSUM_FAILED"), "错误码：{err}");
        assert_eq!(entries(&root), Vec::<String>::new(), "root 下必须零残留");
    }

    /// **反面：断网留下的部分字节必须保住**——清理不能一刀切成 `remove_dir_all`。
    ///
    /// 续传是 `ArtifactFetcher` 的既有能力，也是 1.6 GB 权重在弱网下唯一能装完的方式。
    /// 上面几条「零残留」若用递归删实现，这条就会红：一次断网 = 全部重下。
    #[tokio::test]
    async fn an_interrupted_download_keeps_its_partial_bytes_for_resume() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let partial = b"first-half".to_vec();
        let fetcher = StubFetcher::new(Outcome::Interrupted(partial.clone()));
        let sink = RecordingSink::default();

        let err = install_luna_managed_model(root.clone(), &DIRECT_DIR_SPEC, &sink, &fetcher)
            .await
            .expect_err("断网必须失败");

        assert!(err.starts_with("MODEL_DOWNLOAD_FAILED"), "错误码：{err}");
        let part = install_staging_dir(&root, &DIRECT_DIR_SPEC.id).join(INSTALL_PART_FILE);
        assert_eq!(
            std::fs::read(&part).unwrap(),
            partial,
            "断点字节被删掉了——下次安装只能从头再来"
        );
    }

    /// **落地失败不得留下孤儿边车**：边车先写、权重后改名，改名失败就会剩下一个
    /// 「有 License 溯源、没有模型」的 `*.manifest.json`，而删除路径按权重是否存在
    /// 去找伴生件——没人会再清它。用「最终权重路径已被一个目录占住」逼出改名失败。
    #[tokio::test]
    async fn a_failed_landing_removes_the_orphan_manifest_sidecar() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let weight = crate::model_store::spec_weight_path(&root, &DIRECT_FILE_SPEC);
        std::fs::create_dir_all(&weight).unwrap();
        let fetcher = StubFetcher::new(Outcome::Wrote(FIXTURE_WEIGHT.to_vec()));
        let sink = RecordingSink::default();

        install_luna_managed_model(root.clone(), &DIRECT_FILE_SPEC, &sink, &fetcher)
            .await
            .expect_err("最终路径被占住时改名必须失败");

        assert!(
            !weight_manifest_path(&weight).exists(),
            "孤儿边车没有被清掉"
        );
        assert!(!install_staging_dir(&root, &DIRECT_FILE_SPEC.id).exists());
    }

    /// 幂等早退：权重已在最终路径上时直接 `Ok(())`——不重下、不报进度、不碰 fetcher。
    #[tokio::test]
    async fn an_already_installed_weight_short_circuits_without_touching_the_fetcher() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let weight = crate::model_store::spec_weight_path(&root, &DIRECT_DIR_SPEC);
        std::fs::create_dir_all(weight.parent().unwrap()).unwrap();
        std::fs::write(&weight, FIXTURE_WEIGHT).unwrap();
        let fetcher = StubFetcher::new(Outcome::ChecksumFailed);
        let sink = RecordingSink::default();

        install_luna_managed_model(root.clone(), &DIRECT_DIR_SPEC, &sink, &fetcher)
            .await
            .expect("已装好就该直接成功");

        assert_eq!(fetcher.calls(), 0, "早退却仍然下载了一遍");
        assert!(sink.stages().is_empty(), "早退不该报任何进度阶段");
        assert_eq!(std::fs::read(&weight).unwrap(), FIXTURE_WEIGHT);
    }

    /// 旧版的安装现场：权重 + 记着旧 sha256 的 manifest（目录式写进目录、文件式写邻接边车）。
    fn plant_old_install(
        root: &std::path::Path,
        spec: &crate::model_store::ModelEntry,
    ) -> std::path::PathBuf {
        let weight = crate::model_store::spec_weight_path(root, spec);
        std::fs::create_dir_all(weight.parent().unwrap()).unwrap();
        std::fs::write(&weight, b"old-weight-bytes").unwrap();
        let old = serde_json::json!({ "id": spec.id, "sha256": "2".repeat(64) });
        let manifest = if spec.weight_rel.is_some() {
            weight_manifest_path(&weight)
        } else {
            root.join(&spec.id).join(INSTALL_DIR_MANIFEST_FILE)
        };
        std::fs::write(manifest, serde_json::to_vec(&old).unwrap()).unwrap();
        weight
    }

    /// 更新（ADR-145 ④）·目录式：新版就位、manifest 记新 sha256、挪开的旧目录删干净。
    #[tokio::test]
    async fn an_update_replaces_a_directory_install_and_leaves_no_debris() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let weight = plant_old_install(&root, &DIRECT_DIR_SPEC);
        let fetcher = StubFetcher::new(Outcome::Wrote(FIXTURE_WEIGHT.to_vec()));

        install_luna_managed_model(
            root.clone(),
            &DIRECT_DIR_SPEC,
            &RecordingSink::default(),
            &fetcher,
        )
        .await
        .expect("更新必须成功");

        assert_eq!(fetcher.calls(), 1, "sha256 不同就该真的下载新版");
        assert_eq!(std::fs::read(&weight).unwrap(), FIXTURE_WEIGHT);
        let manifest = manifest_of(
            &root
                .join(&DIRECT_DIR_SPEC.id)
                .join(INSTALL_DIR_MANIFEST_FILE),
        );
        assert_eq!(manifest["sha256"], FIXTURE_SHA256);
        assert_eq!(
            entries(&root),
            vec![DIRECT_DIR_SPEC.id.clone()],
            "旧目录与暂存都不能留下"
        );
    }

    /// 更新·文件式：权重与边车一起换成新版，临时边车不留。
    #[tokio::test]
    async fn an_update_replaces_a_file_install_together_with_its_sidecar() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let weight = plant_old_install(&root, &DIRECT_FILE_SPEC);
        let fetcher = StubFetcher::new(Outcome::Wrote(FIXTURE_WEIGHT.to_vec()));

        install_luna_managed_model(
            root.clone(),
            &DIRECT_FILE_SPEC,
            &RecordingSink::default(),
            &fetcher,
        )
        .await
        .expect("更新必须成功");

        assert_eq!(std::fs::read(&weight).unwrap(), FIXTURE_WEIGHT);
        assert_eq!(
            manifest_of(&weight_manifest_path(&weight))["sha256"],
            FIXTURE_SHA256
        );
        let mut dir = entries(weight.parent().unwrap());
        dir.retain(|name| name.ends_with(".updating"));
        assert!(dir.is_empty(), "临时边车残留：{dir:?}");
    }

    /// 更新失败（摘要不符）：旧版权重与旧 manifest 原封不动——用户不会因为一次失败的更新
    /// 丢掉一个能用的模型。
    #[tokio::test]
    async fn a_failed_update_keeps_the_old_version_intact() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let weight = plant_old_install(&root, &DIRECT_DIR_SPEC);
        let fetcher = StubFetcher::new(Outcome::ChecksumFailed);

        let result = install_luna_managed_model(
            root.clone(),
            &DIRECT_DIR_SPEC,
            &RecordingSink::default(),
            &fetcher,
        )
        .await;

        assert!(result.is_err());
        assert_eq!(std::fs::read(&weight).unwrap(), b"old-weight-bytes");
        let manifest = manifest_of(
            &root
                .join(&DIRECT_DIR_SPEC.id)
                .join(INSTALL_DIR_MANIFEST_FILE),
        );
        assert_eq!(manifest["sha256"], "2".repeat(64));
    }

    /// manifest 里的 sha256 与目录一致 = 已是最新：照旧早退，不碰 fetcher。
    #[tokio::test]
    async fn a_current_install_is_not_redownloaded() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let weight = plant_old_install(&root, &DIRECT_DIR_SPEC);
        let current = serde_json::json!({ "id": DIRECT_DIR_SPEC.id, "sha256": FIXTURE_SHA256 });
        std::fs::write(
            root.join(&DIRECT_DIR_SPEC.id)
                .join(INSTALL_DIR_MANIFEST_FILE),
            serde_json::to_vec(&current).unwrap(),
        )
        .unwrap();
        let fetcher = StubFetcher::new(Outcome::ChecksumFailed);

        install_luna_managed_model(
            root.clone(),
            &DIRECT_DIR_SPEC,
            &RecordingSink::default(),
            &fetcher,
        )
        .await
        .expect("已是最新就该直接成功");
        assert_eq!(fetcher.calls(), 0);
        assert_eq!(std::fs::read(&weight).unwrap(), b"old-weight-bytes");
    }

    /// **阶段序列如实、终态恰好一次。**
    ///
    /// 这正是接缝从 `Fn(u64)` 换成类型化事件才买到的断言：编排到底走了归档腿还是直下腿、
    /// 有没有真的进到落地段，此前在接缝上根本没有词可以表达，也就无从验起。
    #[tokio::test]
    async fn the_archive_leg_reports_every_stage_in_order_and_terminates_exactly_once() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let archive = tar_bz2_with(FIXTURE_ARCHIVE_MEMBER, FIXTURE_WEIGHT);
        let size = archive.len() as u64;
        let fetcher = StubFetcher::new(Outcome::Wrote(archive));
        let sink = RecordingSink::default();

        install_luna_managed_model(root, &ARCHIVE_FILE_SPEC, &sink, &fetcher)
            .await
            .unwrap();

        let total = ARCHIVE_FILE_SPEC.weights.size_bytes;
        assert_eq!(
            sink.stages(),
            vec![
                Stage::Started { total_bytes: total },
                Stage::Downloading {
                    received_bytes: 0,
                    total_bytes: total
                },
                Stage::Downloading {
                    received_bytes: size,
                    total_bytes: total
                },
                Stage::Extracting,
                Stage::Finalizing,
                Stage::Installed { total_bytes: total },
            ]
        );
    }

    /// 直下腿**不得**报 `Extracting`——报了就说明它跑进了归档分支。
    #[tokio::test]
    async fn the_direct_leg_never_reports_extracting() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().to_path_buf();
        let fetcher = StubFetcher::new(Outcome::Wrote(FIXTURE_WEIGHT.to_vec()));
        let sink = RecordingSink::default();

        install_luna_managed_model(root, &DIRECT_DIR_SPEC, &sink, &fetcher)
            .await
            .unwrap();

        let stages = sink.stages();
        assert!(!stages.contains(&Stage::Extracting), "直下腿走了归档分支");
        assert!(stages.contains(&Stage::Finalizing));
        assert_eq!(
            stages
                .iter()
                .filter(|stage| matches!(stage, Stage::Installed { .. }))
                .count(),
            1,
            "终态必须恰好一次"
        );
    }

    /// 失败时**不得**报终态——终态是「装好了」的唯一信号，界面据此收掉进度条。
    ///
    /// 两条失败腿都要覆盖：下载段失败（编排在进落地段之前就返回）与落地段失败
    /// （已过 sha256 才炸）。只验前者的话，一个「在落地判定之前无条件报终态」的写法
    /// 照样能骗过这条守护。
    #[tokio::test]
    async fn a_failed_install_never_reports_the_terminal_stage() {
        for (leg, outcome, spec) in [
            (
                "下载段失败",
                Outcome::ChecksumFailed,
                &*DIRECT_DIR_SPEC as &crate::model_store::ModelEntry,
            ),
            (
                "落地段失败（归档损坏）",
                Outcome::Wrote(b"this is not a bzip2 stream".to_vec()),
                &ARCHIVE_FILE_SPEC,
            ),
        ] {
            let temp = tempfile::tempdir().unwrap();
            let fetcher = StubFetcher::new(outcome);
            let sink = RecordingSink::default();

            install_luna_managed_model(temp.path().to_path_buf(), spec, &sink, &fetcher)
                .await
                .unwrap_err();

            assert!(
                !sink
                    .stages()
                    .iter()
                    .any(|stage| matches!(stage, Stage::Installed { .. })),
                "{leg}：失败却报了终态，界面会把进度条收成「已装好」"
            );
        }
    }

    /// **wire 契约不变**：类型化阶段落到既有 `model://download-progress` 事件上时，
    /// 只有「下载中」与「完成」两种帧——与重构前逐字一致。
    ///
    /// 尤其 `Started` 不得补一帧 `downloaded_bytes: 0`：续传时那会让进度条先跳回 0
    /// 再弹到断点，是肉眼可见的行为变化。
    #[test]
    fn only_downloading_and_installed_reach_the_wire() {
        let id = "fixture-model";
        for stage in [
            Stage::Started { total_bytes: 9 },
            Stage::Extracting,
            Stage::Finalizing,
        ] {
            assert!(
                TauriInstallProgressSink::wire_frame(id, stage).is_none(),
                "{stage:?} 不该产生 wire 帧——现行事件没有表示阶段的字段"
            );
        }

        let downloading = TauriInstallProgressSink::wire_frame(
            id,
            Stage::Downloading {
                received_bytes: 3,
                total_bytes: 9,
            },
        )
        .expect("下载帧必须上 wire");
        assert_eq!(downloading.model_id, id);
        assert_eq!(downloading.downloaded_bytes, 3.0);
        assert_eq!(downloading.total_bytes, 9.0);
        assert!(!downloading.done);

        let installed =
            TauriInstallProgressSink::wire_frame(id, Stage::Installed { total_bytes: 9 })
                .expect("终态帧必须上 wire");
        assert_eq!(installed.downloaded_bytes, 9.0);
        assert_eq!(installed.total_bytes, 9.0);
        assert!(installed.done, "终态帧的 done 必须为 true");
    }

    // 前提是本平台带随包推理引擎：没有引擎的平台上 GGUF 条目不可见（`model_store::visible`）。
    #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
    #[test]
    fn local_candidate_dto_distinguishes_runtime_model_and_capability_states() {
        let root = tempfile::tempdir().unwrap();
        // 模型库按权重文件在不在判「已装」（随包引擎条目，ADR-143）。
        let install = |id: &str| {
            let dir = root.path().join(id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join(crate::model_store::LUNA_MANAGED_GGUF_FILE), b"x").unwrap();
        };
        let load = || ModelStore::load(root.path().to_path_buf());
        let chat = "qwen3.5-0.8b-q8_0-gguf".to_owned();

        assert_eq!(
            local_llm_candidate("chat", false, &load(), Some(chat.clone())).readiness,
            LocalCandidateReadiness::ModelMissing
        );
        install(&chat);
        let ready = local_llm_candidate("chat", false, &load(), Some(chat.clone()));
        assert_eq!(ready.readiness, LocalCandidateReadiness::Ready);
        assert!(ready.model_name.is_some());
        assert_eq!(
            local_llm_candidate("chat", true, &load(), Some(chat)).readiness,
            LocalCandidateReadiness::RuntimeUnavailable,
            "装着而引擎熔断不是『没有模型』，界面必须给修引擎的动作而不是再下载"
        );
        // 专用翻译模型装着也不是对话候选。
        install("hy-mt2-1.8b-q8_0-gguf");
        assert_ne!(
            local_llm_candidate("chat", false, &load(), Some("hy-mt2-1.8b-q8_0-gguf".into()))
                .readiness,
            LocalCandidateReadiness::Ready
        );
        // 只装了它时翻译照样能用（长视频的字幕翻译，PRD-19-039）。
        assert_eq!(
            local_llm_candidate(
                "translate",
                false,
                &load(),
                Some("hy-mt2-1.8b-q8_0-gguf".into())
            )
            .readiness,
            LocalCandidateReadiness::Ready
        );

        let missing = local_transcription_candidate(None);
        assert_eq!(missing.readiness, LocalCandidateReadiness::ModelMissing);

        let embed = crate::model_store::RECOMMENDED_EMBED.to_owned();
        // 连着服务端时向量归服务端，除非它默认落在本机（`task_local`，ADR-187 ⑦）；没有服务端时本机
        // 就是唯一执行者（ADR-126 ②）。
        let server = crate::cloud::ComputeEndpoint::OfficialCloud("https://api.example".to_owned());
        let on_device = crate::cloud::ComputeEndpoint::OnDevice;
        let candidate = |endpoint, task_local, tripped| {
            local_embedding_candidate(endpoint, task_local, tripped, &load(), Some(embed.clone()))
        };
        assert_eq!(
            candidate(&server, true, false).readiness,
            LocalCandidateReadiness::ModelMissing
        );
        install(&embed);
        let ready = candidate(&server, true, false);
        assert_eq!(ready.readiness, LocalCandidateReadiness::Ready);
        assert_eq!(
            candidate(&server, true, true).readiness,
            LocalCandidateReadiness::RuntimeUnavailable
        );

        assert_eq!(
            candidate(&server, false, false).readiness,
            LocalCandidateReadiness::NotApplicable
        );
        assert_eq!(
            candidate(&on_device, false, false).readiness,
            LocalCandidateReadiness::Ready
        );
    }

    fn policy_of(settings: &Settings) -> luna_core::ComputePolicy {
        let (mode, custom) = compute_choice(settings);
        luna_core::ComputePolicy {
            mode,
            custom,
            ..Default::default()
        }
    }

    /// 自动（ADR-187 ⑤、ADR-193 ④）：同一份设置下，对话在服务端、短文本在本机；本机没有腿时短文本
    /// 暂由服务端执行并如实说明。去向与 Router 读同一个 `ComputePolicy::placement`。
    #[test]
    fn auto_mode_splits_text_routes_by_task() {
        use luna_core::ComputeTask::{Interactive, Quick};

        let server = crate::cloud::ComputeEndpoint::OfficialCloud("https://api.example".to_owned());
        let settings = Settings::with_defaults();
        let policy = policy_of(&settings);
        assert_eq!(policy.mode, luna_core::ComputeMode::Auto, "默认档");
        let on_server =
            |task, local_leg| llm_leg_on_server(&server, policy.placement(task), local_leg, true);
        assert!(on_server(Interactive, true), "对话：云端优先");
        assert!(!on_server(Quick, true), "短文本：本机有腿就在本机");
        assert!(on_server(Quick, false), "短文本：本机没有腿");

        let route = |capability, on_server, local_leg| {
            compute_route(
                &settings,
                &policy,
                &server,
                capability,
                on_server,
                local_leg,
                crate::ipc::ServerOffer::Serves,
            )
            .reason
        };
        assert_eq!(route("chat", true, true), ComputeRouteReason::ServerDefault);
        assert_eq!(
            route(SHORT_TEXT_ROUTE, false, true),
            ComputeRouteReason::TaskLocal
        );
        assert_eq!(
            route(SHORT_TEXT_ROUTE, true, false),
            ComputeRouteReason::TaskLocalUnavailable
        );

        // 电脑过热：短文本改在服务端并说明原因；本来就在服务端的对话不变（ADR-193 ⑤）。
        let hot = luna_core::ComputePolicy {
            busy: Some(luna_core::RouteReason::Heat),
            ..policy.clone()
        };
        let hot_route = |capability, local_leg| {
            compute_route(
                &settings,
                &hot,
                &server,
                capability,
                true,
                local_leg,
                crate::ipc::ServerOffer::Serves,
            )
            .reason
        };
        assert_eq!(
            hot_route(SHORT_TEXT_ROUTE, true),
            ComputeRouteReason::DeviceHot
        );
        assert_eq!(
            hot_route(SHORT_TEXT_ROUTE, false),
            ComputeRouteReason::TaskLocalUnavailable
        );
        assert_eq!(hot_route("chat", true), ComputeRouteReason::ServerDefault);

        // 向量（ADR-187 ⑦）：本机有模型 → 本机；没有 → 服务端并说明；有模型而库的索引建在
        // 服务端 → 继续服务端，理由指向知识库页的重建入口。
        let embedding = |on_server, local_leg| route("embedding", on_server, local_leg);
        assert_eq!(embedding(false, true), ComputeRouteReason::TaskLocal);
        assert_eq!(
            embedding(true, false),
            ComputeRouteReason::TaskLocalUnavailable
        );
        assert_eq!(embedding(true, true), ComputeRouteReason::IndexOnServer);
    }

    /// 转写的询问前置（ADR-187 ⑤）：能用、没同意、这台没问过才问；任何一条不成立都不问。
    #[test]
    fn the_transcription_question_is_asked_once_per_server() {
        use crate::ipc::ServerOffer;
        let due = |blocker, offer, consented, server, asked| {
            transcription_offer_due(blocker, offer, consented, server, asked)
        };
        let serves = ServerOffer::Serves;
        assert!(due(None, serves, false, "a", ""));
        assert!(due(None, serves, false, "b", "a"), "换了服务端再问一次");
        assert!(!due(None, serves, true, "a", ""), "已同意");
        assert!(!due(None, serves, false, "a", "a"), "问过了");
        assert!(!due(None, serves, false, "", ""), "没连服务端");
        assert!(!due(None, ServerOffer::NotAllowed, false, "a", ""));
        assert!(!due(
            Some(TranscriptionServerBlocker::LocalMode),
            serves,
            false,
            "a",
            ""
        ));
    }

    /// 运行方式进入执行位置的判定链，顺序与 Router 一致（ADR-126 ①、ADR-193）。
    #[test]
    fn the_mode_enters_the_reason_chain_in_router_order() {
        let server = crate::cloud::ComputeEndpoint::OfficialCloud("https://api.example".to_owned());
        let with_mode = |value: &str| {
            let mut settings = Settings::with_defaults();
            settings.set("ai.compute_mode", value);
            settings
        };
        let chat = |settings: &Settings, on_server: bool, local_leg: bool| {
            compute_route(
                settings,
                &policy_of(settings),
                &server,
                "chat",
                on_server,
                local_leg,
                crate::ipc::ServerOffer::Serves,
            )
        };

        // 云端：连上即用；向量也交出去。
        let cloud = with_mode("cloud");
        assert_eq!(
            chat(&cloud, true, true).reason,
            ComputeRouteReason::ServerDefault
        );
        assert_eq!(
            compute_route(
                &cloud,
                &policy_of(&cloud),
                &server,
                "embedding",
                true,
                true,
                crate::ipc::ServerOffer::Serves,
            )
            .reason,
            ComputeRouteReason::ServerDefault
        );

        // 本机：三条能力都不外发。
        let local = with_mode("local");
        for capability in ["chat", "embedding", "transcription"] {
            let route = compute_route(
                &local,
                &policy_of(&local),
                &server,
                capability,
                false,
                true,
                crate::ipc::ServerOffer::Serves,
            );
            assert_eq!(route.reason, ComputeRouteReason::ModeLocal, "{capability}");
        }

        // 自定义里对话选了本机：只有这一格不外发。
        let mut custom = with_mode("custom");
        custom.set("ai.compute_custom_interactive", "local");
        let route = chat(&custom, false, true);
        assert_eq!(route.reason, ComputeRouteReason::ModeLocal);

        // 选了本机模型不改变在哪跑（TDD-04 §2.4）；隐私闸压过一切。
        let mut chosen = with_mode("cloud");
        chosen.set("ai.local_model.chat", "qwen3.5-0.8b-q8_0-gguf");
        assert_eq!(
            chat(&chosen, true, true).reason,
            ComputeRouteReason::ServerDefault
        );
        let mut strict = with_mode("local");
        strict.set("privacy.strict_local", true);
        assert_eq!(
            chat(&strict, false, true).reason,
            ComputeRouteReason::StrictLocal
        );

        // 认不出的值按本机：一个笔误不能让内容开始外发。
        assert_eq!(
            compute_choice(&with_mode("clouds")).0,
            luna_core::ComputeMode::Local
        );
    }

    /// 额度用完（ADR-193 ③）：在本机跑并说明是额度；选了「本机」的人看到的仍是自己的选择。
    #[test]
    fn an_exhausted_quota_is_named_unless_the_user_already_chose_local() {
        let server = crate::cloud::ComputeEndpoint::OfficialCloud("https://api.example".to_owned());
        let reason = |mode: &str| {
            let mut settings = Settings::with_defaults();
            settings.set("ai.compute_mode", mode);
            let mut policy = policy_of(&settings);
            policy.account.text_exhausted = Some(luna_core::ExhaustedReason::Quota);
            compute_route(
                &settings,
                &policy,
                &server,
                "chat",
                false,
                true,
                crate::ipc::ServerOffer::Exhausted,
            )
            .reason
        };
        assert_eq!(reason("auto"), ComputeRouteReason::QuotaExhausted);
        assert_eq!(reason("cloud"), ComputeRouteReason::QuotaExhausted);
        assert_eq!(reason("local"), ComputeRouteReason::ModeLocal);
        assert_eq!(
            transcription_server_blocker(
                crate::cloud::ComputeLocation::OfficialCloud,
                false,
                crate::ipc::ServerOffer::Exhausted
            ),
            Some(TranscriptionServerBlocker::QuotaExhausted)
        );
    }

    /// 组织没开放的能力（R4b）：服务端在，但这一条在本机跑，理由如实说「组织未开放」——
    /// 不能混进「服务端不可用」（那句话会把用户送去查网络）。严格本地仍在它之前。
    #[test]
    fn a_capability_the_organization_did_not_allow_says_so() {
        let server = crate::cloud::ComputeEndpoint::LunarcaServer("https://org.example".to_owned());
        let route = compute_route(
            &Settings::with_defaults(),
            &luna_core::ComputePolicy::default(),
            &server,
            "transcription",
            false,
            true,
            crate::ipc::ServerOffer::NotAllowed,
        );
        assert_eq!(route.reason, ComputeRouteReason::ServerNotAllowed);
        assert_eq!(route.location, ModelExecutionLocation::Device);

        let mut strict = Settings::with_defaults();
        strict.set("privacy.strict_local", true);
        let route = compute_route(
            &strict,
            &policy_of(&strict),
            &server,
            "chat",
            false,
            true,
            crate::ipc::ServerOffer::NotAllowed,
        );
        assert_eq!(route.reason, ComputeRouteReason::StrictLocal);
    }

    /// 服务端没给这一项配上游（ADR-041 ①）：在本机跑，理由说「服务端尚未配置」——不能说成
    /// 「组织未开放」（那会把用户送去找管理员，而该动的是部署方）。
    #[test]
    fn a_capability_the_deployment_has_not_configured_says_so() {
        let server = crate::cloud::ComputeEndpoint::OfficialCloud("https://api.example".to_owned());
        let route = compute_route(
            &Settings::with_defaults(),
            &luna_core::ComputePolicy::default(),
            &server,
            "chat",
            false,
            true,
            crate::ipc::ServerOffer::NotConfigured,
        );
        assert_eq!(route.reason, ComputeRouteReason::ServerNotConfigured);
        assert_eq!(route.location, ModelExecutionLocation::Device);
    }

    /// 服务端转写的三个闸（同意、严格本地、「本机」档）只有一个判据（ADR-126 ①）。
    #[test]
    fn server_transcription_needs_consent_and_both_gates_open() {
        let mut consented = Settings::with_defaults();
        consented.set("provider.remote_asr_enabled", true);
        assert!(server_transcription_allowed(&consented));

        let mut strict = consented.clone();
        strict.set("privacy.strict_local", true);
        assert!(!server_transcription_allowed(&strict));

        let mut local_only = consented.clone();
        local_only.set("ai.compute_mode", "local");
        assert!(
            !server_transcription_allowed(&local_only),
            "「本机」档不得把音频交给服务端"
        );
        assert!(
            !server_transcription_allowed(&Settings::with_defaults()),
            "没给过同意就不该允许"
        );
    }
}
