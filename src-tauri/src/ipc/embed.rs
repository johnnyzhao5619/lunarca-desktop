//! 语义检索底座（PRD-16 §3.6 /
//! ADR-027）：建库、查询、内存矩阵。
//!
//! 分工与既有域一致：**算法在 `luna_vault`（`chunk` 分块 / `semantic` 余弦与 RRF，纯函数
//! 可无头单测）**，本模块只做编排——读设置、走 AI 主干拿向量、落派生索引、持内存矩阵。
//!
//! # 三条本模块特有的纪律
//!
//! 1. **内存矩阵必须能被整体作废**（ADR-025 的本批次考点）：切库、换到另一套索引、建库写入之后
//!    都要作废。矩阵是「派生数据的派生数据」，任何一层变了它就是陈旧的——而陈旧的矩阵不会
//!    报错，只会安静地按上一个库的内容排序。故它藏在 [`invalidate_matrix`] 一个入口后面，
//!    调用点逐一登记在切库交接表（TDD-06 §12）。
//! 2. **缺模型是诚实降级，不是失败**（PRD-16-029）：没装嵌入模型 / 矩阵还空着，`semantic_hits` 一律返回空，检索退回纯关键词且**与批次 1 逐字节一致**。
//!    绝不把一个 404 当成"库里没有相关内容"。
//! 3. **建库耗时是十分钟级的**（S16 实测万片约 40 分钟），故全量建库照搬 graph.rs 全库重扫
//!    那套六要素骨架（预检盘点 → 确认卡给数字 → 单例后台逐篇 → 进度事件 + 快照 →
//!    连败中止 → 终局通知），而不是一个转圈等的模态。
//!
//! 脱敏（TDD-12）：日志只出路径与计数。**向量与笔记正文同级**——嵌入反演已是公开结果，
//! 把向量当"一串无意义的数字"打进日志与打印正文没有本质区别。

use super::*;
use luna_core::{Job, JobEvent, JobOrigin, Priority, ResultPayload};
use luna_vault::{EmbeddingIndexIdentity, SemanticHit, VectorMatrix, SERVER_DIGEST_PREFIX};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// 一个 Job 一批多少段（S16 实测：批 8 即到吞吐平台，故取 16——吞吐无损，而单请求更短
/// 意味着取消更灵敏、进度更细）。
///
/// ⚠️ **这个数是本机口径**：S16 是对着本机运行时测的，那里一次往返的固定
/// 开销可以忽略。走服务端时每 16 片要付一次网络往返（1 万片 = 625 次），而服务端单批
/// 上限是 512——即落点在服务端时这个值几乎肯定偏小。**不据此就改数**：没有对着真实
/// 服务端测过之前调它，只是把一个有实测背书的值换成一个拍的值，而更大的批同时会让
/// 取消变迟钝、进度变粗、并更容易撞上那条 120 秒超时。要改先测。
const EMBED_BATCH: usize = 16;
// 嵌入 profile 表与向量契约住在 luna-vault（与 `luna bench-embed` 同一份，PRD-10-017）。
pub(crate) use luna_vault::{
    embedding_profile, engine_entry_profile_key, normalize_embedding_vectors, profile_texts,
    EmbeddingProfile, VectorContract,
};

/// 语义路一次取回多少个分片命中：同一篇长笔记会占掉几十个，问过同样问题的旧对话也排在前面、
/// 却不能当依据（`Vault::retrieve` 里滤掉），取少了就轮不到真正有答案的那几篇。
pub(crate) const SEMANTIC_HIT_LIMIT: usize = 200;
/// 连续失败即中止（与 graph.rs 重扫同一阈值与理由：引擎不可用时磨完全库只是浪费）。
const HALT_AFTER_CONSECUTIVE_FAILURES: u32 = 3;
/// 嵌入服务不可用（`PROVIDER_UNAVAILABLE`）时同一篇的退避重试：启动早期本机引擎还没开始监听、
/// 运行中短暂掉线都靠它扛过去。退完仍不可用就停下、等下一次触发（开库扫描 / 算力重配）再试，
/// 不计入连败——那不是这篇笔记的错（2026-12-09 真机：启动即补建，三篇全败后整轮放弃）。
const UNAVAILABLE_BACKOFF: [std::time::Duration; 3] = [
    std::time::Duration::from_secs(5),
    std::time::Duration::from_secs(15),
    std::time::Duration::from_secs(45),
];

/// 模型槽只接收完成 Lunarca Profile 与分块基准的目标（ADR-143）。“运行时能 embed”不足以进入
/// 生产索引：`whisper-*`、导入条目都不是经审核的嵌入模型。
pub(crate) fn assignment_target_supported(target_id: &str) -> bool {
    luna_vault::production_embedding_entry(target_id)
}

/// 嵌入槽此刻指向的随包引擎条目——**只有引擎清单里登记为嵌入模型时才算**。
/// 指向一个还没装（或装的是对话模型）的条目 id 时为 `None`，就绪判定据此报「未安装」。
fn embed_engine_entry(state: &AppState) -> Option<crate::local_engine::EngineModelRef> {
    let id = effective_assignment_target(&state.settings_snapshot(), "default_embedding")?;
    state
        .engine_models_snapshot()
        .into_iter()
        .find(|m| m.id == id && m.kind == crate::local_engine::EngineModelKind::Embed)
}

/// 嵌入槽是否指向一个随包引擎条目 id（不论装没装）。
fn embed_targets_engine(state: &AppState) -> bool {
    embed_model(state).is_some()
}

/// 嵌入能力此刻的就绪结论。**稳定 code**：IPC 原样透出，前端按 code 取文案，不解析人话。
///
/// 五种「用不了」必须各说各的，绝不并成一个 `available: false`：它们的下一步动作完全
/// 不同（去分配 / 去下载模型 / 把引擎跑起来 / 等基准通过），而把「引擎没跑」说成
/// 「模型没装」会引导用户去重装一个已经装好的模型——这正是既有验收轮修过的一处谎报。
pub(crate) enum EmbeddingReadiness {
    Ready(Box<luna_vault::EmbeddingIndexIdentity>),
    /// 没有解析出嵌入目标（槽位空且无设备策略）。
    NoModel,
    /// 目标不在 Lunarca 审核过的 profile 表里。
    UnsupportedModel,
    /// 有 profile 但分块基准未通过（Qwen3-Embedding 三档当前如此），不得进生产索引。
    ProfileUnverified,
    /// 运行时可达但目录里没有这个模型（或未报告权重摘要）。
    NotInstalled,
    /// 嵌入由服务端托管，而注册表里此刻没有服务端嵌入 Provider（装配还没跟上）。**不是**
    /// 模型没装：把它报成 `NotInstalled` 会把用户支去下载一个本就该在服务端跑的模型。
    ServerUnavailable,
}

impl EmbeddingReadiness {
    pub(crate) const fn as_str(&self) -> &'static str {
        match self {
            Self::Ready(_) => "ready",
            Self::NoModel => "no_model",
            Self::UnsupportedModel => "unsupported_model",
            Self::ProfileUnverified => "profile_unverified",
            Self::NotInstalled => "not_installed",
            Self::ServerUnavailable => "server_unavailable",
        }
    }
}

/// 本机能不能接手向量（ADR-187 ⑦）：运行方式不是「云端」，且默认嵌入模型已经装在随包引擎里。
fn prefers_local_embedding(state: &AppState, settings: &luna_config::Settings) -> bool {
    state.compute_policy(settings).effective_mode() != luna_core::ComputeMode::Cloud
        && embed_engine_entry(state).is_some()
}

/// 默认嵌入模型此刻装在随包引擎里吗（算力卡说「本机有没有这条腿」用，与装配同一事实）。
pub(crate) fn local_embedding_installed(state: &AppState) -> bool {
    embed_engine_entry(state).is_some()
}

/// 当前库里的各套索引（最多两套）。没开库、读不到都算没有。
fn embedding_sets(state: &AppState) -> Vec<luna_vault::EmbeddingSet> {
    state
        .vault
        .lock()
        .ok()
        .and_then(|guard| guard.as_ref()?.embedding_sets().ok())
        .unwrap_or_default()
}

/// 检索此刻用的那一套。
fn current_set(state: &AppState) -> Option<EmbeddingIndexIdentity> {
    embedding_sets(state)
        .into_iter()
        .find(|set| set.is_current)
        .map(|set| set.identity)
}

/// 服务端此刻肯替这个账户算向量、用户也没有把它限定在本机。升级前关过语义检索、或把它固定在本机
/// 的人不交给服务端，直到他自己重选运行方式（`apply_setting_side_effects`）。
fn server_may_embed(
    state: &AppState,
    settings: &luna_config::Settings,
    target: &crate::cloud::ComputeEndpoint,
) -> bool {
    target.is_server()
        && matches!(
            state.server_offer("embed"),
            crate::ipc::ServerOffer::Serves | crate::ipc::ServerOffer::Exhausted
        )
        && !settings
            .get_bool(luna_config::Settings::SEMANTIC_LOCAL_ONLY_KEY)
            .unwrap_or(false)
}

/// 新的向量此刻该不该由服务端产出——**装配的唯一判据**，算力卡问的也是它。
///
/// 连着服务端、组织开放了嵌入时默认服务端（ADR-037）；本机装了嵌入模型、运行方式
/// 又不是「云端」就改由本机，但**跟随当前库正在用的那一套**：它建在服务端就继续用服务端，
/// 不替用户发起一次全库重建，直到他自己选了改用本机（ADR-187 ⑦）。额度用完也不换：换落点等于全库
/// 重建（ADR-193 ③）。
pub(crate) fn embedding_uses_server(
    state: &AppState,
    settings: &luna_config::Settings,
    target: &crate::cloud::ComputeEndpoint,
) -> bool {
    let stays_on_server = || {
        let sets = embedding_sets(state);
        sets.iter()
            .any(|set| set.is_current && set.identity.off_device())
            && !sets.iter().any(|set| set.is_chosen)
    };
    server_may_embed(state, settings, target)
        && (!prefers_local_embedding(state, settings) || stays_on_server())
}

/// 按**当前库**重新装配嵌入：落点跟随库里正在用的那一套，所以换了库就得重判一次。
/// 切库与启动装载都经 `spawn_background_scan` 调到这里。
pub(crate) fn refresh_embed_provider_for_vault(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    refresh_embed_provider(
        &state,
        crate::cloud::evaluate_for(app),
        Arc::new(crate::cloud_bearer::CloudBearer::new(app.clone())),
    );
}

/// 这个嵌入 Provider 此刻装着吗。
fn registered(state: &AppState, id: &str) -> bool {
    state
        .provider_registry
        .get(&luna_core::ProviderId::from(id))
        .is_some()
}

/// 哪一方算：服务端那一个，还是随包引擎那一个。
const fn provider_on(server: bool) -> &'static str {
    if server {
        luna_provider::CLOUD_EMBED_PROVIDER_ID
    } else {
        luna_provider::LOCAL_EMBED_PROVIDER_ID
    }
}

/// 新的向量此刻由服务端算吗。
///
/// **问装配结果，不重算一遍落点。** 装配已经做过这个判断（[`refresh_embed_provider`]），
/// 再算一次就是第二处判据；而这两处一旦分叉，**索引身份就会与真正产出向量的那一方对不上**
/// ——两个向量空间被写进同一份索引，余弦从此没有意义，而症状只是"搜得不太准"。
pub(super) fn embeds_on_server(state: &AppState) -> bool {
    registered(state, provider_on(true)) && !state.embed_server_answers_only.load(Ordering::Relaxed)
}

/// 正在用的索引建在服务端，而运行方式是「本机」：服务端那一方既不收正文也不答提问（路由挡下），
/// 能做的只有「改用本机并重建」。
fn server_blocked(state: &AppState) -> bool {
    let policy = state.compute_policy(&state.settings_snapshot());
    embeds_on_server(state) && policy.effective_mode() == luna_core::ComputeMode::Local
}

/// 其中一方此刻会产出哪个向量空间；拿不到时如实说明是**哪一种**拿不到。
/// 摘要缺失时宁可不可用，也不以模型名冒充权重身份。
///
/// # 服务端那一档不问本机引擎
///
/// `runtime_digest` 的来源随落点分两条。此前只有本机那条：向本机引擎要权重摘要。落点在
/// 服务端时本机**根本没有那个权重**，于是这里必然回 `NotInstalled`
/// ——拿不到身份，索引写入整条不执行，语义检索静默退回纯
/// 关键词。表现是：设置页写着「AI 由服务端提供」，而语义索引是唯一**完全不生效**的那一项，
/// 且不报任何错。服务端 `embed` 接入若不同批改这里，等于没接。
///
/// 服务端那一档的身份取 `server:<服务端分桶>:<模型>`：
/// - **前缀 `server:` 是刻意的**——它不是权重哈希，不能让下一个人以为它是。服务端不下发
///   权重摘要（`/inference/v1/models` 只有标识/展示名/能力/窗口），假装有一个才是错的。
/// - 因此**换落点会让索引身份变化，触发全库重建**。这不是遗憾，是唯一诚实的选择：我们
///   无法证明服务端跑的是与本机同一版权重，而赌错的代价是两个向量空间被混进同一份索引
///   ——一个不报错、也几乎无法归因的检索质量下降。`EmbeddingIndexIdentity` 存在的全部
///   理由就是不让这件事发生。
fn identity_on(state: &AppState, server: bool) -> EmbeddingReadiness {
    let Some(model) = embed_model(state) else {
        return EmbeddingReadiness::NoModel;
    };
    let Some(profile) = embedding_profile(&model) else {
        return EmbeddingReadiness::UnsupportedModel;
    };
    let Some(policy) = profile.chunk_policy else {
        return EmbeddingReadiness::ProfileUnverified;
    };
    let runtime_digest = if server {
        // 地址取云客户端此刻指向的那一台：服务端那一个只在 `is_server()` 那两档装上，
        // 而那两档的 `ComputeEndpoint::url()` 恒等于它。故这不是第二处地址派生。
        let api_base = state.cloud_server().origin;
        format!(
            "{SERVER_DIGEST_PREFIX}{}:{model}",
            luna_cloud::config::server_bucket(&api_base)
        )
    } else if embed_targets_engine(state) {
        // 随包引擎：权重摘要取安装 / 导入时记下的 sha256，不必问引擎（它甚至可以还没起）。
        // 没在引擎清单里 = 没装。
        let Some(entry) = embed_engine_entry(state) else {
            return EmbeddingReadiness::NotInstalled;
        };
        let Some(digest) = entry.digest.filter(|d| !d.trim().is_empty()) else {
            return EmbeddingReadiness::NotInstalled;
        };
        let Ok(dimension) = u32::try_from(profile.native_dimension) else {
            return EmbeddingReadiness::UnsupportedModel;
        };
        // 身份的 `target_id` 是**条目 id**而不是 profile 的身份串：同一模型换了量化或来源就
        // 换身份，全库重建一次，这是对的。
        return EmbeddingReadiness::Ready(Box::new(EmbeddingIndexIdentity {
            target_id: entry.id,
            runtime_digest: format!("sha256:{digest}"),
            dimension,
            profile_version: profile.profile_version,
            normalization: "l2".to_owned(),
            chunk_policy_id: policy.id.to_owned(),
        }));
    } else {
        // 既不在服务端、也不是随包引擎条目：只剩「服务端托管而装配还没装上」这一种（模型
        // 缺失 / 审核不过已在上方各自返回）。**以注册表为准**，不越过装配直接问引擎——
        // 同一事实两处判定必然分叉（真机第八轮）。
        return EmbeddingReadiness::ServerUnavailable;
    };
    let Ok(dimension) = u32::try_from(profile.native_dimension) else {
        return EmbeddingReadiness::UnsupportedModel;
    };
    EmbeddingReadiness::Ready(Box::new(EmbeddingIndexIdentity {
        target_id: profile.target_id.to_owned(),
        runtime_digest,
        dimension,
        profile_version: profile.profile_version,
        normalization: "l2".to_owned(),
        chunk_policy_id: policy.id.to_owned(),
    }))
}

/// 新的向量此刻写进哪个空间（落点那一方的，见 [`identity_on`]）。
pub(crate) fn resolve_embedding_identity(state: &AppState) -> EmbeddingReadiness {
    let server = embeds_on_server(state);
    match identity_on(state, server) {
        // 装了但 Provider 不在注册表 = 装配没跟上，同样不可用。
        EmbeddingReadiness::Ready(_) if !server && !registered(state, provider_on(false)) => {
            EmbeddingReadiness::NotInstalled
        }
        readiness => readiness,
    }
}

/// 建库与保存要的就是那个空间。带上就绪码：凭据不可读与引擎不可达的下一步动作完全不同，只报
/// 「身份不可用」等于让人从头猜。
fn writing_space(state: &AppState) -> Result<EmbeddingIndexIdentity, String> {
    match resolve_embedding_identity(state) {
        EmbeddingReadiness::Ready(space) => Ok(*space),
        not_ready => Err(format!(
            "EMBED_RUNTIME_IDENTITY_UNAVAILABLE: {} ({})",
            embed_model(state).unwrap_or_default(),
            not_ready.as_str()
        )),
    }
}

/// 算出这个空间的那一方此刻装着、算出来的也还是这个空间：提问才能拿它来查。
fn computes(state: &AppState, space: &EmbeddingIndexIdentity) -> bool {
    let server = space.off_device();
    registered(state, provider_on(server))
        && matches!(identity_on(state, server), EmbeddingReadiness::Ready(now) if *now == *space)
}

/// 此刻可以往这一套里写。服务端那一套只在新的向量本来就由服务端算时才写：只留着答提问的
/// 旧索引不再收正文（ADR-198 ④）。
fn can_fill(state: &AppState, space: &EmbeddingIndexIdentity) -> bool {
    computes(state, space) && (!space.off_device() || embeds_on_server(state))
}

/// 契约违规 → 一条日志（带形状事实）+ 一句本地化说明（带稳定码）。
fn vector_contract_error(
    i18n: BackendCopy<'_>,
    profile: EmbeddingProfile,
    violation: VectorContract,
) -> String {
    eprintln!(
        "[embed] 引擎返回的向量不符合约定：{} （{} profile v{}）",
        violation.detail(),
        profile.target_id,
        profile.profile_version
    );
    coded_error_with(i18n, violation.code(), "embed-vector-contract")
}

// ── 设置与能力 ──────────────────────────────────────────────────────────────

/// 当前有效嵌入模型（由五槽模型分配解析；未知/缺失在调用处诚实降级）。
#[must_use]
pub(crate) fn embed_model(state: &AppState) -> Option<String> {
    // 随包引擎的嵌入条目取它所属的 profile 键（维度 / 分块基准是模型的属性，与它跑在哪儿无关）。
    // 「这批向量由谁产出」由 `resolve_embedding_identity` 按注册表判，不在这里判。
    effective_assignment_target(&state.settings_snapshot(), "default_embedding")
        .and_then(|id| engine_entry_profile_key(&id).map(str::to_owned))
}

/// 按当前设置与**算力落点**注册/下线嵌入 Provider。
///
/// 配了模型即 `register_or_replace`；未配即从 registry 移除——留一个指着空模型名的死
/// Provider 会让路由匹配到它然后必然失败，而那与"没有这个能力"是两种不同的用户体验
/// （后者诚实降级，前者是一串错误）。与 `refresh_realtime_llm_provider` 同一形态。
///
/// # 嵌入跟着分配目标走
///
/// 显式 `service:` 走服务端，显式本机条目留在本机；只有未显式分配时，连接服务端才按
/// ADR-037 默认使用服务端算力。端点存在不能覆盖用户选择，否则设置页与字节去向相反。
///
/// **换落点会触发全库重建**（`EmbeddingIndexIdentity` 的 `runtime_digest` 随之变化，
/// 理由见 [`identity_on`]）。这不是遗憾：我们无法证明服务端跑的是与本机
/// 同一版权重，而赌错的代价是两个向量空间被混进同一份索引——不报错、也无法归因。
///
/// # 另一方只在检索还要用它时留着
///
/// 正在用的那一套归另一方时，那一方也装着，替它算提问的向量，新的一套建完整就撤下。两方不会
/// 互相顶替：每次嵌入都钉着要哪一方（路由只问那一个）。服务端那一方只替提问留着时，要求
/// 用户没有把算力收在本机（ADR-198 ④）。
pub(crate) fn refresh_embed_provider(
    state: &AppState,
    availability: crate::cloud::CloudAvailability,
    bearer: Arc<dyn luna_provider::asr_remote::BearerSource>,
) {
    let settings = state.settings_snapshot();
    let target = crate::ipc::compute_endpoint_source(availability, &state.cloud_server());
    // 组织没开放嵌入（R4b）就不装服务端那一个：嵌入没有失败回落（向量空间是索引身份），
    // 只能事先就选对。
    let on_server = embedding_uses_server(state, &settings, &target);
    let current = current_set(state);
    let server_answers = !on_server
        && current
            .as_ref()
            .is_some_and(EmbeddingIndexIdentity::off_device)
        && server_may_embed(state, &settings, &target)
        && state.compute_policy(&settings).effective_mode() != luna_core::ComputeMode::Local;
    let local_answers = on_server && current.is_some_and(|space| !space.off_device());
    state
        .embed_server_answers_only
        .store(server_answers, Ordering::Relaxed);

    let profile = embed_model(state).as_deref().and_then(embedding_profile);
    match profile.filter(|_| on_server || server_answers) {
        Some(profile) => state.provider_registry.register_or_replace(Arc::new(
            luna_provider::CloudEmbedProvider::new(luna_provider::CloudEmbedConfig {
                api_base: target.url().to_owned(),
                display_name: "服务端嵌入".to_owned(),
                profile_id: profile.cloud_profile_id.to_owned(),
                bearer,
                gate: state.outbound_gate(),
            }),
        )),
        None => {
            state
                .provider_registry
                .remove(&luna_core::ProviderId::from(provider_on(true)));
        }
    }
    // 随包引擎：只有条目真在引擎清单里才装；指向没装的条目时不留一个注定失败的 Provider
    // （就绪判定会如实说「未安装」）。
    match embed_engine_entry(state).filter(|_| profile.is_some() && (!on_server || local_answers)) {
        Some(entry) => state.provider_registry.register_or_replace(Arc::new(
            luna_provider::EmbedHttpProvider::new(luna_provider::EmbedHttpConfig::local_engine(
                state.local_engine_source(),
                entry.id,
            )),
        )),
        None => {
            state
                .provider_registry
                .remove(&luna_core::ProviderId::from(provider_on(false)));
        }
    }
    invalidate_matrix(state);
}

// ── 内存矩阵（懒加载 + 整体作废）─────────────────────────────────────────────

/// 作废内存矩阵。**切库 / 正在用的那一套有写入之后必须调用**（ADR-025）。
pub(crate) fn invalidate_matrix(state: &AppState) {
    if let Ok(mut guard) = state.embed_matrix.lock() {
        *guard = None;
    }
}

/// 正在用的那一套与它的内存矩阵（懒加载：第一次查询时从 `index.sqlite` 读全部向量并建矩阵）。
/// 只为正在用的那一套建：另一套不占内存。
///
/// 懒加载而不是启动时预热：一个没开过语义检索的用户不该在启动路径上多付一次全表扫 +
/// 几十 MB 分配。首次查询多花的那几十毫秒，与它省掉的启动开销不是一个量级。
fn current_matrix(state: &AppState) -> Option<(EmbeddingIndexIdentity, Arc<VectorMatrix>)> {
    let current = current_set(state)?;
    if let Ok(guard) = state.embed_matrix.lock() {
        // 换过一套之后，缓存里的那份不算数。
        if let Some(cached) = guard.as_ref().filter(|(space, _)| *space == current) {
            return Some(cached.clone());
        }
    }
    let built = {
        let guard = state.vault.lock().ok()?;
        Arc::new(guard.as_ref()?.vector_matrix(&current).ok()?)
    };
    let cached = (current, built);
    if let Ok(mut guard) = state.embed_matrix.lock() {
        *guard = Some(cached.clone());
    }
    Some(cached)
}

// ── 一次批量嵌入（走单一 AI 主干，ADR-001）───────────────────────────────────

/// 提交一批文本并取回向量。条数不符即判失败（对不上号的向量比没有更糟）。
///
/// **优先级由调用方给，不是恒 Background**：建库是全库尺度的批量任务（Background，
/// 绝不与用户抢队），而**查询侧那一次嵌入是用户正在等的**——两者同档的话，提问时的那
/// 一次会老老实实排在整场建库（S16：万片约 40 分钟）后面，表现出来就是"问一句话转了十分钟"。
///
/// `server` = 钉着要哪一方算：换一方就是另一个向量空间。
async fn embed_texts(
    state: &AppState,
    server: bool,
    texts: Vec<String>,
    priority: Priority,
    purpose: luna_core::EmbeddingPurpose,
    profile: EmbeddingProfile,
    local_only: bool,
) -> Result<Vec<Vec<f32>>, String> {
    let expected = texts.len();
    if expected == 0 {
        return Ok(Vec::new());
    }
    let i18n = state.copy();
    let texts = profile_texts(profile, purpose, texts);
    let mut job = Job::new(
        luna_core::JobKind::Embed { purpose, texts },
        JobOrigin::Embed,
    );
    job.priority = priority;
    job.routing.local_only = local_only || state.strict_local();
    job.routing.preferred_provider = Some(provider_on(server).into());

    let mut handle = state.queue.submit(job);
    while let Some(event) = handle.recv().await {
        match event {
            JobEvent::Finished(result) => {
                return match result.payload {
                    ResultPayload::Embeddings(vectors) if vectors.len() == expected => {
                        normalize_embedding_vectors(vectors, profile)
                            .map_err(|violation| vector_contract_error(i18n, profile, violation))
                    }
                    ResultPayload::Embeddings(vectors) => Err(vector_contract_error(
                        i18n,
                        profile,
                        VectorContract::Count {
                            expected,
                            got: vectors.len(),
                        },
                    )),
                    _ => Err(vector_contract_error(
                        i18n,
                        profile,
                        VectorContract::NotVectors,
                    )),
                };
            }
            JobEvent::Failed(err) => {
                // **只发码，诊断串进日志**（ADR-108）：`{err}` 是 `JobError` 的
                // `Display`，它的受众是开发者（ADR-101 ②）——拼进 IPC 返回串等于把一句
                // 不随界面语言变的诊断摆到用户面前，而界面本来就有按码取的本地化文案
                // （`common:failure.*`）。这三处是 ADR-101 ② 点名的最后障碍。
                eprintln!("[job] 失败 code={} detail={err}", err.code());
                return Err(err.code().to_owned());
            }
            JobEvent::Cancelled => {
                return Err(coded_error_with(i18n, "EMBED_CANCELLED", "embed-cancelled"))
            }
            _ => {}
        }
    }
    Err(coded_error_with(i18n, "EMBED_NO_RESULT", "embed-no-result"))
}

// ── 查询侧 ──────────────────────────────────────────────────────────────────

/// 本轮语义那一半的状态（稳定码，随透明行下发；前端按码取文案，不解析人话）。
///
/// 降级仍不报错（PRD-16-029），但必须**看得见**：此前几种「不成立」在界面上和「库里没有」
/// 一模一样，用户只看到答不出（评审 2026-12-08：真机库 40 篇、向量 0 条而无任何提示）。
/// 模型不可用的几种直接沿用 [`EmbeddingReadiness`] 的码，不另造一套。
#[derive(Debug, Clone, Copy, Serialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SemanticState {
    /// 语义命中已参与本轮检索。
    Ready,
    /// 模型就绪、没有查得了的索引，补建正在跑。
    Building,
    /// 模型就绪、没有查得了的索引，也没有补建在跑。
    NoVectors,
    NoModel,
    UnsupportedModel,
    ProfileUnverified,
    NotInstalled,
    ServerUnavailable,
    /// 本次问题的嵌入失败（引擎忙 / 刚被取消 / 网络）。
    QueryFailed,
}

impl SemanticState {
    fn from_readiness(readiness: &EmbeddingReadiness) -> Self {
        match readiness {
            EmbeddingReadiness::Ready(_) => Self::Ready,
            EmbeddingReadiness::NoModel => Self::NoModel,
            EmbeddingReadiness::UnsupportedModel => Self::UnsupportedModel,
            EmbeddingReadiness::ProfileUnverified => Self::ProfileUnverified,
            EmbeddingReadiness::NotInstalled => Self::NotInstalled,
            EmbeddingReadiness::ServerUnavailable => Self::ServerUnavailable,
        }
    }
}

/// 有没有一次全量建库（含自动补建）在跑。
fn rebuild_running(state: &AppState) -> bool {
    state
        .embed_rebuild
        .lock()
        .map(|guard| guard.cancel.is_some())
        .unwrap_or(false)
}

/// 问题 → 语义命中（供 `RetrieveOptions::semantic`）+ 本轮语义状态。
///
/// **一律不报错**：语义是增值能力，任何一步不成立都返回空命中、让调用方走纯关键词
/// （PRD-16-029 诚实降级）；不成立的是哪一种由 [`SemanticState`] 如实带回透明行。
/// `keep` = 只看哪些笔记：取前几名之前就筛，别的空间不占名额（ADR-195 ⑦）。
pub(crate) async fn semantic_hits(
    state: &AppState,
    question: &str,
    keep: impl Fn(&str) -> bool,
) -> (Vec<SemanticHit>, SemanticState) {
    let Some(model) = embed_model(state) else {
        return (Vec::new(), SemanticState::NoModel);
    };
    let Some(profile) = embedding_profile(&model) else {
        return (Vec::new(), SemanticState::UnsupportedModel);
    };
    let readiness = resolve_embedding_identity(state);
    if !matches!(readiness, EmbeddingReadiness::Ready(_)) {
        return (Vec::new(), SemanticState::from_readiness(&readiness));
    }
    // 只认建完整了的那一套：建到一半就拿来查，等于把「还没建到」说成「库里没有」。新的一套在建时用的
    // 是旧的，前提是算出它的那一方还在。
    let Some((space, matrix)) = current_matrix(state)
        .filter(|(space, matrix)| !matrix.is_empty() && computes(state, space))
    else {
        // 不必为一次注定无果的查询去跑模型。
        let pending = if rebuild_running(state) {
            SemanticState::Building
        } else {
            SemanticState::NoVectors
        };
        return (Vec::new(), pending);
    };
    if question.trim().is_empty() {
        return (Vec::new(), SemanticState::Ready);
    }
    // 用户正在等这一句的答案 → Interactive（见 `embed_texts` 的纪律说明）。
    let Ok(mut vectors) = embed_texts(
        state,
        space.off_device(),
        vec![question.to_owned()],
        Priority::Interactive,
        luna_core::EmbeddingPurpose::Query,
        profile,
        false,
    )
    .await
    else {
        // 脱敏：不打印问题原文，也不打印向量。这里连错误码都不记——查询侧失败是高频
        // 路径（引擎正忙/刚被取消），逐次记日志只会把真问题埋掉。
        return (Vec::new(), SemanticState::QueryFailed);
    };
    if vectors.len() != 1 {
        return (Vec::new(), SemanticState::QueryFailed);
    }
    (
        matrix.search_where(&vectors.remove(0), SEMANTIC_HIT_LIMIT, keep),
        SemanticState::Ready,
    )
}

/// 语义能力此刻**真的可用吗**（有嵌入模型 + 库里已有向量）。
///
/// 知识体检的近重复检测据此决定是**跑**还是**诚实跳过**（PRD-16-031）——给一个空结果
/// 冒充"没有重复"，比明说"这一项没跑"糟得多。
pub(crate) fn semantic_ready(state: &AppState) -> bool {
    embed_model(state).is_some()
        && current_matrix(state).is_some_and(|(_, matrix)| !matrix.is_empty())
}

/// 记忆条目两两判定的向量与候选阈值（ADR-185 ⑩ D4）：只用本机嵌入（`local_only`），只认标定过
/// 阈值的 profile。`None` = 没有嵌入模型、profile 没标定或这次嵌入失败——诚实跳过，
/// 等下一轮。
pub(crate) async fn memory_item_vectors(
    state: &AppState,
    texts: Vec<String>,
) -> Option<(f32, Vec<Vec<f32>>)> {
    let profile = embedding_profile(&embed_model(state)?)?;
    let threshold = profile.memory_pair_threshold?;
    match embed_texts(
        state,
        false,
        texts,
        Priority::Background,
        luna_core::EmbeddingPurpose::Document,
        profile,
        true,
    )
    .await
    {
        Ok(vectors) => Some((threshold, vectors)),
        Err(code) => {
            eprintln!("[memory] pairs embed result=failed code={code}");
            None
        }
    }
}

/// 全库近重复分片对（知识体检 T1 的第三项，PRD-16-031）。
///
/// `None` = 语义不可用（缺模型 / 还没建库）——与"算过了、没有重复"是两件事，
/// 故用 `Option` 而不是空 `Vec`：调用方要能把前者如实说出来。
///
/// 计算本体在 `luna_vault::near_duplicates`（LSH 预筛 + **精确余弦复核**，遗留清理轮
/// 已做过规模化），此处只负责取矩阵。
pub(crate) fn near_duplicate_pairs(
    state: &AppState,
    limit: usize,
) -> Option<Vec<luna_vault::NearDuplicate>> {
    let model = embed_model(state)?;
    let profile = embedding_profile(&model)?;
    let threshold = profile.near_duplicate_threshold?;
    let (_, matrix) = current_matrix(state)?;
    if matrix.is_empty() {
        return None;
    }
    Some(luna_vault::near_duplicates(&matrix, threshold, limit))
}

/// 某篇笔记的语义近邻（「相关」页签的静默升级，PRD-16-029）。缺模型/未建库即空。
pub(crate) fn semantic_neighbours(state: &AppState, note_rel: &str, limit: usize) -> Vec<String> {
    if embed_model(state).is_none() {
        return Vec::new();
    }
    current_matrix(state)
        .map(|(_, matrix)| {
            matrix
                .neighbours(note_rel, limit)
                .into_iter()
                .map(|(path, _)| path)
                .collect()
        })
        .unwrap_or_default()
}

// ── 建库：单篇 ──────────────────────────────────────────────────────────────

fn assignment_changed(state: &AppState) -> String {
    coded_error_with(
        state.copy(),
        "EMBED_ASSIGNMENT_CHANGED",
        "embed-assignment-changed",
    )
}

/// 把一篇笔记算进**这一套**（增量与全量共用的唯一执行体）。返回写入的分片数（`0` = 已最新/无内容）。
///
/// `generation` 是发起时的库代际（ADR-025）：分批嵌入是分钟级 await，落盘那一刻校验——
/// 期间切过库就放弃，绝不把上一个库的向量写进新库的索引。
async fn embed_note(
    state: &AppState,
    note_rel: &str,
    space: &EmbeddingIndexIdentity,
    generation: u64,
) -> Result<u32, String> {
    let moved = || assignment_changed(state);
    let profile = embed_model(state)
        .as_deref()
        .and_then(embedding_profile)
        .ok_or_else(moved)?;
    let policy = profile.chunk_policy.ok_or_else(moved)?;
    let (src_hash, chunks, fresh, reusable) = {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        // 排除路径（V4a）不进语义索引：保存时也不嵌，与全量建库的盘点同一口径。
        if vault.exclusions().covers(note_rel) {
            return Ok(0);
        }
        if vault
            .withhold_embedding(note_rel, space)
            .map_err(vault_err)?
        {
            drop(guard);
            invalidate_matrix(state);
            return Ok(0);
        }
        let (src_hash, chunks) = vault
            .chunks_with_fingerprint(note_rel, policy)
            .map_err(vault_err)?;
        (
            src_hash,
            chunks,
            vault.embeddings_fresh(note_rel, space).unwrap_or(false),
            vault.reusable_vectors(note_rel, space).unwrap_or_default(),
        )
    };
    if chunks.is_empty() || fresh {
        return Ok(0);
    }

    // **分片级复用**：正文指纹一改就变，只按它判定的话，改一行会把一篇 40 片的长笔记整篇重嵌（S16：~0.25 秒/片 ≈ 10 秒 GPU）。
    // 故先按**分片文本指纹**捞出仍可用的那些，只把真的变了的送去嵌入。
    let hashes: Vec<String> = chunks
        .iter()
        .map(|c| luna_vault::chunk_fingerprint(&c.text))
        .collect();
    let missing: Vec<usize> = (0..chunks.len())
        .filter(|i| !reusable.contains_key(&hashes[*i]))
        .collect();
    let local_only = super::routed_locally(state, &[note_rel]);

    let mut fresh_vectors: std::collections::HashMap<usize, Vec<f32>> =
        std::collections::HashMap::new();
    // 逐批嵌入。分批而不是一次全发：一篇长纪要能切出几十片，一次请求既撑爆单批预算
    // 也让取消无处插入。
    for batch in missing.chunks(EMBED_BATCH) {
        // 这一批发出去之前再认一次：建到一半换了落点，剩下的正文不能照旧交出去。
        if !can_fill(state, space) {
            return Err(moved());
        }
        let texts: Vec<String> = batch.iter().map(|i| chunks[*i].text.clone()).collect();
        let got = embed_texts(
            state,
            space.off_device(),
            texts,
            Priority::Background,
            luna_core::EmbeddingPurpose::Document,
            profile,
            local_only,
        )
        .await?;
        for (slot, vector) in batch.iter().zip(got) {
            fresh_vectors.insert(*slot, vector);
        }
    }
    // 按分片顺序拼齐：复用的取旧向量，新算的取本轮结果。任一片缺失即整篇不写
    // （对不上号的向量比没有更糟——`put_embeddings` 也会再拦一次）。
    let mut vectors: Vec<Vec<f32>> = Vec::with_capacity(chunks.len());
    for (i, hash) in hashes.iter().enumerate() {
        let Some(vector) = fresh_vectors
            .remove(&i)
            .or_else(|| reusable.get(hash).cloned())
        else {
            return Err(coded_error_with(
                state.copy(),
                "EMBED_SHAPE",
                "embed-shape-chunks-missing",
            ));
        };
        vectors.push(vector);
    }

    if !state.still_current_vault(generation) {
        return Err(coded_error_with(
            state.copy(),
            "EMBED_VAULT_SWITCHED",
            "embed-vault-switched",
        ));
    }
    {
        let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
        let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
        vault
            .put_embeddings(note_rel, space, &src_hash, &chunks, &vectors)
            .map_err(vault_err)?;
    }
    // 正在用的那一套变了 → 内存矩阵陈旧；往另一套里写不影响它。
    if current_set(state).as_ref() == Some(space) {
        invalidate_matrix(state);
    }
    Ok(clamp_u32(chunks.len()))
}

/// 存好的一篇算进此刻还在写的那几套：正在用的，和已经开始建的新一套。上一套与还没开始建的都不碰
/// ——[`can_fill`] 与登记过没有认得出来。先后失败的只报第一个。
async fn embed_saved(state: &AppState, note_rel: &str, generation: u64) -> Result<(), String> {
    writing_space(state)?;
    let mut outcome = Ok(());
    for set in embedding_sets(state) {
        if can_fill(state, &set.identity) {
            let written = embed_note(state, note_rel, &set.identity, generation).await;
            outcome = outcome.and(written.map(|_| ()));
        }
    }
    outcome
}

/// 知识生命周期协调器使用的可等待入口。
///
/// 与 fire-and-forget 的 [`spawn_embed_if_configured`] 不同，这个入口把一次真实嵌入失败
/// 返回给协调器，后者才能在统一知识回执里准确标记 `embed` 降级。设置关闭或没有配置模型
/// 是明确跳过，不是失败。
pub(crate) async fn embed_if_configured(
    app: &tauri::AppHandle,
    note_rel: &str,
) -> Result<(), String> {
    let state = app.state::<AppState>();
    if !note_rel.ends_with(".md") {
        return Ok(());
    }
    if embed_model(&state).is_none() {
        return Ok(());
    }
    embed_saved(&state, note_rel, state.vault_generation()).await
}

/// 增量建库的触发（笔记写盘后，PRD-16-028）。
///
/// 编辑中的保存先经共用的安静期（[`super::quiet`]）才到这里；已经定稿的写入（转写、导入、
/// 对话归档）直接调。[`embed_note`] 第一件事就是比对正文指纹，已最新即 0 成本返回；这里只加
/// 一道 in-flight 去重（同一篇的并发触发只留一个）。
pub(crate) fn spawn_embed_if_configured(app: &tauri::AppHandle, note_rel: &str) {
    let state = app.state::<AppState>();
    if !note_rel.ends_with(".md") || embed_model(&state).is_none() {
        return;
    }
    {
        let Ok(mut inflight) = state.embed_inflight.lock() else {
            return;
        };
        if !inflight.insert(note_rel.to_owned()) {
            return;
        }
    }
    let generation = state.vault_generation();
    let app = app.clone();
    let rel = note_rel.to_owned();
    tauri::async_runtime::spawn(async move {
        let state = app.state::<AppState>();
        let outcome = embed_saved(&state, &rel, generation).await;
        if let Ok(mut inflight) = state.embed_inflight.lock() {
            inflight.remove(&rel);
        }
        if let Err(code) = outcome {
            // 脱敏：只留错误码与路径短标识（TDD-12）。
            eprintln!(
                "[embed] {} 嵌入跳过：{code}",
                crate::log_redact::path_tag(&rel)
            );
        }
    });
}

// ── 建库：全量（六要素骨架，照搬 graph.rs 全库重扫）──────────────────────────

/// 全量建库运行态（`AppState` 持有）：取消令牌在场 = 有一次建库在跑（单例）。
#[derive(Default)]
pub(crate) struct EmbedRebuild {
    /// 取消令牌在场 = 有一次建库在跑。切库交接（TDD-06 §12）也置位它。
    pub(crate) cancel: Option<Arc<AtomicBool>>,
    progress: Option<EmbedProgress>,
}

/// 建库进度事件（`embed://progress`）。逐篇低频（每篇若干次批量嵌入，秒级），无需节流。
#[derive(Debug, Clone, Serialize, Deserialize, Type, Event)]
#[tauri_specta(event_name = "embed://progress")]
pub struct EmbedProgress {
    /// 已处理篇数（含失败）。
    pub done: u32,
    /// 本次总篇数。
    pub total: u32,
    /// 已写入的分片数（进度条的第二维：篇数掩盖不了"这一篇有 40 段"这个事实）。
    pub chunks: u32,
    /// 失败篇数。
    pub failed: u32,
    /// 终态标记。
    pub finished: bool,
    /// 用户主动取消。
    pub cancelled: bool,
    /// 连续失败提前中止（引擎不可用的典型指纹）。
    pub halted: bool,
}

/// 建库预检 DTO：确认卡据此在**点开始之前**陈述代价。
#[derive(Debug, Clone, Serialize, Type)]
pub(crate) struct EmbedPreflightDto {
    /// 当前模型（空 = 未配，前端据此给「去下载」引导而不是开始按钮）。
    pub model: String,
    /// 嵌入能力此刻可用（身份可核实 + profile 基准已过）。
    pub available: bool,
    /// 不可用时的**具体原因**（[`EmbeddingReadiness::as_str`] 的稳定 code；可用时为
    /// `ready`）。前端按它区分「去分配 / 去下载 / 把引擎跑起来」，不合并成一句谎话。
    pub readiness: String,
    /// 待嵌入篇数。
    pub pending: u32,
    /// 待嵌入的**分片**数（耗时按它估，见 `EmbedScan` 的说明）。
    pub pending_chunks: u32,
    /// 已最新的篇数 / 分片数。
    pub fresh: u32,
    pub fresh_chunks: u32,
    /// 无可嵌入内容的篇数。
    pub empty: u32,
    /// 预估耗时（秒；S16 实测约 0.25 秒/片）。**如实给数字**，不说"很快"。
    pub eta_seconds: u32,
    /// 内存矩阵此刻占用的字节数（0 = 还没加载）。
    pub matrix_bytes: u32,
    /// 是否已有一次建库在跑。
    pub running: bool,
    /// 嵌入在服务端跑（建库会把笔记正文发到服务端算向量）。此时不自动补建，只询问一次
    /// （B1，所有者裁决 2026-12-08）。
    pub server_hosted: bool,
    /// 索引建在服务端、运行方式却是「本机」：建不了也查不了，只给「改用本机并重建」。
    pub server_blocked: bool,
    /// 「改用本机并重建」的代价（ADR-187 ⑦）。`None` = 不给这个入口：索引不在服务端、本机没装
    /// 嵌入模型，或运行方式是「云端」。
    pub switch_to_local: Option<EmbedLocalSwitchDto>,
}

/// 把这个库的索引从服务端改到本机要付出什么：本机那一套还缺的都要算（上一套就在本机的只补改过的）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Type)]
pub(crate) struct EmbedLocalSwitchDto {
    /// 要算的篇数。
    pub notes: u32,
    /// 预估耗时（秒，同 `eta_seconds` 的口径）。
    pub eta_seconds: u32,
}

/// S16 实测的单片耗时（秒/片，批 8+ 的平台值 ≈ 0.245s）。预估用它，不用乐观数。
const SECONDS_PER_CHUNK: f64 = 0.25;

fn clamp_u32(n: usize) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}

/// 盘点这一套：哪些篇已最新、哪些还要算。
fn scan_set(
    state: &AppState,
    space: &EmbeddingIndexIdentity,
) -> Result<luna_vault::EmbedScan, String> {
    let policy = embed_model(state)
        .as_deref()
        .and_then(embedding_profile)
        .and_then(|profile| profile.chunk_policy)
        .ok_or_else(|| {
            coded_error_with(
                state.copy(),
                "EMBED_PROFILE_MISSING",
                "embed-profile-mismatch",
            )
        })?;
    let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
    let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
    vault.embed_scan(space, policy).map_err(vault_err)
}

/// 这一套还差哪些篇，以及已经有了几篇。正在单独算的不重复算；`skip_waiting` = 还在改的也不管，它们
/// 安静下来自己会算。此刻没有谁写得了这一套（模型删了、换过权重、落点不在它那边）就报错，不起一次
/// 注定停下的补建。
fn missing_notes(
    state: &AppState,
    space: &EmbeddingIndexIdentity,
    skip_waiting: bool,
) -> Result<(Vec<String>, u32), String> {
    if !can_fill(state, space) {
        return Err(assignment_changed(state));
    }
    let mut scan = scan_set(state, space)?;
    if let Ok(inflight) = state.embed_inflight.lock() {
        scan.pending
            .retain(|rel| !(inflight.contains(rel) || skip_waiting && quiet::is_waiting(rel)));
    }
    Ok((scan.pending, scan.fresh))
}

/// 在服务端建完这个库还缺的索引，约要多少输入 token（任务前预估，PRD-13-040 ②）。算过的段落
/// 沿用旧向量、不再发，不计在内。不由服务端建、或此刻建不了 = `None`。
pub(super) fn rebuild_tokens(state: &AppState) -> Option<u64> {
    let space = writing_space(state).ok()?;
    if !space.off_device() || server_blocked(state) {
        return None;
    }
    let policy = embed_model(state)
        .as_deref()
        .and_then(embedding_profile)?
        .chunk_policy?;
    let (pending, _) = missing_notes(state, &space, false).ok()?;
    let mut tokens = 0;
    for rel in &pending {
        // 一篇一锁：大库读完要好几秒，不能让保存与打开笔记跟着等。
        let guard = state.vault.lock().ok()?;
        let vault = guard.as_ref()?;
        let known = vault.reusable_vectors(rel, &space).unwrap_or_default();
        tokens += vault
            .chunks_of(rel, policy)
            .unwrap_or_default()
            .iter()
            .filter(|chunk| !known.contains_key(&luna_vault::chunk_fingerprint(&chunk.text)))
            .map(|chunk| super::distill::rough_tokens(&chunk.text))
            .sum::<u64>();
    }
    Some(tokens)
}

/// 建库预检（确认卡 + 设置页状态行共用的唯一取数口）。只读、不跑模型。
#[tauri::command]
#[specta::specta]
pub(crate) async fn embed_preflight(
    state: tauri::State<'_, AppState>,
) -> Result<EmbedPreflightDto, String> {
    preflight(&state)
}

fn preflight(state: &AppState) -> Result<EmbedPreflightDto, String> {
    let model = embed_model(state);
    // 可用 = 已安装且拿到真实 digest，并且该 profile 已有验收过的分块策略。探测失败不能
    // 冒充可用；否则会让用户先付一次全库扫描，再在执行阶段连败。
    let server_blocked = server_blocked(state);
    let readiness = match identity_on(state, false) {
        // 服务端那一套用不上，本机又没装好：如实报本机缺什么，才有「去下载」这条路。
        missing if server_blocked && !matches!(missing, EmbeddingReadiness::Ready(_)) => missing,
        _ => resolve_embedding_identity(state),
    };
    let readiness_code = readiness.as_str().to_owned();
    let identity = match readiness {
        EmbeddingReadiness::Ready(identity) => Some(*identity),
        _ => None,
    };
    let available = identity.is_some();
    let running = state
        .embed_rebuild
        .lock()
        .map_err(|_| "建库状态锁中毒".to_string())?
        .cancel
        .is_some();
    let matrix_bytes = state
        .embed_matrix
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|(_, matrix)| clamp_u32(matrix.bytes())))
        .unwrap_or(0);
    // 能力不可用就不去扫库：扫描本身是全库读盘，为一个用不了的能力付这个代价没道理。
    let scan = match &identity {
        Some(identity) => scan_set(state, identity)?,
        None => luna_vault::EmbedScan::default(),
    };
    let eta = |chunks: u32| ((f64::from(chunks) * SECONDS_PER_CHUNK).ceil()) as u32;
    let switch_to_local = match identity_on(state, false) {
        EmbeddingReadiness::Ready(local)
            if embeds_on_server(state)
                && prefers_local_embedding(state, &state.settings_snapshot()) =>
        {
            let scan = scan_set(state, &local)?;
            Some(EmbedLocalSwitchDto {
                notes: clamp_u32(scan.pending.len()),
                eta_seconds: eta(scan.pending_chunks),
            })
        }
        _ => None,
    };
    Ok(EmbedPreflightDto {
        model: model.unwrap_or_default(),
        available,
        readiness: readiness_code,
        pending: clamp_u32(scan.pending.len()),
        pending_chunks: scan.pending_chunks,
        fresh: scan.fresh,
        fresh_chunks: scan.fresh_chunks,
        empty: scan.empty,
        eta_seconds: eta(scan.pending_chunks),
        matrix_bytes,
        running,
        server_hosted: embeds_on_server(state),
        server_blocked,
        switch_to_local,
    })
}

/// 启动全量建库。返回本次总篇数；单例——已有一次在跑即拒绝第二次。
#[tauri::command]
#[specta::specta]
pub(crate) async fn embed_rebuild_start(app: tauri::AppHandle) -> Result<u32, String> {
    start_rebuild(&app, false).await
}

/// 本机引擎此刻肯不肯加载嵌入模型：按当前内存重新编排一次，再看它在不在编排结论里
/// （内存放不下的在 `refused`，装了也跑不起来）。
async fn local_embed_loadable(app: &tauri::AppHandle) -> bool {
    crate::local_engine::reconcile(app, false).await;
    let state = app.state::<AppState>();
    let Some(entry) = embed_engine_entry(&state) else {
        return false;
    };
    let plan = state.local_engine_plan().lock().await;
    plan.models.iter().any(|model| model.id == entry.id)
}

/// 「改用本机并重建」（ADR-187 ⑦）：记下用户选了本机那一套，落点随之回到本机，再走同一条全量建库。
/// 服务端那一套不删，建完整之前照旧用它检索（查得了的话），之后留作上一套。条件不成立（不在
/// 服务端 / 本机没装模型 / 有一次建库在跑）时什么都不改，由 [`start_rebuild`] 如实报原因。
///
/// **先确认本机加载得了**：内存放不下嵌入模型时建不出来，不把落点改过去。
#[tauri::command]
#[specta::specta]
pub(crate) async fn embed_switch_to_local(app: tauri::AppHandle) -> Result<u32, String> {
    {
        let state = app.state::<AppState>();
        if !rebuild_running(&state)
            && embeds_on_server(&state)
            && prefers_local_embedding(&state, &state.settings_snapshot())
        {
            if !local_embed_loadable(&app).await {
                return Err(coded_error(
                    &app,
                    "EMBED_LOCAL_NO_MEMORY",
                    "embed-local-no-memory",
                ));
            }
            let EmbeddingReadiness::Ready(local) = identity_on(&state, false) else {
                return Err(coded_error(&app, "EMBED_NO_MODEL", "embed-no-model"));
            };
            {
                let guard = state.vault.lock().map_err(|_| "Vault 锁中毒".to_string())?;
                let vault = guard.as_ref().ok_or_else(|| state.vault_not_open())?;
                vault.choose_embeddings(&local).map_err(vault_err)?;
            }
            refresh_embed_provider_for_vault(&app);
        }
    }
    start_rebuild(&app, false).await
}

/// 全量建库的唯一入口：设置页按钮（`auto = false`）与自动补建（`auto = true`）共用。
async fn start_rebuild(app: &tauri::AppHandle, auto: bool) -> Result<u32, String> {
    let state = app.state::<AppState>();
    if embed_model(&state).is_none() {
        return Err(coded_error(app, "EMBED_NO_MODEL", "embed-no-model"));
    }
    start_fill(app, writing_space(&state)?, auto).await
}

/// 把这一套补齐：还差的在后台逐篇算，齐了就切过去。返回这次要算几篇；`0` = 早就齐了、只差切过去
/// （切回上一套而一篇都没改过、空库）。
async fn start_fill(
    app: &tauri::AppHandle,
    space: EmbeddingIndexIdentity,
    auto: bool,
) -> Result<u32, String> {
    let state = app.state::<AppState>();
    let generation = state.vault_generation();
    let (targets, _) = missing_notes(&state, &space, auto)?;
    if targets.is_empty() {
        let in_use = || current_set(&state).as_ref() == Some(&space);
        if !in_use() {
            switch_when_complete(&state, &space, generation, &HashSet::new()).await;
            if in_use() {
                refresh_embed_provider_for_vault(app);
                return Ok(0);
            }
        }
        return Err(coded_error(
            app,
            "EMBED_NOTHING_TO_DO",
            "embed-nothing-to-do",
        ));
    }
    if auto && upkeep::waits_for_power(targets.len()) {
        return Err("EMBED_WAITS_FOR_POWER".to_owned());
    }
    let total = clamp_u32(targets.len());
    let cancel = Arc::new(AtomicBool::new(false));
    let initial = EmbedProgress {
        done: 0,
        total,
        chunks: 0,
        failed: 0,
        finished: false,
        cancelled: false,
        halted: false,
    };
    {
        let mut guard = state
            .embed_rebuild
            .lock()
            .map_err(|_| "建库状态锁中毒".to_string())?;
        if guard.cancel.is_some() {
            return Err(coded_error(app, "EMBED_BUSY", "embed-busy"));
        }
        guard.cancel = Some(Arc::clone(&cancel));
        guard.progress = Some(initial.clone());
    }
    let _ = initial.emit(app);
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        run_rebuild(app, space, targets, generation, cancel, auto).await;
    });
    Ok(total)
}

/// 服务端补建问过的是哪一个向量空间（设备级；记 `runtime_digest`）。换了服务端或模型 = 新的
/// 向量空间 = 笔记要重新上传一遍，必须再问；同一个空间只问一次。
const SERVER_BACKFILL_ASKED_FOR: &str = "knowledge.semantic_server_asked_for";

/// 这个向量空间问过没有。
fn server_backfill_asked(
    settings: &luna_config::Settings,
    identity: &luna_vault::EmbeddingIndexIdentity,
) -> bool {
    settings.get_str(SERVER_BACKFILL_ASKED_FOR).as_deref() == Some(identity.runtime_digest.as_str())
}

/// 自动补建这一刻该做什么（判定唯一处，纯函数）。
#[derive(Debug, PartialEq, Eq)]
enum AutoBackfill {
    /// 本机算力：直接在后台补建（所有者裁决：本机默认开）。
    Start,
    /// 服务端算力且这个向量空间没问过：问一次，不默认上传。
    AskOnce,
    /// 服务端算力且这个向量空间问过了：等用户在「语义索引」弹窗里自己点。
    Leave,
}

fn auto_backfill_action(server_hosted: bool, asked: bool) -> AutoBackfill {
    match (server_hosted, asked) {
        (false, _) => AutoBackfill::Start,
        (true, false) => AutoBackfill::AskOnce,
        (true, true) => AutoBackfill::Leave,
    }
}

/// 自动补建这一刻对这个向量空间该做什么。
fn backfill_now(state: &AppState, identity: &EmbeddingIndexIdentity) -> AutoBackfill {
    // 「本机」下点了也传不上去：不问，也不用掉「只问一次」的那一次。
    let settled =
        server_blocked(state) || server_backfill_asked(&state.settings_snapshot(), identity);
    auto_backfill_action(embeds_on_server(state), settled)
}

/// 向量自动补建（B1）。只靠手动建库时，装好模型之前就有的笔记永远没有向量、语义检索永远不生效（评审 2026-12-08：真机 40 篇、0 条向量）。
///
/// 挂在两个时机：扫描做完（启动装载、切库与日常核对都经过那里）与算力栈重配（模型装好 /
/// 落点变化之后身份才就绪）。重复触发无害：没有待嵌即 `EMBED_NOTHING_TO_DO`，在跑即
/// `EMBED_BUSY`，都静默。
pub(crate) fn spawn_auto_backfill(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        auto_backfill(&app).await;
    });
}

async fn auto_backfill(app: &tauri::AppHandle) {
    let state = app.state::<AppState>();
    if rebuild_running(&state) {
        return;
    }
    let EmbeddingReadiness::Ready(identity) = resolve_embedding_identity(&state) else {
        return;
    };
    let current = current_set(&state);
    if embeds_on_server(&state) && current.as_ref() != Some(&*identity) {
        // 服务端那一套不自动上传正文，但早就齐了的（空库、逐篇存进来的）照样切过去。
        let generation = state.vault_generation();
        switch_when_complete(&state, &identity, generation, &HashSet::new()).await;
        if current_set(&state).as_ref() == Some(&*identity) {
            refresh_embed_provider_for_vault(app);
            return;
        }
        // 检索还在用本机那一套：在应用外面改过的照旧补进去，不必等服务端那一套。
        if let Some(local) = current.filter(|space| !space.off_device()) {
            let _ = start_fill(app, local, true).await;
        }
    }
    match backfill_now(&state, &identity) {
        AutoBackfill::Leave => {}
        AutoBackfill::Start => {
            // 失败只记码：没有待嵌 / 已在跑是常态，不是故障。
            if let Err(code) = start_rebuild(app, true).await {
                if !code.contains("EMBED_NOTHING_TO_DO") && !code.contains("EMBED_BUSY") {
                    eprintln!("[embed-auto] 未启动：{code}");
                }
            }
        }
        AutoBackfill::AskOnce => ask_server_backfill_once(app, &state, &identity),
    }
}

/// 服务端落点：有待嵌的笔记时发一条带落点的提示，点开即「语义索引」弹窗。先记下再发
/// （同体检提醒）：发了没记上会每次启动都问，记了没发只是这一次安静。
fn ask_server_backfill_once(
    app: &tauri::AppHandle,
    state: &AppState,
    identity: &luna_vault::EmbeddingIndexIdentity,
) {
    // 启动时扫描收尾与算力重配可能同时走到这里：串行化后重读回执，才是真的只问一次。
    static ASKING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let Ok(_asking) = ASKING.lock() else {
        return;
    };
    if server_backfill_asked(&state.settings_snapshot(), identity) {
        return;
    }
    let Some(policy) = embed_model(state)
        .as_deref()
        .and_then(embedding_profile)
        .and_then(|profile| profile.chunk_policy)
    else {
        return;
    };
    let pending = {
        let Ok(guard) = state.vault.lock() else {
            return;
        };
        let Some(vault) = guard.as_ref() else {
            return;
        };
        match vault.embed_scan(identity, policy) {
            Ok(scan) => scan.pending.len(),
            Err(_) => return,
        }
    };
    if pending == 0 {
        return;
    }
    if set_setting_value(
        state.copy(),
        &state.settings,
        &state.settings_persistence,
        SERVER_BACKFILL_ASKED_FOR,
        SettingValueDto::Str(identity.runtime_digest.clone()),
    )
    .is_err()
    {
        return;
    }
    let Some(nc) = app.try_state::<crate::notifications::NotificationCenter>() else {
        return;
    };
    nc.publish(
        crate::notifications::NotificationEvent::info_at(
            crate::notifications::NotificationKind::SemanticServerBackfill,
            crate::notifications::NotificationTarget::Route("tools://semantic".to_owned()),
        )
        .with_param("count", pending.to_string()),
        app,
    );
}

/// 请求取消进行中的建库（当前那一篇收尾后停下；幂等）。
#[tauri::command]
#[specta::specta]
pub(crate) async fn embed_rebuild_cancel(state: tauri::State<'_, AppState>) -> Result<(), String> {
    let guard = state
        .embed_rebuild
        .lock()
        .map_err(|_| "建库状态锁中毒".to_string())?;
    if let Some(cancel) = guard.cancel.as_ref() {
        cancel.store(true, Ordering::Relaxed);
    }
    Ok(())
}

/// 建库进度快照（设置页重挂载时恢复进行中的进度条）；`None` = 无建库在跑。
#[tauri::command]
#[specta::specta]
pub(crate) async fn embed_rebuild_status(
    state: tauri::State<'_, AppState>,
) -> Result<Option<EmbedProgress>, String> {
    Ok(state
        .embed_rebuild
        .lock()
        .map_err(|_| "建库状态锁中毒".to_string())?
        .progress
        .clone())
}

/// 一次全量建库：逐篇算、逐篇报进度 → 终态收尾。
async fn run_rebuild(
    app: tauri::AppHandle,
    space: EmbeddingIndexIdentity,
    targets: Vec<String>,
    generation: u64,
    cancel: Arc<AtomicBool>,
    auto: bool,
) {
    let state = app.state::<AppState>();
    let progress = fill_set(&state, &space, targets, generation, &cancel, |progress| {
        publish_progress(&app, progress.clone());
    })
    .await;
    // 先清运行态再发终态帧（订阅方收到 finished 后再查 status 必然是"无建库在跑"）。
    if let Ok(mut guard) = state.embed_rebuild.lock() {
        guard.cancel = None;
        guard.progress = None;
    }
    // 正在用的可能刚换过一套：只替旧的那一套留着的那一方可以撤了。
    refresh_embed_provider_for_vault(&app);
    let _ = progress.clone().emit(&app);
    if worth_telling(auto, progress.halted, progress.total) {
        notify_outcome(&app, &progress);
    }
    // 不是用户叫停、而是落点中途换了：换到的那一边接着查一次要不要补。
    if progress.cancelled && !cancel.load(Ordering::Relaxed) {
        spawn_auto_backfill(&app);
    }
}

/// 逐篇算进这一套，齐了就切过去；没齐（被取消、中止、落点变了、算的那一方不行了）一律留在旧的那一套，
/// 算好的留着下次接着补。`report` 在每篇之后调一次，终态不调。
async fn fill_set(
    state: &AppState,
    space: &EmbeddingIndexIdentity,
    mut targets: Vec<String>,
    generation: u64,
    cancel: &AtomicBool,
    report: impl Fn(&EmbedProgress),
) -> EmbedProgress {
    let mut progress = EmbedProgress {
        done: 0,
        total: clamp_u32(targets.len()),
        chunks: 0,
        failed: 0,
        finished: false,
        cancelled: false,
        halted: false,
    };
    let mut failed = HashSet::new();
    let mut consecutive_failures: u32 = 0;
    // 取消、切库或落点变了即停：产物没人要，继续跑只是白烧算力（`embed_note` 内的提交点也会拒）。
    let stopped = || {
        cancel.load(Ordering::Relaxed)
            || !state.still_current_vault(generation)
            || !can_fill(state, space)
    };
    loop {
        for rel in &targets {
            if stopped() {
                progress.cancelled = true;
                break;
            }
            match embed_with_backoff(|| embed_note(state, rel, space, generation), &stopped).await {
                NoteOutcome::Written(written) => {
                    progress.chunks += written;
                    consecutive_failures = 0;
                }
                NoteOutcome::Skipped => {}
                NoteOutcome::Unreachable => {
                    eprintln!("[embed-rebuild] 嵌入服务不可用，退避后仍未恢复，等下次触发");
                    progress.halted = true;
                    break;
                }
                NoteOutcome::Failed(code) => {
                    progress.failed += 1;
                    if fails_whole_batch(state, &code) {
                        consecutive_failures += 1;
                    }
                    eprintln!(
                        "[embed-rebuild] {} 失败：{code}",
                        crate::log_redact::path_tag(rel)
                    );
                    failed.insert(rel.clone());
                }
            }
            progress.done += 1;
            if consecutive_failures >= HALT_AFTER_CONSECUTIVE_FAILURES {
                progress.halted = true;
                break;
            }
            if progress.done < progress.total {
                report(&progress);
            }
        }
        // 最后一篇算完时被叫停的也算：切不切是用户的事，算好的不丢。
        progress.cancelled = progress.cancelled || (!progress.halted && stopped());
        if progress.cancelled || progress.halted {
            break;
        }
        // 被抢占掉的、建的时候又改过的，接着补；一趟下来没有变少就等下次。
        let left = switch_when_complete(state, space, generation, &failed).await;
        if left.is_empty() || left.len() >= targets.len() {
            break;
        }
        progress.total += clamp_u32(left.len());
        targets = left;
    }
    progress.finished = true;
    progress
}

/// 这一套齐了就让检索从此用它；没齐就什么都不动，交回还能接着补的那些。已经在用的不必再盘点整库。
///
/// 自己就是算不出来的几篇（`failed`）不该让整库一直用不上新的：同一方还算得了一句普通的话，就说明
/// 问题在那几篇，照样切过去，它们留着待补。
async fn switch_when_complete(
    state: &AppState,
    space: &EmbeddingIndexIdentity,
    generation: u64,
    failed: &HashSet<String>,
) -> Vec<String> {
    if current_set(state).as_ref() == Some(space) {
        return Vec::new();
    }
    let Ok((missing, fresh)) = missing_notes(state, space, true) else {
        return Vec::new();
    };
    let (stuck, left): (Vec<_>, Vec<_>) = missing.into_iter().partition(|rel| failed.contains(rel));
    if !left.is_empty() {
        return left;
    }
    if !stuck.is_empty() && (fresh == 0 || !still_computing(state, space).await) {
        return Vec::new();
    }
    if let Ok(guard) = state.vault.lock() {
        // 盘点整库要几秒：期间换了库或落点就不切。
        if let Some(vault) = guard
            .as_ref()
            .filter(|_| state.still_current_vault(generation) && can_fill(state, space))
        {
            if vault.promote_embeddings(space).is_err() {
                eprintln!("[embed-rebuild] 新的一套没切过去，等下次触发");
            }
        }
    }
    Vec::new()
}

/// 算这一套的那一方此刻还算得了一句普通的话吗。
async fn still_computing(state: &AppState, space: &EmbeddingIndexIdentity) -> bool {
    let Some(profile) = embed_model(state).as_deref().and_then(embedding_profile) else {
        return false;
    };
    can_fill(state, space)
        && embed_texts(
            state,
            space.off_device(),
            vec!["ok".to_owned()],
            Priority::Background,
            luna_core::EmbeddingPurpose::Document,
            profile,
            false,
        )
        .await
        .is_ok()
}

/// 一篇笔记在建库里的结果。
#[derive(Debug, PartialEq, Eq)]
enum NoteOutcome {
    Written(u32),
    /// 被抢占或建库已停：不算失败，那篇仍留在待办里（指纹未写）。
    Skipped,
    /// 嵌入服务退避后仍不可用：整轮停下，不计入连败。
    Unreachable,
    Failed(String),
}

/// 服务不可用时按 [`UNAVAILABLE_BACKOFF`] 重试同一件事，退完仍不可用就交回最后那次错误。
/// `None` = 等的时候已被叫停。嵌入与打标签共用。
pub(crate) async fn retry_unavailable<T, F, Fut>(
    mut attempt: F,
    stopped: &impl Fn() -> bool,
) -> Option<Result<T, String>>
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<T, String>>,
{
    let mut delays = UNAVAILABLE_BACKOFF.iter();
    loop {
        let result = attempt().await;
        // 打标签的错误码带前缀：`GRAPH_TAGS_JOB: PROVIDER_UNAVAILABLE`。
        if !matches!(&result, Err(code) if code.ends_with("PROVIDER_UNAVAILABLE")) {
            return Some(result);
        }
        let Some(delay) = delays.next() else {
            return Some(result);
        };
        tokio::time::sleep(*delay).await;
        if stopped() {
            return None;
        }
    }
}

/// 嵌一篇；只有真正的嵌入错误才是 `Failed`。
async fn embed_with_backoff<F, Fut>(attempt: F, stopped: &impl Fn() -> bool) -> NoteOutcome
where
    F: FnMut() -> Fut,
    Fut: std::future::Future<Output = Result<u32, String>>,
{
    match retry_unavailable(attempt, stopped).await {
        None => NoteOutcome::Skipped,
        Some(Ok(written)) => NoteOutcome::Written(written),
        // **取消不算失败**：查询侧的 Interactive 嵌入会抢占在途的建库批次，于是
        // 「被抢占」是正常运行中的高频事件。把它计入连败，用户在建库期间问三个问题
        // 就会让建库"连续失败中止"——而那不是故障。
        // 与 graph.rs 重扫把 `GRAPH_TAGS_BUSY` 排除在连败之外同一裁决。
        Some(Err(code)) if code.starts_with("EMBED_CANCELLED") => NoteOutcome::Skipped,
        Some(Err(code)) if code == "PROVIDER_UNAVAILABLE" => NoteOutcome::Unreachable,
        Some(Err(code)) => NoteOutcome::Failed(code),
    }
}

fn publish_progress(app: &tauri::AppHandle, progress: EmbedProgress) {
    let state = app.state::<AppState>();
    if let Ok(mut guard) = state.embed_rebuild.lock() {
        guard.progress = Some(progress.clone());
    }
    let _ = progress.emit(app);
}

/// 这次建库做完要不要告诉用户：自己点的总要说；自动的只在整库建完时说，日常补几篇、中途停下都不说。
fn worth_telling(auto: bool, halted: bool, total: u32) -> bool {
    !auto || (!halted && total as usize > upkeep::LARGE)
}

/// 终局通知：建库是典型的「点了开始就切去做别的」长任务（S16：万片约 40 分钟）。
/// 用户主动取消不发（他知道自己做了什么），与全库重扫同一裁决。
fn notify_outcome(app: &tauri::AppHandle, progress: &EmbedProgress) {
    if progress.cancelled {
        return;
    }
    let Some(nc) = app.try_state::<crate::notifications::NotificationCenter>() else {
        return;
    };
    let target = crate::notifications::NotificationTarget::Route("tools://semantic".to_owned());
    let event = if progress.halted {
        // 嵌入的落点**自己判**，不借用对话那条：两者可以分处两地（对话在服务端、
        // 嵌入在本机是常态），借用会让文案把用户支到一台与失败无关的机器上。
        let location = if embeds_on_server(&app.state::<AppState>()) {
            super::current_chat_compute_location(app, &app.state::<AppState>())
        } else if app.state::<AppState>().strict_local() {
            crate::cloud::ComputeLocation::StrictLocal
        } else {
            crate::cloud::ComputeLocation::OnDevice
        };
        crate::notifications::NotificationEvent::failure(
            crate::notifications::NotificationKind::BackgroundHalted,
            target,
        )
        .executed_at(location)
    } else {
        crate::notifications::NotificationEvent::completion(
            crate::notifications::NotificationKind::BackgroundDone,
            target,
            crate::notifications::PrivatePayload::new(String::new()),
        )
        .in_context("semantic")
    };
    nc.publish(event, app);
}

#[cfg(test)]
mod tests {
    /// 依次回放给定的结果，记下每次尝试发生在（暂停时钟下的）第几秒。
    async fn replay(
        results: Vec<Result<u32, String>>,
        stop_after: Option<usize>,
    ) -> (NoteOutcome, Vec<u64>) {
        let start = tokio::time::Instant::now();
        let results = std::cell::RefCell::new(results.into_iter());
        let calls = std::cell::RefCell::new(Vec::new());
        let outcome = embed_with_backoff(
            || {
                calls.borrow_mut().push(start.elapsed().as_secs());
                let next = results.borrow_mut().next().expect("尝试次数超出预期");
                async move { next }
            },
            &|| stop_after.is_some_and(|n| calls.borrow().len() >= n),
        )
        .await;
        (outcome, calls.into_inner())
    }

    /// 打标签的错误码带前缀，也要认得出「引擎还没起来」（2026-12-22 真机：启动补打全部失败、不再重试）。
    #[tokio::test(start_paused = true)]
    async fn tagging_waits_for_the_engine_too() {
        let start = tokio::time::Instant::now();
        let mut left = 2;
        let result = super::retry_unavailable(
            || {
                left -= 1;
                let up = left < 0;
                async move {
                    if up {
                        Ok(())
                    } else {
                        Err("GRAPH_TAGS_JOB: PROVIDER_UNAVAILABLE".to_string())
                    }
                }
            },
            &|| false,
        )
        .await;
        assert_eq!(result, Some(Ok(())));
        assert_eq!(start.elapsed().as_secs(), 20);
    }

    #[tokio::test(start_paused = true)]
    async fn unavailable_service_backs_off_then_gives_up_without_counting_as_failure() {
        let down = || Err("PROVIDER_UNAVAILABLE".to_string());
        // 启动早期引擎没起来：退避两次后起来了，照常写入。
        let (outcome, at) = replay(vec![down(), down(), Ok(2)], None).await;
        assert_eq!(outcome, NoteOutcome::Written(2));
        assert_eq!(at, vec![0, 5, 20]);
        // 退完 5 / 15 / 45 秒仍不可用：整轮停下等下次触发，不是这篇的失败。
        let (outcome, at) = replay(vec![down(), down(), down(), down()], None).await;
        assert_eq!(outcome, NoteOutcome::Unreachable);
        assert_eq!(at, vec![0, 5, 20, 65]);
        // 退避期间建库被取消：不再重试。
        let (outcome, at) = replay(vec![down()], Some(1)).await;
        assert_eq!(outcome, NoteOutcome::Skipped);
        assert_eq!(at, vec![0]);
        // 真正的嵌入错误照常计失败，不退避。
        let (outcome, at) = replay(vec![Err("EMBED_VECTOR_CONTRACT: x".into())], None).await;
        assert_eq!(
            outcome,
            NoteOutcome::Failed("EMBED_VECTOR_CONTRACT: x".into())
        );
        assert_eq!(at, vec![0]);
        let (outcome, _) = replay(vec![Err("EMBED_CANCELLED: 被抢占".into())], None).await;
        assert_eq!(outcome, NoteOutcome::Skipped);
    }

    /// 自动补几篇是日常维护，不打扰；整库建完、或用户自己点的才说一声。
    #[test]
    fn routine_backfills_finish_without_a_notification() {
        use super::worth_telling;
        assert!(!worth_telling(true, false, 1));
        assert!(!worth_telling(true, false, 20));
        assert!(worth_telling(true, false, 21));
        assert!(
            !worth_telling(true, true, 500),
            "自动的中途停下：等下一次核对"
        );
        assert!(worth_telling(false, false, 1));
        assert!(worth_telling(false, true, 1));
    }

    #[test]
    fn auto_backfill_starts_locally_and_asks_the_server_only_once() {
        use super::{auto_backfill_action, AutoBackfill};
        assert_eq!(auto_backfill_action(false, false), AutoBackfill::Start);
        assert_eq!(auto_backfill_action(false, true), AutoBackfill::Start);
        assert_eq!(auto_backfill_action(true, false), AutoBackfill::AskOnce);
        assert_eq!(auto_backfill_action(true, true), AutoBackfill::Leave);
    }

    #[test]
    fn the_server_backfill_question_is_asked_once_per_vector_space() {
        use super::{server_backfill_asked, SERVER_BACKFILL_ASKED_FOR};
        let space = |digest: &str| luna_vault::EmbeddingIndexIdentity {
            target_id: "bge-m3".to_owned(),
            runtime_digest: digest.to_owned(),
            dimension: 1024,
            profile_version: 1,
            normalization: "l2".to_owned(),
            chunk_policy_id: "p".to_owned(),
        };
        let mut settings = Settings::with_defaults();
        assert!(!server_backfill_asked(&settings, &space("server:a:bge-m3")));
        settings.set(SERVER_BACKFILL_ASKED_FOR, "server:a:bge-m3");
        assert!(server_backfill_asked(&settings, &space("server:a:bge-m3")));
        // 换了服务端（或模型）= 新的向量空间，笔记要重新上传一遍：必须再问。
        assert!(!server_backfill_asked(&settings, &space("server:b:bge-m3")));
    }

    use super::*;
    use std::collections::HashSet;

    /// 只在第 `axis` 维为 1 的向量：查询与笔记同一维才找得到，用来认出「是谁算的」。
    fn unit(axis: usize) -> Vec<f32> {
        let mut vector = vec![0.0; 1024];
        vector[axis] = 1.0;
        vector
    }

    const LOCAL: &str = luna_provider::LOCAL_EMBED_PROVIDER_ID;
    const CLOUD: &str = luna_provider::CLOUD_EMBED_PROVIDER_ID;
    const QUESTION: &str = "发布会在哪天";
    const LOCAL_ONLY_BODY: &str =
        "---\nluna: { compute: local }\n---\n# 丙\n\n丙：预算还没有定。\n";

    /// 看过收到的全部文本、再看这一批，决定这次要不要失败。
    type Fails = fn(&[String], &[String]) -> bool;

    /// 装好本机嵌入模型、连着服务端、开着一个小库的应用状态。两方都是假的：本机恒答第 0 维，
    /// 服务端恒答第 1 维，各自记下收到过什么。
    struct Rig {
        state: AppState,
        on_device: Arc<std::sync::Mutex<Vec<String>>>,
        on_server: Arc<std::sync::Mutex<Vec<String>>>,
        fails: Arc<std::sync::Mutex<Fails>>,
        _dir: tempfile::TempDir,
    }

    struct NoSession;
    #[async_trait::async_trait]
    impl luna_provider::asr_remote::BearerSource for NoSession {
        async fn bearer(&self) -> Option<String> {
            None
        }
        async fn refresh(&self, _rejected: &str) -> Option<String> {
            None
        }
    }

    impl Rig {
        fn new(notes: &[&str]) -> Self {
            let dir = tempfile::tempdir().unwrap();
            let state = build_state_with_settings_persistence(
                Settings::with_defaults(),
                SettingsPersistence::Writable(dir.path().join("config.toml")),
                luna_vault::UsageStore::open(dir.path().join("usage-device.sqlite")).unwrap(),
                None,
            );
            state.set_cloud_server(crate::cloud::ServerRef::of("http://10.0.0.62:8090"));
            state.record_engine_models(vec![crate::local_engine::EngineModelRef {
                id: "bge-m3-q8_0-gguf".into(),
                kind: crate::local_engine::EngineModelKind::Embed,
                digest: Some("ab".repeat(32)),
                translation_only: false,
                size_bytes: 0,
            }]);
            let root = dir.path().join("vault");
            std::fs::create_dir_all(&root).unwrap();
            let vault = luna_vault::Vault::open(&root).unwrap();
            for stem in notes {
                vault
                    .write(
                        &format!("Notes/{stem}.md"),
                        &format!("# {stem}\n\n{stem}：发布会定在五月十日，地点是老厂房。\n"),
                    )
                    .unwrap();
            }
            *state.vault.lock().unwrap() = Some(vault);
            let rig = Self {
                state,
                on_device: Arc::default(),
                on_server: Arc::default(),
                fails: Arc::new(std::sync::Mutex::new(|_, _| false)),
                _dir: dir,
            };
            rig.assemble(crate::cloud::CloudAvailability::Allowed);
            rig
        }

        /// 按此刻的设置与库装配，再把装上的换成假的。
        fn assemble(&self, availability: crate::cloud::CloudAvailability) {
            refresh_embed_provider(&self.state, availability, Arc::new(NoSession));
            for (id, axis, seen) in [(LOCAL, 0, &self.on_device), (CLOUD, 1, &self.on_server)] {
                if self.registered(id) {
                    self.state
                        .provider_registry
                        .register_or_replace(Arc::new(FakeEmbed {
                            id,
                            axis,
                            seen: Arc::clone(seen),
                            fails: Arc::clone(&self.fails),
                        }));
                }
            }
        }

        fn registered(&self, id: &str) -> bool {
            self.state.provider_registry.get(&id.into()).is_some()
        }

        fn mode(&self, mode: &str) {
            let mut settings = self.state.settings.lock().unwrap();
            settings.set("ai.compute_mode", mode);
            drop(settings);
            super::super::settings::apply_compute_mode(&self.state);
            self.assemble(crate::cloud::CloudAvailability::Allowed);
        }

        fn seen(&self, id: &str) -> Vec<String> {
            let seen = if id == LOCAL {
                &self.on_device
            } else {
                &self.on_server
            };
            seen.lock().unwrap().clone()
        }

        /// 整库的向量都在这一套里，检索用的也是它。
        fn build(&self, space: &luna_vault::EmbeddingIndexIdentity, notes: &[&str]) {
            for stem in notes {
                self.embed(stem, space);
            }
            self.vault(|vault| vault.promote_embeddings(space).unwrap());
            self.assemble(crate::cloud::CloudAvailability::Allowed);
        }

        fn choose_local(&self) {
            self.vault(|vault| vault.choose_embeddings(&self.local()).unwrap());
            self.assemble(crate::cloud::CloudAvailability::Allowed);
        }

        fn current(&self) -> Option<luna_vault::EmbeddingIndexIdentity> {
            current_set(&self.state)
        }

        fn fresh(&self, stem: &str, space: &luna_vault::EmbeddingIndexIdentity) -> bool {
            self.vault(|vault| {
                vault
                    .embeddings_fresh(&format!("Notes/{stem}.md"), space)
                    .unwrap()
            })
        }

        fn edit(&self, stem: &str, body: &str) {
            self.vault(|vault| vault.write(&format!("Notes/{stem}.md"), body).unwrap());
        }

        async fn save(&self, stem: &str) -> Result<(), String> {
            let generation = self.state.vault_generation();
            embed_saved(&self.state, &format!("Notes/{stem}.md"), generation).await
        }

        async fn fill(
            &self,
            space: &luna_vault::EmbeddingIndexIdentity,
            cancel: &AtomicBool,
            report: impl Fn(&EmbedProgress),
        ) -> EmbedProgress {
            let (targets, _) = missing_notes(&self.state, space, false).unwrap();
            let generation = self.state.vault_generation();
            fill_set(&self.state, space, targets, generation, cancel, report).await
        }

        async fn ask(&self) -> (usize, SemanticState) {
            let (hits, state) = semantic_hits(&self.state, QUESTION, |_| true).await;
            (hits.iter().filter(|hit| hit.score > 0.5).count(), state)
        }

        fn vault<T>(&self, read: impl FnOnce(&luna_vault::Vault) -> T) -> T {
            read(self.state.vault.lock().unwrap().as_ref().unwrap())
        }

        fn space(&self, target_id: &str, digest: String) -> luna_vault::EmbeddingIndexIdentity {
            luna_vault::EmbeddingIndexIdentity {
                target_id: target_id.to_owned(),
                runtime_digest: digest,
                dimension: 1024,
                profile_version: luna_vault::BGE_M3_PROFILE.profile_version,
                normalization: "l2".to_owned(),
                chunk_policy_id: luna_vault::BGE_M3_CHUNK_POLICY.id.to_owned(),
            }
        }

        fn local(&self) -> luna_vault::EmbeddingIndexIdentity {
            self.space("bge-m3-q8_0-gguf", format!("sha256:{}", "ab".repeat(32)))
        }

        fn server(&self) -> luna_vault::EmbeddingIndexIdentity {
            let bucket = luna_cloud::config::server_bucket(&self.state.cloud_server().origin);
            self.space("bge-m3", format!("{SERVER_DIGEST_PREFIX}{bucket}:bge-m3"))
        }

        /// 直接写好一篇的向量（不经 Provider）。
        fn embed(&self, stem: &str, space: &luna_vault::EmbeddingIndexIdentity) {
            let axis = usize::from(space.off_device());
            let rel = format!("Notes/{stem}.md");
            self.vault(|vault| {
                let (src_hash, chunks) = vault
                    .chunks_with_fingerprint(&rel, luna_vault::BGE_M3_CHUNK_POLICY)
                    .unwrap();
                let vectors = vec![unit(axis); chunks.len()];
                vault
                    .put_embeddings(&rel, space, &src_hash, &chunks, &vectors)
                    .unwrap();
            });
        }

        fn uses_server(&self) -> bool {
            let endpoint = crate::ipc::compute_endpoint_source(
                crate::cloud::CloudAvailability::Allowed,
                &self.state.cloud_server(),
            );
            embedding_uses_server(&self.state, &self.state.settings_snapshot(), &endpoint)
        }
    }

    struct FakeEmbed {
        id: &'static str,
        axis: usize,
        seen: Arc<std::sync::Mutex<Vec<String>>>,
        fails: Arc<std::sync::Mutex<Fails>>,
    }

    impl FakeEmbed {
        fn location(&self) -> luna_core::ProviderLocation {
            if self.id == luna_provider::CLOUD_EMBED_PROVIDER_ID {
                luna_core::ProviderLocation::Cloud
            } else {
                luna_core::ProviderLocation::LocalService
            }
        }
    }

    #[async_trait::async_trait]
    impl luna_core::AIProvider for FakeEmbed {
        fn id(&self) -> luna_core::ProviderId {
            self.id.into()
        }
        fn descriptor(&self) -> luna_core::ProviderDescriptor {
            luna_core::ProviderDescriptor {
                id: self.id.into(),
                display_name: self.id.to_owned(),
                model: None,
                location: self.location(),
                license_summary: None,
            }
        }
        fn capabilities(&self) -> luna_core::CapabilitySet {
            luna_provider::mock::capability_set(&[luna_core::Capability::Embed], self.location())
        }
        async fn health(&self) -> luna_core::ProviderHealth {
            luna_core::ProviderHealth::ready()
        }
        fn estimate(&self, _job: &Job) -> Option<luna_core::UsageEstimate> {
            None
        }
        async fn execute(
            &self,
            job: Job,
            _cancel: luna_core::CancelToken,
        ) -> luna_core::JobEventStream {
            let luna_core::JobKind::Embed { texts, .. } = &job.kind else {
                unreachable!("只收嵌入");
            };
            let mut seen = self.seen.lock().unwrap();
            if (self.fails.lock().unwrap())(&seen, texts) {
                let failed = JobEvent::Failed(luna_core::JobError::InvalidInput("算不出来".into()));
                return Box::pin(futures::stream::iter([JobEvent::Started, failed]));
            }
            seen.extend(texts.iter().cloned());
            let done = JobEvent::Finished(luna_core::JobResult {
                job_id: job.id,
                provider_id: self.id.into(),
                model_id: None,
                payload: ResultPayload::Embeddings(vec![unit(self.axis); texts.len()]),
                usage: luna_core::Usage::default(),
                timings: luna_core::Timings::default(),
                output_truncated: None,
                finished_at: luna_core::Timestamp::ZERO,
            });
            Box::pin(futures::stream::iter([JobEvent::Started, done]))
        }
    }

    #[test]
    fn qwen_query_instruction_is_never_applied_to_document_chunks() {
        let profile = embedding_profile("qwen3-embedding:0.6b").unwrap();
        let query = profile_texts(
            profile,
            luna_core::EmbeddingPurpose::Query,
            vec!["how to retain a meeting decision".to_owned()],
        );
        let document = profile_texts(
            profile,
            luna_core::EmbeddingPurpose::Document,
            vec!["meeting decision text".to_owned()],
        );
        assert!(query[0].starts_with("Instruct:"));
        assert_eq!(document, ["meeting decision text"]);
    }

    #[test]
    fn profile_rejects_wrong_dimension_and_normalizes_valid_vector() {
        let profile = embedding_profile("bge-m3").unwrap();
        assert!(normalize_embedding_vectors(vec![vec![1.0]], profile).is_err());
        let mut vector = vec![0.0; profile.native_dimension];
        vector[0] = 3.0;
        vector[1] = 4.0;
        let normalized = normalize_embedding_vectors(vec![vector], profile).unwrap();
        assert!((normalized[0][0] - 0.6).abs() < f32::EPSILON);
        assert!((normalized[0][1] - 0.8).abs() < f32::EPSILON);
    }

    #[test]
    fn qwen_profiles_stay_benchmark_gated_for_indexing_and_near_duplicates() {
        for model in [
            "qwen3-embedding:0.6b",
            "qwen3-embedding:4b",
            "qwen3-embedding:8b",
        ] {
            let profile = embedding_profile(model).unwrap();
            assert!(profile.near_duplicate_threshold.is_none());
            assert!(profile.chunk_policy.is_none());
            assert!(!assignment_target_supported(&format!("service:{model}")));
        }
        assert!(!assignment_target_supported(
            "qwen3-embedding-0.6b-q8_0-gguf"
        ));
        assert!(assignment_target_supported("bge-m3-q8_0-gguf"));
        assert_eq!(
            embedding_profile("bge-m3")
                .unwrap()
                .near_duplicate_threshold,
            Some(0.93)
        );
    }

    /// 向量默认本机（ADR-187 ⑦）：连着服务端、没人显式选过时，本机装了嵌入模型就由本机生成向量；
    /// 但落点跟随库里正在用的那一套——它建在服务端就继续用服务端，直到用户选了改用本机。
    /// 「云端」档交给服务端；额度用完也不换落点（ADR-193 ③）。
    #[tokio::test]
    async fn vectors_stay_local_unless_the_vault_index_was_built_on_the_server() {
        let dir = tempfile::tempdir().unwrap();
        let state = build_state_with_settings_persistence(
            Settings::with_defaults(),
            SettingsPersistence::Writable(dir.path().join("config.toml")),
            luna_vault::UsageStore::open(dir.path().join("usage-device.sqlite")).unwrap(),
            None,
        );
        state.set_cloud_server(crate::cloud::ServerRef::of("http://10.0.0.62:8090"));
        let server = crate::ipc::compute_endpoint_source(
            crate::cloud::CloudAvailability::Allowed,
            &state.cloud_server(),
        );
        let on_server = || embedding_uses_server(&state, &state.settings_snapshot(), &server);
        assert!(on_server(), "本机没装嵌入模型：服务端");

        state.record_engine_models(vec![crate::local_engine::EngineModelRef {
            id: "bge-m3-q8_0-gguf".into(),
            kind: crate::local_engine::EngineModelKind::Embed,
            digest: Some("ab".repeat(32)),
            translation_only: false,
            size_bytes: 0,
        }]);
        assert!(!on_server(), "装了、没开库：本机");

        let root = dir.path().join("vault");
        std::fs::create_dir_all(&root).unwrap();
        let vault = luna_vault::Vault::open(&root).unwrap();
        vault
            .write("Notes/甲.md", "# 甲\n\n一段足够长的内容用于嵌入测试。\n")
            .unwrap();
        let (src_hash, chunks) = vault
            .chunks_with_fingerprint("Notes/甲.md", luna_vault::BGE_M3_CHUNK_POLICY)
            .unwrap();
        let identity = luna_vault::EmbeddingIndexIdentity {
            target_id: "bge-m3".to_owned(),
            runtime_digest: format!("{SERVER_DIGEST_PREFIX}bucket:bge-m3"),
            dimension: 2,
            profile_version: 1,
            normalization: "l2".to_owned(),
            chunk_policy_id: luna_vault::BGE_M3_CHUNK_POLICY.id.to_owned(),
        };
        let vectors = vec![vec![1.0_f32, 0.0]; chunks.len()];
        vault
            .put_embeddings("Notes/甲.md", &identity, &src_hash, &chunks, &vectors)
            .unwrap();
        *state.vault.lock().unwrap() = Some(vault);
        let vault = |act: &dyn Fn(&luna_vault::Vault)| {
            act(state.vault.lock().unwrap().as_ref().unwrap());
        };
        assert!(!on_server(), "服务端那一套还没建完整、没在用：本机");
        vault(&|vault| vault.promote_embeddings(&identity).unwrap());
        assert!(on_server(), "正在用的建在服务端：继续服务端");

        let device = luna_vault::EmbeddingIndexIdentity {
            runtime_digest: format!("sha256:{}", "ab".repeat(32)),
            ..identity.clone()
        };
        vault(&|vault| vault.choose_embeddings(&device).unwrap());
        assert!(!on_server(), "点了「改用本机并重建」：本机，不等建完");

        state
            .settings
            .lock()
            .unwrap()
            .set("ai.compute_mode", "cloud");
        assert!(on_server(), "「云端」档：向量也交给服务端");
        state.queue_handle().compute_policy().update(|policy| {
            policy.account.text_exhausted = Some(luna_core::ExhaustedReason::Quota);
        });
        assert!(on_server(), "额度用完不触发换落点（那等于全库重建）");
        state
            .settings
            .lock()
            .unwrap()
            .set(Settings::SEMANTIC_LOCAL_ONLY_KEY, true);
        assert!(!on_server(), "升级前关过语义检索的人：不发到服务端");
    }

    /// 重建到一半：只在已建好的那几篇里找，等于告诉用户「库里没有」。没有另一套可用时退回关键词，
    /// 并如实说在补建。
    #[tokio::test]
    async fn a_half_built_index_is_not_searched_as_if_it_were_whole() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.embed("甲", &rig.local());
        assert_eq!(rig.ask().await, (0, SemanticState::NoVectors));
        rig.state.embed_rebuild.lock().unwrap().cancel = Some(Arc::default());
        assert_eq!(rig.ask().await, (0, SemanticState::Building));
    }

    /// 试过一阵「云端」、只有一篇新笔记进了服务端那一套：切回自动后仍按本机那一套走。
    #[tokio::test]
    async fn a_stray_server_vector_does_not_pull_the_library_to_the_server() {
        let rig = Rig::new(&["甲", "乙", "丙"]);
        rig.build(&rig.local(), &["甲", "乙", "丙"]);
        rig.embed("丙", &rig.server());
        assert!(!rig.uses_server());
        assert_eq!(rig.ask().await, (3, SemanticState::Ready));
        assert!(rig.seen(CLOUD).is_empty());
    }

    /// 改用本机：建完整之前照旧用服务端那一套检索，建完整才换过去；正文一个字也不再发给服务端。
    #[tokio::test]
    async fn the_old_index_answers_until_the_new_one_is_whole() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.server(), &["甲", "乙"]);
        assert!(embeds_on_server(&rig.state) && !rig.registered(LOCAL));
        rig.choose_local();
        assert!(!embeds_on_server(&rig.state), "新向量改由本机算");
        rig.embed("甲", &rig.local());
        assert_eq!(rig.ask().await, (2, SemanticState::Ready));
        assert_eq!(rig.seen(CLOUD), [QUESTION]);
        assert!(rig.seen(LOCAL).is_empty());

        let progress = rig
            .fill(&rig.local(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!(
            (progress.done, progress.failed, progress.finished),
            (1, 0, true)
        );
        assert_eq!(rig.current(), Some(rig.local()));
        rig.assemble(crate::cloud::CloudAvailability::Allowed);
        assert!(!rig.registered(CLOUD), "换过去之后不再留着服务端那一方");
        assert_eq!(rig.ask().await, (2, SemanticState::Ready));
        assert_eq!(rig.seen(CLOUD), [QUESTION]);
    }

    /// 反过来也一样：改到服务端建的时候，本机那一套接着答，提问不必先发出去。
    #[tokio::test]
    async fn a_local_index_keeps_answering_while_the_server_one_is_built() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.local(), &["甲", "乙"]);
        rig.mode("cloud");
        assert!(embeds_on_server(&rig.state));
        assert_eq!(rig.ask().await, (2, SemanticState::Ready));
        assert!(rig.seen(CLOUD).is_empty());
    }

    /// 用户把算力收在本机的几种情形：旧的服务端索引再完整也不拿它来答，提问与正文都不发出去。
    #[tokio::test]
    async fn an_old_server_index_is_never_asked_once_computing_is_kept_on_the_device() {
        use crate::cloud::CloudAvailability::{Allowed, BlockedByStrictLocal, SignedOut};
        for chosen in [true, false] {
            for (mode, availability, fixed_local) in [
                ("local", Allowed, false),
                ("auto", BlockedByStrictLocal, false),
                ("auto", SignedOut, false),
                ("auto", Allowed, true),
            ] {
                let rig = Rig::new(&["甲", "乙"]);
                rig.build(&rig.server(), &["甲", "乙"]);
                if chosen {
                    rig.choose_local();
                }
                rig.state
                    .settings
                    .lock()
                    .unwrap()
                    .set(Settings::SEMANTIC_LOCAL_ONLY_KEY, fixed_local);
                rig.mode(mode);
                rig.assemble(availability);
                let case = (chosen, mode, availability, fixed_local);
                let (hits, state) = rig.ask().await;
                assert_eq!(hits, 0, "{case:?}");
                // 没选过改用本机、只把运行方式改成「本机」的：落点仍是服务端，由路由挡下。
                let blocked_by_route = !chosen && mode == "local";
                let expected = if blocked_by_route {
                    SemanticState::QueryFailed
                } else {
                    SemanticState::NoVectors
                };
                assert_eq!(state, expected, "{case:?}");
                rig.edit("甲", "# 甲\n\n改成六月了，地点另定。\n");
                let _ = rig.save("甲").await;
                assert!(rig.seen(CLOUD).is_empty(), "{case:?}");
            }
        }
    }

    /// 云端那一套在「本机」下用不上：面板只给「改用本机并重建」，也不再问要不要往云端补建；
    /// 本机没装嵌入模型时如实说没装，不拿云端那一套冒充可用。
    #[tokio::test]
    async fn on_this_computer_a_server_index_leaves_only_the_local_rebuild() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.server(), &["甲"]);
        for (mode, blocked, backfill) in [
            ("auto", false, AutoBackfill::AskOnce),
            ("local", true, AutoBackfill::Leave),
        ] {
            rig.mode(mode);
            let panel = preflight(&rig.state).unwrap();
            assert!(panel.available && panel.server_hosted, "{mode}");
            assert_eq!(panel.server_blocked, blocked, "{mode}");
            assert_eq!(panel.switch_to_local.unwrap().notes, 2, "{mode}");
            assert_eq!(backfill_now(&rig.state, &rig.server()), backfill, "{mode}");
        }

        rig.state.record_engine_models(Vec::new());
        for (mode, available, readiness) in
            [("auto", true, "ready"), ("local", false, "not_installed")]
        {
            rig.mode(mode);
            let panel = preflight(&rig.state).unwrap();
            assert_eq!(
                (panel.available, panel.readiness.as_str()),
                (available, readiness),
                "{mode}"
            );
        }
    }

    /// 建云端索引之前报的用量：只数还要发出去的段落；不由云端建、或云端那一套用不上，就没有这笔。
    #[tokio::test]
    async fn the_quota_notice_counts_only_what_would_be_sent() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.server(), &["甲"]);
        let first = rebuild_tokens(&rig.state).unwrap();
        assert!(first > 0);

        // 标题随这一段一起发出去：五个汉字，加上两个换行。
        rig.edit("乙", "# 乙\n\n四个字啊\n");
        assert_eq!(rebuild_tokens(&rig.state), Some(6));
        rig.build(&rig.server(), &["乙"]);
        assert_eq!(rebuild_tokens(&rig.state), Some(0));

        // 长笔记只改后半：前半的段落沿用旧向量，不再发，也不计。
        let long = |tail: &str| format!("# 乙\n\n{}\n\n{}\n", "前".repeat(1200), tail.repeat(1200));
        rig.edit("乙", &long("后"));
        let whole = rebuild_tokens(&rig.state).unwrap();
        rig.build(&rig.server(), &["乙"]);
        rig.edit("乙", &long("改"));
        let changed = rebuild_tokens(&rig.state).unwrap();
        assert!(0 < changed && changed < whole, "{changed} / {whole}");

        rig.mode("local");
        assert_eq!(rebuild_tokens(&rig.state), None, "云端那一套用不上");
        let local = Rig::new(&["甲", "乙"]);
        local.build(&local.local(), &["甲"]);
        assert_eq!(rebuild_tokens(&local.state), None, "在本机建不花额度");
    }

    /// 保存只写正在用的和正在建的：没开始建过的服务端那一套不因为存了一篇就冒出来，旧的服务端
    /// 那一套也不再收新正文。
    #[tokio::test]
    async fn a_saved_note_goes_only_into_the_sets_still_being_written() {
        let body = "# 甲\n\n改成六月了，地点另定。\n";
        // 正在用的在本机、落点在服务端而整库还没建过：只写本机那一套。
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.local(), &["甲", "乙"]);
        rig.mode("cloud");
        rig.edit("甲", body);
        rig.save("甲").await.unwrap();
        assert!(rig.fresh("甲", &rig.local()));
        assert!(rig.seen(CLOUD).is_empty());
        // 服务端那一套开始建了：两套都写。
        rig.embed("乙", &rig.server());
        rig.save("甲").await.unwrap();
        assert!(rig.fresh("甲", &rig.server()));
        // 回到本机之后，服务端那一套是上一套：冻结。
        rig.mode("auto");
        let sent = rig.seen(CLOUD).len();
        rig.edit("甲", "# 甲\n\n又改回五月了，地点不变。\n");
        rig.save("甲").await.unwrap();
        assert!(rig.fresh("甲", &rig.local()) && !rig.fresh("甲", &rig.server()));
        assert_eq!(rig.seen(CLOUD).len(), sent);

        // 正在用的在服务端、用户选了改用本机：新正文只进本机那一套。
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.server(), &["甲", "乙"]);
        rig.choose_local();
        rig.edit("甲", body);
        rig.save("甲").await.unwrap();
        assert!(rig.fresh("甲", &rig.local()) && !rig.fresh("甲", &rig.server()));
        // 服务端那一方还装着，但只答提问：硬往里写也写不进去。
        assert!(rig.registered(CLOUD));
        let generation = rig.state.vault_generation();
        let forced = embed_note(&rig.state, "Notes/甲.md", &rig.server(), generation).await;
        assert!(forced.unwrap_err().starts_with("EMBED_ASSIGNMENT_CHANGED"));
        assert!(rig.seen(CLOUD).is_empty());
    }

    /// 本机模型换过权重：旧的那一套没有谁算得了提问，不能拿新权重去查它。
    #[tokio::test]
    async fn an_index_built_by_other_weights_is_not_searched() {
        let rig = Rig::new(&["甲"]);
        let old = EmbeddingIndexIdentity {
            runtime_digest: format!("sha256:{}", "cd".repeat(32)),
            ..rig.local()
        };
        rig.build(&old, &["甲"]);
        assert_eq!(rig.ask().await, (0, SemanticState::NoVectors));
        // 也没有谁补得了它：起一次补建只会立刻停下，再排下一次，没完没了。
        assert!(missing_notes(&rig.state, &old, false).is_err());
        assert!(rig.seen(LOCAL).is_empty());
        rig.fill(&rig.local(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!(rig.ask().await, (1, SemanticState::Ready));
    }

    /// 标了「只在本机处理」的：本机那一套照收，服务端那一套建着也不进。
    #[tokio::test]
    async fn a_local_only_note_never_enters_the_server_set() {
        let rig = Rig::new(&["甲", "丙"]);
        rig.build(&rig.local(), &["甲", "丙"]);
        rig.mode("cloud");
        rig.embed("甲", &rig.server());
        rig.embed("丙", &rig.server());
        rig.edit("丙", LOCAL_ONLY_BODY);
        rig.save("丙").await.unwrap();
        assert!(rig.fresh("丙", &rig.local()));
        let progress = rig
            .fill(&rig.server(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!(progress.failed, 0);
        assert_eq!(
            rig.vault(|vault| vault.embedding_counts(&rig.server()).unwrap().0),
            1
        );
        assert!(rig.seen(CLOUD).is_empty());
    }

    /// 中途停下：换的事不算数，旧的照用；算好的留着，下次只补剩下的。
    #[tokio::test]
    async fn a_cancelled_build_keeps_the_old_index_and_what_was_done() {
        let rig = Rig::new(&["甲", "乙", "丙"]);
        rig.build(&rig.server(), &["甲", "乙", "丙"]);
        rig.choose_local();
        let cancel = AtomicBool::new(false);
        let progress = rig
            .fill(&rig.local(), &cancel, |_| {
                cancel.store(true, Ordering::Relaxed)
            })
            .await;
        assert!(progress.cancelled && progress.finished);
        assert_eq!(rig.current(), Some(rig.server()));
        assert_eq!(rig.ask().await, (3, SemanticState::Ready));

        let progress = rig
            .fill(&rig.local(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!(progress.done, 2);
        assert_eq!(rig.seen(LOCAL).len(), 3);
        assert_eq!(rig.current(), Some(rig.local()));
    }

    /// 切回上一套：没改过的一篇都不重算，只补改过的那篇。
    #[tokio::test]
    async fn going_back_to_the_previous_set_only_fills_what_changed() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.local(), &["甲", "乙"]);
        rig.build(&rig.server(), &["甲", "乙"]);
        rig.edit("甲", "# 甲\n\n改成六月了，地点另定。\n");
        rig.choose_local();
        let progress = rig
            .fill(&rig.local(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!((progress.done, rig.seen(LOCAL).len()), (1, 1));
        assert_eq!(rig.current(), Some(rig.local()));
        // 一篇都没改：什么都不用算，直接切过去。
        rig.build(&rig.server(), &["甲"]);
        rig.choose_local();
        let generation = rig.state.vault_generation();
        let left =
            switch_when_complete(&rig.state, &rig.local(), generation, &HashSet::new()).await;
        assert!(left.is_empty());
        assert_eq!(rig.current(), Some(rig.local()));
        assert_eq!(rig.seen(LOCAL).len(), 1);
    }

    /// 建的时候又改过的、被抢占掉的，跑完接着补，补齐了才切。
    #[tokio::test]
    async fn notes_changed_during_the_build_are_filled_before_switching() {
        let rig = Rig::new(&["甲", "乙", "丙"]);
        let edited = AtomicBool::new(false);
        let progress = rig
            .fill(&rig.local(), &AtomicBool::new(false), |_| {
                if !edited.swap(true, Ordering::Relaxed) {
                    for stem in ["甲", "乙", "丙"] {
                        if rig.fresh(stem, &rig.local()) {
                            rig.edit(stem, "# 改\n\n建到一半在应用外面改过。\n");
                        }
                    }
                }
            })
            .await;
        assert_eq!((progress.done, progress.total), (4, 4));
        assert_eq!(rig.current(), Some(rig.local()));
        for stem in ["甲", "乙", "丙"] {
            assert!(rig.fresh(stem, &rig.local()));
        }
    }

    /// 某一篇自己算不出来，不该让整库一直用不上新的；算的那一方不行了，才留在旧的那一套。
    #[tokio::test]
    async fn one_impossible_note_does_not_hold_the_library_back_but_a_dead_engine_does() {
        let rig = Rig::new(&["甲", "乙", "坏"]);
        *rig.fails.lock().unwrap() = |_, texts| texts.iter().any(|text| text.contains('坏'));
        let progress = rig
            .fill(&rig.local(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!((progress.done, progress.failed), (3, 1));
        assert_eq!(rig.current(), Some(rig.local()));
        assert_eq!(
            missing_notes(&rig.state, &rig.local(), false)
                .unwrap()
                .0
                .len(),
            1
        );

        let rig = Rig::new(&["甲", "乙"]);
        *rig.fails.lock().unwrap() = |seen, _| !seen.is_empty();
        let progress = rig
            .fill(&rig.local(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!((progress.done, progress.failed), (2, 1));
        assert_eq!(rig.current(), None);
    }

    /// 建到一半落点变了：立刻停，不把剩下的正文交给已经不该算的那一方，也不切换。
    #[tokio::test]
    async fn a_build_stops_when_its_side_is_no_longer_the_one_to_write() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.build(&rig.local(), &["甲", "乙"]);
        rig.mode("cloud");
        let progress = rig
            .fill(&rig.server(), &AtomicBool::new(false), |_| rig.mode("auto"))
            .await;
        assert!(progress.cancelled);
        assert_eq!(rig.seen(CLOUD).len(), 1);
        assert_eq!(rig.current(), Some(rig.local()));
    }

    /// 最后一篇算完那一刻被取消、或落点已经换走：齐了也不切。
    #[tokio::test]
    async fn a_whole_set_is_not_switched_to_after_a_cancel_or_a_change_of_side() {
        let rig = Rig::new(&["甲"]);
        rig.build(&rig.local(), &["甲"]);
        rig.embed("甲", &rig.server());
        rig.mode("cloud");
        let progress = rig
            .fill(&rig.server(), &AtomicBool::new(true), |_| {})
            .await;
        assert!(progress.cancelled);
        assert_eq!(rig.current(), Some(rig.local()));
        rig.mode("auto");
        let generation = rig.state.vault_generation();
        switch_when_complete(&rig.state, &rig.server(), generation, &HashSet::new()).await;
        assert_eq!(rig.current(), Some(rig.local()));
        // 落点还在它那一边时才切。
        rig.mode("cloud");
        rig.fill(&rig.server(), &AtomicBool::new(false), |_| {})
            .await;
        assert_eq!(rig.current(), Some(rig.server()));
    }

    /// 「相关」与深度体检读的是正在用的那一套，本机算的也要认得出来。
    #[tokio::test]
    async fn neighbours_and_duplicates_read_the_index_in_use() {
        let rig = Rig::new(&["甲", "乙"]);
        rig.embed("甲", &rig.local());
        assert!(!semantic_ready(&rig.state));
        rig.build(&rig.local(), &["甲", "乙"]);
        assert!(semantic_ready(&rig.state));
        assert_eq!(
            semantic_neighbours(&rig.state, "Notes/甲.md", 5),
            ["Notes/乙.md"]
        );
        assert_eq!(near_duplicate_pairs(&rig.state, 5).unwrap().len(), 1);
    }

    #[tokio::test]
    async fn an_installed_local_embedding_stays_local_when_server_is_connected() {
        struct NoBearer;
        #[async_trait::async_trait]
        impl luna_provider::asr_remote::BearerSource for NoBearer {
            async fn bearer(&self) -> Option<String> {
                None
            }
            async fn refresh(&self, _rejected: &str) -> Option<String> {
                None
            }
        }

        let dir = tempfile::tempdir().unwrap();
        let state = build_state_with_settings_persistence(
            Settings::with_defaults(),
            SettingsPersistence::Writable(dir.path().join("config.toml")),
            luna_vault::UsageStore::open(dir.path().join("usage-device.sqlite")).unwrap(),
            None,
        );
        state.set_cloud_server(crate::cloud::ServerRef::of("http://10.0.0.62:8090"));
        state.record_engine_models(vec![crate::local_engine::EngineModelRef {
            id: "bge-m3-q8_0-gguf".into(),
            kind: crate::local_engine::EngineModelKind::Embed,
            digest: Some("ab".repeat(32)),
            translation_only: false,
            size_bytes: 0,
        }]);
        refresh_embed_provider(
            &state,
            crate::cloud::CloudAvailability::Allowed,
            Arc::new(NoBearer),
        );
        assert!(state
            .provider_registry
            .get(&luna_core::ProviderId::from(
                luna_provider::LOCAL_EMBED_PROVIDER_ID
            ))
            .is_some());
        assert!(
            state
                .provider_registry
                .get(&luna_core::ProviderId::from(
                    luna_provider::CLOUD_EMBED_PROVIDER_ID
                ))
                .is_none(),
            "装在本机的嵌入被服务端连接覆盖"
        );
    }

    /// 嵌入槽指向随包引擎的嵌入条目（ADR-143）：
    /// ① 引擎清单里没有它 → 不装 Provider、就绪判定如实说「未安装」，不臆造一个目标；
    /// ② 装了 → 只装随包引擎嵌入 Provider，索引身份的目标是**条目 id**、摘要是**权重 sha256**
    ///    （换运行时身份必然不同 → 全库重建一次，这是对的）；
    /// ③ 同一时刻只留一个本机嵌入 Provider。
    #[tokio::test]
    async fn an_engine_embedding_entry_assembles_the_bundled_engine_and_its_own_identity() {
        use crate::local_engine::{EngineModelKind, EngineModelRef};
        let dir = tempfile::tempdir().unwrap();
        let state = build_state_with_settings_persistence(
            Settings::with_defaults(),
            SettingsPersistence::Writable(dir.path().join("config.toml")),
            luna_vault::UsageStore::open(dir.path().join("usage-device.sqlite")).unwrap(),
            None,
        );
        let registered = |id: &str| {
            state
                .provider_registry
                .get(&luna_core::ProviderId::from(id))
                .is_some()
        };
        struct UnusedBearer;
        #[async_trait::async_trait]
        impl luna_provider::asr_remote::BearerSource for UnusedBearer {
            async fn bearer(&self) -> Option<String> {
                unreachable!("本机档不取凭据")
            }
            async fn refresh(&self, _rejected: &str) -> Option<String> {
                unreachable!("本机档不取凭据")
            }
        }
        let assemble = || {
            refresh_embed_provider(
                &state,
                crate::cloud::CloudAvailability::SignedOut,
                Arc::new(UnusedBearer),
            );
        };

        assert!(assignment_target_supported("bge-m3-q8_0-gguf"));
        assert!(
            !assignment_target_supported("gguf-daec91ffb5dd"),
            "导入条目没有审核过的 profile"
        );
        assert_eq!(embed_model(&state).as_deref(), Some("bge-m3"));

        assemble();
        assert!(!registered(luna_provider::LOCAL_EMBED_PROVIDER_ID));
        assert_eq!(resolve_embedding_identity(&state).as_str(), "not_installed");

        state.record_engine_models(vec![EngineModelRef {
            id: "bge-m3-q8_0-gguf".into(),
            kind: EngineModelKind::Embed,
            digest: Some("ab".repeat(32)),
            translation_only: false,
            size_bytes: 0,
        }]);
        assemble();
        assert!(registered(luna_provider::LOCAL_EMBED_PROVIDER_ID));
        let EmbeddingReadiness::Ready(identity) = resolve_embedding_identity(&state) else {
            panic!("装了就该就绪");
        };
        assert_eq!(identity.target_id, "bge-m3-q8_0-gguf");
        assert_eq!(
            identity.runtime_digest,
            format!("sha256:{}", "ab".repeat(32))
        );
        assert_eq!(identity.dimension, 1024);
    }

    /// 目录里每个嵌入 GGUF 条目都必须映射到一张 profile，映射里的每个 id 都必须真在目录里：
    /// 漏一条的表现是「装好了却说不支持」，多一条（目录删了映射还在）是死映射。
    #[test]
    fn every_catalog_embedding_entry_maps_to_a_profile() {
        // 已撤下的也算：装着它的机器仍要查得到 profile。
        let embed_entries: Vec<&str> = luna_model_catalog::bundled()
            .iter()
            .chain(luna_model_catalog::withdrawn())
            .filter(|e| {
                matches!(
                    e.gguf.as_ref().map(|g| g.role),
                    Some(luna_model_catalog::GgufRole::Embed { .. })
                )
            })
            .map(|e| e.id.as_str())
            .collect();
        assert!(!embed_entries.is_empty());
        for id in &embed_entries {
            let key =
                engine_entry_profile_key(id).unwrap_or_else(|| panic!("{id} 没有 profile 映射"));
            assert!(
                embedding_profile(key).is_some(),
                "{id} → {key} 不在 profile 表里"
            );
        }
        for id in ["bge-m3-q8_0-gguf", "qwen3-embedding-0.6b-q8_0-gguf"] {
            assert!(embed_entries.contains(&id), "映射里的 {id} 已不在目录里");
        }
    }

    /// 预估耗时用 S16 的**平台值**而不是乐观数，批大小落在实测的吞吐平台上。
    ///
    /// 用极短串量到的 16 ms/片会把「1 万片 40 分钟」说成「2.7 分钟」——那种预估比不给更糟，
    /// 因为用户正是据此决定要不要现在点开始。写成编译期断言：调这两个常量的人立刻撞墙，
    /// 不必等跑测试。
    const _CONSTANTS_MATCH_THE_SPIKE: () = {
        assert!(
            SECONDS_PER_CHUNK >= 0.2,
            "S16 实测批 8+ 的平台是 0.245 秒/片"
        );
        // 1 万片 ≈ 41.7 分钟，与 spike 报告的 40.5–44.5 分钟对得上。
        assert!(10_000.0 * SECONDS_PER_CHUNK / 60.0 <= 45.0);
        assert!(10_000.0 * SECONDS_PER_CHUNK / 60.0 >= 40.0);
        // 批 8 即到吞吐平台，再大只是让取消更迟钝。
        assert!(EMBED_BATCH >= 8);
        assert!(EMBED_BATCH <= 32);
    };

    /// **服务端跑嵌入时，索引身份不得向本机引擎要权重摘要。**
    ///
    /// 这是「服务端 embed 接入」最容易漏掉的一半，而漏掉它整件事就是**不通**的：本机没有
    /// 那个权重 → `resolve_embedding_identity` 回 `NotInstalled` →
    /// 拿不到身份 → 索引写入整条不执行 → 语义检索静默退回纯
    /// 关键词。用户看到的是「AI 由服务端提供」，而语义索引是唯一完全不生效的那一项，
    /// **且不报任何错**。
    ///
    /// 断言**刻意不碰本机那一条分支**：开发机上多半装着本机嵌入模型，于是「本机拿不到身份」这个前提在 CI 上成立、在开发机上不成立——一条
    /// 看心情红的测试比没有测试更糟。故只钉服务端那一档的确定性质：装上云嵌入 Provider
    /// 之后，身份必须是 `server:<分桶>:<模型>` 形状。反向验证（删掉那条分支即红）证明
    /// 它不是空跑。
    #[tokio::test]
    async fn a_server_side_embedding_does_not_ask_the_local_runtime_for_a_digest() {
        let dir = tempfile::tempdir().unwrap();
        let state = build_state_with_settings_persistence(
            Settings::with_defaults(),
            SettingsPersistence::Writable(dir.path().join("config.toml")),
            luna_vault::UsageStore::open(dir.path().join("usage-device.sqlite")).unwrap(),
            None,
        );
        state.set_cloud_server(crate::cloud::ServerRef::of("http://10.0.0.62:8090"));

        // 装上云嵌入 Provider（= 落点在服务端），身份必须**不再**依赖本机引擎。
        struct NoBearer;
        #[async_trait::async_trait]
        impl luna_provider::asr_remote::BearerSource for NoBearer {
            async fn bearer(&self) -> Option<String> {
                None
            }
            async fn refresh(&self, _rejected: &str) -> Option<String> {
                None
            }
        }
        state.provider_registry.register_or_replace(Arc::new(
            luna_provider::CloudEmbedProvider::new(luna_provider::CloudEmbedConfig {
                api_base: "http://10.0.0.62:8090".into(),
                display_name: "服务端嵌入".into(),
                profile_id: luna_vault::BGE_M3_PROFILE.cloud_profile_id.to_owned(),
                bearer: Arc::new(NoBearer),
                gate: state.outbound_gate(),
            }),
        ));

        let EmbeddingReadiness::Ready(identity) = resolve_embedding_identity(&state) else {
            panic!(
                "服务端跑嵌入却仍向本机引擎要权重摘要——索引写入整条不执行，\
                 语义检索静默退回纯关键词，且不报任何错"
            );
        };
        assert!(
            identity.runtime_digest.starts_with("server:"),
            "服务端那一档的身份必须**看得出**不是权重哈希（服务端不下发摘要，\
             假装有一个才是错的）：实得 {}",
            identity.runtime_digest
        );
        assert!(
            identity.runtime_digest.contains("10.0.0.62:8090"),
            "身份里没有服务端标识——换台服务端时索引不会重建，两个向量空间会被混用"
        );
    }

    /// **换落点必须换索引身份——而这条链此前没有任何一处被端到端断言过。**
    ///
    /// 上一条只钉了「服务端那一档的身份长什么样」（`starts_with("server:")` +
    /// `contains(一台写死的地址)`），它在**两台服务端返回同一个身份**时照样全绿。而那正是
    /// 要防的那个错：两台服务端跑的权重我们无法证明相同，身份若不跟着变，两个向量空间就被
    /// 混进同一份索引——症状只是"搜得不太准"，不报错、也无法归因（TDD-14 §3.3.1 ⑥）。
    ///
    /// 身份是 `EmbeddingIndexIdentity` **整体**参与比较的（`Vault::embeddings_fresh` 用
    /// `==`），所以这里断言的就是喂给它的那个值：A ≠ B ⇒ 每一篇笔记都变 pending ⇒ 全库重建。
    #[tokio::test]
    async fn switching_the_endpoint_changes_the_index_identity_and_forces_a_full_rebuild() {
        struct NoBearer;
        #[async_trait::async_trait]
        impl luna_provider::asr_remote::BearerSource for NoBearer {
            async fn bearer(&self) -> Option<String> {
                None
            }
            async fn refresh(&self, _rejected: &str) -> Option<String> {
                None
            }
        }

        async fn identity_on(api_base: &str) -> luna_vault::EmbeddingIndexIdentity {
            let dir = tempfile::tempdir().unwrap();
            let state = build_state_with_settings_persistence(
                Settings::with_defaults(),
                SettingsPersistence::Writable(dir.path().join("config.toml")),
                luna_vault::UsageStore::open(dir.path().join("usage-device.sqlite")).unwrap(),
                None,
            );
            state.set_cloud_server(crate::cloud::ServerRef::of(api_base));
            state.provider_registry.register_or_replace(Arc::new(
                luna_provider::CloudEmbedProvider::new(luna_provider::CloudEmbedConfig {
                    api_base: api_base.to_owned(),
                    display_name: "服务端嵌入".into(),
                    profile_id: luna_vault::BGE_M3_PROFILE.cloud_profile_id.to_owned(),
                    bearer: Arc::new(NoBearer),
                    gate: state.outbound_gate(),
                }),
            ));
            match resolve_embedding_identity(&state) {
                EmbeddingReadiness::Ready(identity) => *identity,
                other => panic!("服务端落点下必须解得出身份，实得 {}", other.as_str()),
            }
        }

        let on_a = identity_on("https://10.0.0.62:8443").await;
        let on_b = identity_on("https://another.internal:8443").await;

        assert_ne!(
            on_a, on_b,
            "换了服务端而索引身份没变——两台服务端的向量会被当成同一个空间混进一份索引，\
             `EmbeddingIndexIdentity` 存在的全部理由就是不让这件事发生"
        );
        assert_ne!(
            on_a.runtime_digest, on_b.runtime_digest,
            "区别必须落在 runtime_digest（「这批向量由谁产出」）上，而不是别的字段碰巧不同"
        );

        // 反过来同样要成立：同一台服务端换个写法**不算**换了一台，否则每次把地址从
        // http 改成 https、或多打一个尾斜杠，用户就要白等一次全库重建。
        let same_server_other_spelling = identity_on("http://10.0.0.62:8443/").await;
        assert_eq!(
            on_a, same_server_other_spelling,
            "同一台服务端被判成了两台——用户改个写法就要重建整库，而重建不是免费的"
        );
    }
}
