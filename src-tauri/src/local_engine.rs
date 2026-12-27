//! 随包推理引擎的编排（ADR-143）：已装 GGUF → 启动前内存预检 → preset → 启动 / 停止路由器。
//!
//! 监管（拉起、探活、重启、熔断）在 `luna_engine::llama`；这里只回答「该不该跑、跑哪些、
//! 每个给多大上下文」。三个时机调用 [`reconcile`]：应用启动、GGUF 条目装完、GGUF 条目删掉；
//! 请求要用的模型上次因内存没收进来时，[`admit`] 再判一次。
//!
//! 内存预检是硬要求（P0-7：Metal 超额会让整机看门狗 panic，监管器根本来不及介入）：
//! 放不下的模型**不进 preset**，并如实报给界面，而不是让引擎去硬加载。

use std::collections::HashSet;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use luna_engine::llama::budget::{
    margin_mib, plan, Estimator, FitParamsEstimator, FitRequest, FitVerdict,
};
use luna_engine::llama::{render_preset, runtime, KvType, LaunchSpec, ModelRole, PresetModel};
use luna_model_catalog::GgufRole;
use tauri::Manager as _;

use crate::model_store::DeviceTier;

/// 档位决定的路由器参数。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct TierLimits {
    /// 同时常驻的模型数（纯 LRU，没有嵌入豁免，P0-2）。
    pub models_max: u32,
    /// 空闲多久休眠（秒）：子进程保留、显存释放，首个请求自动唤醒。
    pub sleep_idle_seconds: u32,
    /// 对话模型的上下文上限（token）。
    pub chat_ctx: u32,
}

/// 档位 → 路由器参数（实施方案 §4.1：休眠 Low 5 min / Standard 15 min / High 30 min）。
#[must_use]
pub(crate) fn tier_limits(tier: DeviceTier) -> TierLimits {
    match tier {
        DeviceTier::Low => TierLimits {
            models_max: 1,
            sleep_idle_seconds: 300,
            chat_ctx: 8192,
        },
        // 16k 而不是 8k：蒸馏 / 主题生成按 16k 窗设计，而
        // 引擎的窗加载时就定死、超窗当场拒绝。Qwen3.5 是混合注意力，16k 的 KV 代价很小；
        // 真放不下时内存预检会先退 KV、再减窗，蒸馏随之按实际窗缩分片（`DistillBudget`）。
        DeviceTier::Standard => TierLimits {
            models_max: 2,
            sleep_idle_seconds: 900,
            chat_ctx: 16_384,
        },
        DeviceTier::High => TierLimits {
            models_max: 3,
            sleep_idle_seconds: 1800,
            chat_ctx: 16_384,
        },
    }
}

/// 对话模型的上下文下限：低于它不值得加载（对话 + 系统提示词放不下）。
const CHAT_MIN_CTX: u32 = 4096;
/// 对话模型的提示缓存上限（MiB）：放得下一两段被别的任务打断的对话，切回来不用从头重算
/// （一段约 5 000 token 的上下文实测占 300 MiB 上下）。嵌入没有可复用的前缀，不设。
const PROMPT_CACHE_MIB: u32 = 512;
/// 嵌入模型的上下文下限：分块上限 1800 字符，2048 token 足够。
const EMBED_MIN_CTX: u32 = 2048;

/// 一个进了 preset 的模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedModel {
    pub id: String,
    pub name: String,
    pub preset: PresetModel,
    /// 走了退让档（KV 改 q8_0 或上下文被减）。
    pub degraded: bool,
    /// 准入时按这组参数估出的需求（MiB）：它常驻期间占着的那份，重新编排时原数加回。
    pub need_mib: u64,
}

/// 一个因内存没进 preset 的模型。
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Refusal {
    pub id: String,
    pub name: String,
    /// `None` = 估不出来（工具缺失 / 输出格式变化），按拒绝处理。
    pub need_mib: Option<u64>,
    pub budget_mib: Option<u64>,
}

/// 一次编排的结论（界面读它说明「加载了哪些、为什么有的没加载」）。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct EnginePlan {
    pub models: Vec<PlannedModel>,
    pub refused: Vec<Refusal>,
}

/// 已装引擎模型的身份与候选、以及扫描本身在 `luna-model-catalog` / `luna-model-fetch`
/// （应用与 `luna` CLI 同一份，PRD-08-002）。
pub(crate) use luna_model_catalog::assignment::{EngineModelKind, EngineModelRef};
pub(crate) use luna_model_fetch::layout::EngineCandidate;

/// Provider 侧的「引擎现在在哪」（`luna_provider::LocalEngineSource`）：每次请求现问监管器。
pub(crate) struct SupervisorSource {
    pub supervisor: luna_engine::llama::LlamaServerSupervisor,
    /// 应用句柄（启动时由 [`spawn_startup`] 写入）；重新收模型要用它。
    pub app: Arc<OnceLock<tauri::AppHandle>>,
}

#[async_trait::async_trait]
impl luna_provider::LocalEngineSource for SupervisorSource {
    fn endpoint(&self) -> Option<luna_provider::LocalEngineEndpoint> {
        self.supervisor
            .endpoint()
            .map(|(base_url, api_key)| luna_provider::LocalEngineEndpoint { base_url, api_key })
    }

    async fn admit(&self, model: &str) -> bool {
        let Some(app) = self.app.get().cloned() else {
            return true;
        };
        let model = model.to_owned();
        // 独立任务：请求中途被取消时，编排不能停在「引擎已停、结论还没写」的半路。
        tauri::async_runtime::spawn(async move { admit(&app, &model).await })
            .await
            .unwrap_or(true)
    }

    fn hold(&self) -> Option<Box<dyn Send + Sync>> {
        Some(Box::new(self.supervisor.hold()))
    }
}

/// 纯决策：已装的 GGUF 条目 + 档位 + 可用内存 → 哪些进 preset、各自参数。
///
/// 顺序 = 预算优先级，由调用方排好（见 [`by_priority`]）。
///
/// `previous` + `resident`：上一次的编排结论与此刻已常驻在路由器里的模型（见 [`resident_models`]）。
/// 系统报的可用内存已经扣掉了常驻模型，下面又按估算给它们记账——不加回就是同一份内存扣两次，
/// 装完一个新模型后已常驻的嵌入模型会被自己挤掉。加回的是它准入时记下的估算（与扣账同一口径），
/// 且只加回本次仍在评估的模型：正在删掉的模型不在 `installed` 里，没在跑的不在 `resident` 里。
pub(crate) fn plan_engine(
    installed: &[EngineCandidate],
    tier: DeviceTier,
    available_mib: u64,
    physical_mib: u64,
    previous: &EnginePlan,
    resident: &HashSet<String>,
    estimator: &dyn Estimator,
) -> EnginePlan {
    let available_mib = previous
        .models
        .iter()
        .filter(|m| resident.contains(&m.id) && installed.iter().any(|c| c.id == m.id))
        .fold(available_mib, |sum, m| sum.saturating_add(m.need_mib));
    let limits = tier_limits(tier);
    let requests: Vec<FitRequest> = installed
        .iter()
        .map(|c| {
            let (ctx, min_ctx, prompt_cache_mib) = match c.role {
                GgufRole::Chat { .. } => (
                    c.max_context.min(limits.chat_ctx),
                    CHAT_MIN_CTX,
                    PROMPT_CACHE_MIB,
                ),
                GgufRole::Embed { .. } => (c.max_context, EMBED_MIN_CTX, 0),
            };
            FitRequest {
                id: c.id.clone(),
                ctx,
                min_ctx,
                prompt_cache_mib,
            }
        })
        .collect();
    let verdicts = plan(
        available_mib,
        margin_mib(physical_mib),
        &requests,
        estimator,
    );

    let mut out = EnginePlan::default();
    for (c, verdict) in installed.iter().zip(verdicts) {
        match verdict {
            FitVerdict::Fits {
                ctx,
                kv,
                prompt_cache_mib,
                degraded,
                need_mib,
            } => out.models.push(PlannedModel {
                id: c.id.clone(),
                name: c.name.clone(),
                preset: PresetModel {
                    id: c.id.clone(),
                    path: c.path.clone(),
                    role: ModelRole::from(c.role),
                    ctx,
                    kv,
                    prompt_cache_mib,
                },
                degraded,
                need_mib,
            }),
            FitVerdict::Refused {
                need_mib,
                budget_mib,
            } => out.refused.push(Refusal {
                id: c.id.clone(),
                name: c.name.clone(),
                need_mib: Some(need_mib),
                budget_mib: Some(budget_mib),
            }),
            FitVerdict::Unknown(_) => out.refused.push(Refusal {
                id: c.id.clone(),
                name: c.name.clone(),
                need_mib: None,
                budget_mib: None,
            }),
        }
    }
    out
}

/// 排出预算优先级：正在用的在前（`in_use` 的顺序），装着没在用的在后，其中对话先于嵌入；其余保持
/// 目录顺序。不先看在不在用，装着却没选的模型会占掉内存，选中的那个反而进不来。
fn by_priority(installed: &mut [EngineCandidate], in_use: &[String]) {
    installed.sort_by_key(|c| {
        let used = in_use.iter().position(|id| *id == c.id);
        (
            used.unwrap_or(in_use.len()),
            matches!(c.role, GgufRole::Embed { .. }),
        )
    });
}

/// 为一个请求重排：它排到在用、但此刻没加载的前面，没人在用的翻译模型不该一直占着额度，让搜笔记的
/// 进不来。加载着的不让位，免得两边轮流挤、引擎来回重启；打头的对话模型也不让。
fn make_room(in_use: &mut Vec<String>, requested: &str, loaded: &[String]) {
    let from = in_use.iter().position(|id| id == requested);
    let from = from.unwrap_or_else(|| {
        in_use.push(requested.to_owned());
        in_use.len() - 1
    });
    if let Some(to) = (1..from).find(|&i| !loaded.contains(&in_use[i])) {
        in_use[to..=from].rotate_right(1);
    }
}

/// 重排之后，原来收着的 `keep` 是不是没了。
fn drops(before: &EnginePlan, after: &EnginePlan, keep: Option<&str>) -> bool {
    let has = |plan: &EnginePlan| plan.models.iter().any(|m| Some(m.id.as_str()) == keep);
    has(before) && !has(after)
}

/// 此刻已常驻在路由器里的模型 id。
///
/// 路由器按 pid 文件找；每个已加载的模型是它的一个子进程，可执行文件就是随包 `llama-server`、
/// 命令行带 `--alias <id>`（路由器拉起子实例时按 preset 节名传入）。没在跑的模型没有子进程，
/// 自然不算；路由器没在跑（没有 pid 文件或进程已不在）时返回空表。
fn resident_models(pid_path: &Path, server_bin: &Path) -> HashSet<String> {
    use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
    let Some(router) = std::fs::read_to_string(pid_path)
        .ok()
        .and_then(|s| s.trim().parse::<u32>().ok())
    else {
        return HashSet::new();
    };
    let router = sysinfo::Pid::from_u32(router);
    let mut sys = sysinfo::System::new();
    sys.refresh_processes_specifics(
        ProcessesToUpdate::All,
        true,
        ProcessRefreshKind::nothing()
            .with_cmd(UpdateKind::Always)
            .with_exe(UpdateKind::Always),
    );
    let ours = |exe: Option<&Path>| {
        exe.is_some_and(
            |exe| match (exe.canonicalize(), server_bin.canonicalize()) {
                (Ok(a), Ok(b)) => a == b,
                _ => exe == server_bin,
            },
        )
    };
    if !sys.process(router).is_some_and(|p| ours(p.exe())) {
        return HashSet::new();
    }
    sys.processes()
        .values()
        .filter(|p| p.parent() == Some(router) && ours(p.exe()))
        .filter_map(|p| model_alias(p.cmd()).map(str::to_owned))
        .collect()
}

/// 子实例命令行里 `--alias` 后面那一项（= preset 节名 = 模型 id）。
fn model_alias(cmd: &[std::ffi::OsString]) -> Option<&str> {
    let at = cmd.iter().position(|arg| arg == "--alias")?;
    cmd.get(at + 1)?.to_str()
}

/// 已装、可进引擎的模型（[`luna_model_fetch::layout::installed_engine_candidates`]）。
fn installed_candidates(models_root: &std::path::Path) -> Vec<EngineCandidate> {
    luna_model_fetch::layout::installed_engine_candidates(
        models_root,
        crate::model_store::engine_build(),
    )
}

/// 按当前已装模型与内存状况，让引擎处于该处的状态（幂等）：没有可跑的模型就停；
/// 有就按预检结论生成 preset 启动；参数与在跑的一致则不动（重启会丢掉已加载的模型）。
/// `force_restart`：权重文件换了而 preset 文本没变（模型更新）时，必须重启才会加载新权重。
pub(crate) async fn reconcile(app: &tauri::AppHandle, force_restart: bool) {
    run_plan(app, force_restart, None).await;
}

/// 引擎重启后等它就绪的上限；过了就放行，由请求自己如实报「连不上」。
const READMIT_READY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(30);

/// 请求要用的模型引擎收不收。没被拒过就是收；上次因内存没收的，内存看着够了就重新编排一次，
/// 收进来了等引擎就绪再放行。
async fn admit(app: &tauri::AppHandle, model: &str) -> bool {
    let state = app.state::<crate::ipc::AppState>();
    let plan = state.local_engine_plan().lock().await.clone();
    if !plan.refused.iter().any(|r| r.id == model) {
        return true;
    }
    let (total_mib, available) = tauri::async_runtime::spawn_blocking(memory_now)
        .await
        .unwrap_or_default();
    if !may_fit_now(&plan, model, available, margin_mib(total_mib)) {
        return false;
    }
    run_plan(app, false, Some(model)).await;
    if state
        .local_engine_plan()
        .lock()
        .await
        .refused
        .iter()
        .any(|r| r.id == model)
    {
        return false;
    }
    let mut status = state.local_engine().subscribe();
    let settled = status.wait_for(|s| {
        matches!(
            s.state,
            luna_engine::llama::EngineState::Ready { .. }
                | luna_engine::llama::EngineState::Tripped
        )
    });
    let _ = tokio::time::timeout(READMIT_READY_TIMEOUT, settled).await;
    true
}

/// 换了对话模型：新选的那个上次没收，就趁现在让它进来，不等第一次提问。
pub(crate) async fn admit_chosen_chat(app: &tauri::AppHandle) {
    let state = app.state::<crate::ipc::AppState>();
    if let Some(model) = state.effective_assignment(&state.settings_snapshot(), "default_llm") {
        admit(app, &model).await;
    }
}

/// 上次没收的模型此刻**可能**放得下（每次请求都问，故先算这个便宜的上界，再去跑估算工具）：
/// 已收的模型可能正常驻着，按全部在驻加回。需求估不出来的不再试。
fn may_fit_now(plan: &EnginePlan, model: &str, available_mib: u64, margin: u64) -> bool {
    let admitted: u64 = plan.models.iter().map(|m| m.need_mib).sum();
    plan.refused
        .iter()
        .find(|r| r.id == model)
        .and_then(|r| r.need_mib)
        .is_some_and(|need| need.saturating_add(margin) <= available_mib.saturating_add(admitted))
}

/// [`reconcile`] 的本体。`only_if_admits`：只为收进这个模型而跑——收不进来、有别的请求在途
/// （重启会打断它），或要拿正在用的对话模型去换，就什么都不动。
async fn run_plan(app: &tauri::AppHandle, force_restart: bool, only_if_admits: Option<&str>) {
    let state = app.state::<crate::ipc::AppState>();
    let mut plan_slot = state.local_engine_plan().lock().await;
    let supervisor = state.local_engine().clone();

    let runtime = app
        .path()
        .resource_dir()
        .ok()
        .and_then(|root| runtime::locate(&root));
    let models_root = state.models_root(app);
    let mut installed = installed_candidates(&models_root);
    // 已装清单变了 → 槽位里的裸 id 可能刚从「不认识」变成「随包引擎条目」（或反过来），
    // 按新清单重装配 Provider；清单没变不动。
    if state.record_engine_models(installed.iter().map(EngineCandidate::model_ref).collect()) {
        crate::cloud::reconfigure_cloud_stack(app, &state);
    }
    let settings = state.settings_snapshot();
    let slot = |slot| state.effective_assignment(&settings, slot);
    let chat = slot("default_llm");
    let mut in_use: Vec<String> = [
        chat.clone(),
        slot("realtime_llm"),
        slot("default_embedding"),
    ]
    .into_iter()
    .flatten()
    .collect();
    if let Some(id) = only_if_admits {
        make_room(&mut in_use, id, &supervisor.loaded_models().await);
    }
    by_priority(&mut installed, &in_use);
    let (Some(runtime), false) = (runtime, installed.is_empty()) else {
        supervisor.stop().await;
        log_plan_changes(&plan_slot, &EnginePlan::default());
        *plan_slot = EnginePlan::default();
        emit_changed(app);
        return;
    };
    let Ok(data_dir) = app.path().app_data_dir() else {
        return;
    };

    let tier = crate::hardware::probe_tier();
    let fit_params = runtime.fit_params.clone();
    let server_bin = runtime.server.clone();
    let pid_path = data_dir.join("llama").join("router.pid");
    let previous = plan_slot.clone();
    let computed = tauri::async_runtime::spawn_blocking(move || {
        let mut estimator = FitParamsEstimator::new(fit_params);
        for c in &installed {
            let full_batch = matches!(c.role, GgufRole::Embed { encoder: true, .. });
            estimator = estimator.with_model(c.id.clone(), c.path.clone(), full_batch);
        }
        let (total_mib, available) = memory_now();
        let resident = resident_models(&pid_path, &server_bin);
        plan_engine(
            &installed, tier, available, total_mib, &previous, &resident, &estimator,
        )
    })
    .await
    .unwrap_or_default();

    if only_if_admits.is_some_and(|id| {
        supervisor.busy()
            || !computed.models.iter().any(|m| m.id == id)
            || drops(&plan_slot, &computed, chat.as_deref())
    }) {
        return;
    }
    if computed.models.is_empty() {
        supervisor.stop().await;
    } else {
        let limits = tier_limits(tier);
        let presets: Vec<PresetModel> = computed.models.iter().map(|m| m.preset.clone()).collect();
        match render_preset(limits.sleep_idle_seconds, &presets) {
            Ok(preset_ini) => {
                let dir = data_dir.join("llama");
                let spec = LaunchSpec {
                    server_bin: runtime.server,
                    preset_ini,
                    preset_path: dir.join("preset.ini"),
                    pid_path: dir.join("router.pid"),
                    models_max: limits
                        .models_max
                        .min(u32::try_from(presets.len()).unwrap_or(u32::MAX)),
                };
                let running = !matches!(
                    supervisor.status().state,
                    luna_engine::llama::EngineState::Stopped
                        | luna_engine::llama::EngineState::Tripped
                );
                if force_restart || !(running && supervisor.current_spec().as_ref() == Some(&spec))
                {
                    supervisor.start(spec).await;
                }
            }
            Err(error) => {
                // 只有编程错误会走到这里（id / 路径非法）；宁可不起，也不带着坏 preset 起。
                eprintln!("[local-engine] preset 生成失败：{error}");
                supervisor.stop().await;
            }
        }
    }
    log_plan_changes(&plan_slot, &computed);
    *plan_slot = computed;
    drop(plan_slot);
    emit_changed(app);
    // 加载给对话模型的上下文可能变了（换了模型、内存退让）：对话的上下文预算跟着重问。
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        crate::ipc::refresh_chat_context_window(&app).await;
    });
}

/// 这个本机文本模型被请求时还要多占多少内存（MiB）：在当前编排里、路由器里还没加载时为编排记下的
/// 估算；已加载（那份内存已经占着）或不在编排里（路由器不会装它）为 `None`。问不到路由器时按没加载算。
#[cfg(feature = "voice-clone")]
pub(crate) async fn pending_load_mib(state: &crate::ipc::AppState, model_id: &str) -> Option<u64> {
    let models = state.local_engine_plan().lock().await.models.clone();
    let loaded = state.local_engine().loaded_models().await;
    pending_need(&models, &loaded, model_id)
}

/// [`pending_load_mib`] 的判定：在编排里且还没加载时为编排记下的需求。
#[cfg(feature = "voice-clone")]
fn pending_need(models: &[PlannedModel], loaded: &[String], model_id: &str) -> Option<u64> {
    let need = models.iter().find(|m| m.id == model_id)?.need_mib;
    (!loaded.iter().any(|id| id == model_id)).then_some(need)
}

/// 编排前后哪些模型被拒掉、被卸下：每个变化一行，只含模型 id、结果码与原因码（TDD-12）。
fn plan_changes(before: &EnginePlan, after: &EnginePlan) -> Vec<String> {
    let refusal_reason = |id: &str| {
        after.refused.iter().find(|r| r.id == id).map(|r| {
            if r.need_mib.is_some() {
                "MEMORY"
            } else {
                "SIZE_UNKNOWN"
            }
        })
    };
    let mut lines = Vec::new();
    for model in &before.models {
        if !after.models.iter().any(|m| m.id == model.id) {
            let reason = refusal_reason(&model.id).unwrap_or("NOT_PLANNED");
            lines.push(format!("{} result=UNLOADED reason={reason}", model.id));
        }
    }
    for refusal in &after.refused {
        let was_known = before.models.iter().any(|m| m.id == refusal.id)
            || before.refused.iter().any(|r| r.id == refusal.id);
        if !was_known {
            let reason = refusal_reason(&refusal.id).unwrap_or("MEMORY");
            lines.push(format!("{} result=REFUSED reason={reason}", refusal.id));
        }
    }
    lines
}

fn log_plan_changes(before: &EnginePlan, after: &EnginePlan) {
    for line in plan_changes(before, after) {
        eprintln!("[local-engine] {line}");
    }
}

/// 「还剩多少内存」（MiB）。
///
/// macOS 上**不用 sysinfo 的 `available_memory`**：它的公式是「空闲 + 非活跃 + 可清除 − 压缩器占用」，
/// 而压缩器占用本来就不在前三项里，等于重复扣除——内存压力越大越被低估。真机实测（2026-10-07，
/// 16 GB）：压缩器 4.6 GB 时它算出 −177 MiB（截成 0），把 1.9 GB 的翻译模型判成放不下，
/// 而系统自己报 53% 可用。改用内核的 `kern.memorystatus_level`（可用百分比，活动监视器的
/// 「内存压力」即据此）× 物理内存；读不到时才退回 sysinfo。
fn available_mib(total_mib: u64, sysinfo_available_mib: u64) -> u64 {
    memorystatus_level()
        .map(|percent| level_to_mib(percent, total_mib))
        .unwrap_or(sysinfo_available_mib)
}

/// 此刻的 `(物理内存, 还能用多少)`（MiB）。
fn memory_now() -> (u64, u64) {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let total_mib = sys.total_memory() / (1024 * 1024);
    (
        total_mib,
        available_mib(total_mib, sys.available_memory() / (1024 * 1024)),
    )
}

/// 此刻还能用多少内存（MiB，口径同本机文本模型的准入）：本机语音合成的准入也用它。
#[cfg(feature = "voice-clone")]
pub(crate) fn free_mib_now() -> u64 {
    memory_now().1
}

fn level_to_mib(percent: u64, total_mib: u64) -> u64 {
    total_mib * percent.min(100) / 100
}

#[cfg(target_os = "macos")]
fn memorystatus_level() -> Option<u64> {
    let out = std::process::Command::new("/usr/sbin/sysctl")
        .args(["-n", "kern.memorystatus_level"])
        .output()
        .ok()?;
    String::from_utf8_lossy(&out.stdout).trim().parse().ok()
}

#[cfg(not(target_os = "macos"))]
fn memorystatus_level() -> Option<u64> {
    None
}

/// 启动：首轮编排 → 记「引擎就绪」里程碑。
pub(crate) fn spawn_startup(app: &tauri::AppHandle) {
    app.state::<crate::ipc::AppState>()
        .attach_local_engine_app(app.clone());
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        reconcile(&app, false).await;
        app.state::<crate::startup::StartupTimeline>()
            .mark(crate::startup::StartupMilestone::EngineReady);
    });
}

/// 后台跑一次 [`reconcile`]（启动、删除之后调用，不阻塞命令返回）。
pub(crate) fn spawn_reconcile(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { reconcile(&app, false).await });
}

/// GGUF 装完 / 更新完：强制重启（更新时 preset 不变而文件变了；新装时 preset 本来就变了）。
pub(crate) fn spawn_reconcile_restart(app: &tauri::AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { reconcile(&app, true).await });
}

/// 把监管器的状态变化转成前端事件（应用启动时挂一次）。
pub(crate) fn forward_status_changes(app: &tauri::AppHandle) {
    let mut rx = app
        .state::<crate::ipc::AppState>()
        .local_engine()
        .subscribe();
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        while rx.changed().await.is_ok() {
            emit_changed(&app);
            // 引擎起来了：正在录音、译文因此停着的，接着译（PRD-04-003）。
            if matches!(
                rx.borrow().state,
                luna_engine::llama::EngineState::Ready { .. }
            ) {
                crate::cloud::resume_live_translation(&app);
            }
        }
    });
}

fn emit_changed(app: &tauri::AppHandle) {
    use tauri_specta::Event as _;
    let _ = crate::ipc::LocalEngineStatusChanged {}.emit(app);
}

/// 预检结论里 KV 的展示写法。
pub(crate) fn kv_label(kv: KvType) -> &'static str {
    kv.as_arg()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn planned(id: &str) -> PlannedModel {
        PlannedModel {
            id: id.into(),
            name: id.into(),
            preset: PresetModel {
                id: id.into(),
                path: std::path::PathBuf::from("/m"),
                role: ModelRole::Chat { thinking: false },
                ctx: 4096,
                kv: KvType::F16,
                prompt_cache_mib: 0,
            },
            degraded: false,
            need_mib: 0,
        }
    }

    #[cfg(feature = "voice-clone")]
    #[test]
    fn pending_need_counts_only_a_planned_model_not_yet_loaded() {
        let models = [PlannedModel {
            need_mib: 2_053,
            ..planned("hy-mt3")
        }];
        assert_eq!(pending_need(&models, &[], "hy-mt3"), Some(2_053));
        assert_eq!(
            pending_need(&models, &["hy-mt3".into()], "hy-mt3"),
            None,
            "已加载"
        );
        assert_eq!(pending_need(&models, &[], "qwen"), None, "不在编排里");
    }

    fn refused(id: &str, need: Option<u64>) -> Refusal {
        Refusal {
            id: id.into(),
            name: id.into(),
            need_mib: need,
            budget_mib: need.map(|_| 100),
        }
    }

    #[test]
    fn plan_changes_name_each_refused_or_unloaded_model_with_a_reason() {
        let before = EnginePlan {
            models: vec![planned("bge-m3"), planned("old")],
            refused: vec![refused("big", Some(9_000))],
        };
        let after = EnginePlan {
            models: vec![planned("qwen")],
            refused: vec![
                refused("bge-m3", Some(700)),
                refused("big", Some(9_000)),
                refused("odd", None),
            ],
        };
        assert_eq!(
            plan_changes(&before, &after),
            vec![
                "bge-m3 result=UNLOADED reason=MEMORY".to_owned(),
                "old result=UNLOADED reason=NOT_PLANNED".to_owned(),
                "odd result=REFUSED reason=SIZE_UNKNOWN".to_owned(),
            ]
        );
        // 没有变化就不出声：每次编排都重报一遍的日志没人会看。
        assert!(plan_changes(&after, &after).is_empty());
    }
    use luna_engine::llama::budget::Projection;

    /// 线性假估算：每个模型 base + ctx 部分；q8_0 时 ctx 部分减半。
    struct Fake;
    impl Estimator for Fake {
        fn estimate(&self, id: &str, ctx: u32, kv: KvType) -> Result<Projection, String> {
            let base = if id.contains("4b") {
                3000
            } else if id.contains("bge") {
                700
            } else {
                1900
            };
            let ctx_part = u64::from(ctx) / 16;
            let ctx_part = if kv == KvType::Q8_0 {
                ctx_part / 2
            } else {
                ctx_part
            };
            Ok(Projection {
                total_mib: base + ctx_part,
            })
        }
    }

    fn entry(id: &str) -> EngineCandidate {
        EngineCandidate::from_entry(
            luna_model_catalog::find(id).unwrap(),
            PathBuf::from(format!("/m/{id}/weights.gguf")),
        )
        .unwrap()
    }

    /// 导入条目的上下文取训练上下文与角色上限的较小者；对话一律按思考模型关思考。
    #[test]
    fn imported_models_become_candidates_with_capped_context() {
        use crate::model_import::{ImportOrigin, ImportedManifest, ImportedRole};
        let manifest = |role, ctx| ImportedManifest {
            kind: "imported".into(),
            id: "gguf-x".into(),
            name: "X".into(),
            origin: ImportOrigin::LocalFile {
                file_name: "x.gguf".into(),
            },
            sha256: "0".repeat(64),
            size_bytes: 1,
            architecture: "qwen35".into(),
            context_length: ctx,
            role,
            license: None,
        };
        let chat = EngineCandidate::from_imported(
            &manifest(ImportedRole::Chat, 262_144),
            PathBuf::from("/m/x"),
        );
        assert_eq!(chat.max_context, 16_384);
        assert_eq!(chat.role, GgufRole::Chat { thinking: true });
        let small = EngineCandidate::from_imported(
            &manifest(ImportedRole::Chat, 2048),
            PathBuf::from("/m/x"),
        );
        assert_eq!(
            small.max_context, 2048,
            "never more than the model was trained for"
        );
    }

    #[test]
    fn high_tier_with_room_loads_everything_at_full_settings_chat_first() {
        let mut installed = [
            entry("bge-m3-q8_0-gguf"),
            entry("qwen3.5-4b-q4_k_m-gguf"),
            entry("hy-mt2-1.8b-q8_0-gguf"),
        ];
        by_priority(&mut installed, &[]);
        let p = plan_engine(
            &installed,
            DeviceTier::High,
            12_000,
            16_384,
            &EnginePlan::default(),
            &HashSet::new(),
            &Fake,
        );
        let ids: Vec<&str> = p.models.iter().map(|m| m.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "qwen3.5-4b-q4_k_m-gguf",
                "hy-mt2-1.8b-q8_0-gguf",
                "bge-m3-q8_0-gguf"
            ]
        );
        assert!(p.refused.is_empty());
        let caches: Vec<u32> = p.models.iter().map(|m| m.preset.prompt_cache_mib).collect();
        assert_eq!(caches, [512, 512, 0], "chat models only");
        let qwen = &p.models[0].preset;
        assert_eq!(qwen.ctx, 16_384);
        assert_eq!(qwen.role, ModelRole::Chat { thinking: true });
        assert_eq!(
            p.models[1].preset.ctx, 8192,
            "hy-mt2 capped by its catalog max_context"
        );
        assert!(matches!(
            p.models[2].preset.role,
            ModelRole::Embed { encoder: true, .. }
        ));
    }

    /// 装着 2B、选的是 4B：先给 4B 留内存。按 id 排时 2B 在前，4B 永远进不来。
    #[test]
    fn the_chosen_chat_model_gets_memory_before_the_ones_not_in_use() {
        let mut installed = [
            entry("bge-m3-q8_0-gguf"),
            entry("qwen3.5-2b-q8_0-gguf"),
            entry("qwen3.5-4b-q4_k_m-gguf"),
        ];
        // 预算 = 9000 − 2457 = 6543：4B（4024）加 BGE（1212）剩 1307，2B 退到底（1900 + 128）也放不下。
        let plan = |installed: &[EngineCandidate]| {
            plan_engine(
                installed,
                DeviceTier::High,
                9_000,
                16_384,
                &EnginePlan::default(),
                &HashSet::new(),
                &Fake,
            )
        };
        let ids = |p: &EnginePlan| p.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        let in_use = |chat: &str| [chat.to_owned(), "bge-m3-q8_0-gguf".to_owned()];

        by_priority(&mut installed, &in_use("qwen3.5-4b-q4_k_m-gguf"));
        let p = plan(&installed);
        assert_eq!(ids(&p), ["qwen3.5-4b-q4_k_m-gguf", "bge-m3-q8_0-gguf"]);
        assert_eq!(p.refused[0].id, "qwen3.5-2b-q8_0-gguf");

        by_priority(&mut installed, &in_use("qwen3.5-2b-q8_0-gguf"));
        assert_eq!(ids(&plan(&installed))[0], "qwen3.5-2b-q8_0-gguf");
    }

    /// 搜笔记时，没加载的翻译模型让位；加载着的、和打头的对话模型不让。翻译自己来时照样在前。
    #[test]
    fn a_requested_model_goes_before_the_ones_in_use_but_not_loaded() {
        let order = |requested: &str, loaded: &[&str]| {
            let mut in_use = ["chat", "translate", "embed"].map(str::to_owned).to_vec();
            let loaded: Vec<String> = loaded.iter().map(|id| (*id).to_owned()).collect();
            make_room(&mut in_use, requested, &loaded);
            in_use.join(" ")
        };
        assert_eq!(order("embed", &["chat"]), "chat embed translate");
        assert_eq!(order("embed", &[]), "chat embed translate");
        assert_eq!(
            order("embed", &["chat", "translate"]),
            "chat translate embed"
        );
        assert_eq!(order("translate", &["embed"]), "chat translate embed");
        assert_eq!(order("chat", &[]), "chat translate embed");
        assert_eq!(order("other", &["translate"]), "chat translate other embed");
    }

    /// 搜笔记的模型申请装入时重排，不许把正在用的对话模型挤出去；挤掉不在用的可以。
    #[test]
    fn another_model_cannot_push_out_the_chosen_chat_model() {
        let with = |ids: &[&str]| EnginePlan {
            models: ids.iter().map(|id| planned(id)).collect(),
            refused: vec![],
        };
        let before = with(&["4b", "2b"]);
        assert!(drops(&before, &with(&["bge"]), Some("4b")));
        assert!(!drops(&before, &with(&["4b", "bge"]), Some("4b")));
        assert!(
            !drops(&with(&["2b"]), &with(&["4b"]), Some("4b")),
            "本来就没收"
        );
        assert!(!drops(&before, &with(&["bge"]), None));
    }

    /// 档位封顶：Low 8k（连模型本身都要精打细算），Standard / High 16k（蒸馏按 16k 设计）。
    #[test]
    fn tiers_cap_chat_context() {
        let ctx = |tier| {
            plan_engine(
                &[entry("qwen3.5-2b-q8_0-gguf")],
                tier,
                12_000,
                16_384,
                &EnginePlan::default(),
                &HashSet::new(),
                &Fake,
            )
            .models[0]
                .preset
                .ctx
        };
        assert_eq!(ctx(DeviceTier::Low), 8192);
        assert_eq!(ctx(DeviceTier::Standard), 16_384);
        assert_eq!(ctx(DeviceTier::High), 16_384);
    }

    /// P0-7 的教训落到编排层：放不下的模型不进 preset，并带着需要 / 可用的数字报出来。
    #[test]
    fn a_model_that_does_not_fit_is_left_out_not_forced() {
        let installed = [entry("qwen3.5-4b-q4_k_m-gguf"), entry("bge-m3-q8_0-gguf")];
        // 物理 16 GB → 余量 2457；可用 5200 → 预算 2743：4B 下限 q8 也要 3128，放不下；bge 放得下
        let p = plan_engine(
            &installed,
            DeviceTier::High,
            5200,
            16_384,
            &EnginePlan::default(),
            &HashSet::new(),
            &Fake,
        );
        assert_eq!(p.models.len(), 1);
        assert_eq!(p.models[0].id, "bge-m3-q8_0-gguf");
        assert_eq!(p.refused.len(), 1);
        assert_eq!(p.refused[0].id, "qwen3.5-4b-q4_k_m-gguf");
        assert!(p.refused[0].need_mib.unwrap() > p.refused[0].budget_mib.unwrap());
    }

    /// 一次准入：上一轮只有 BGE 时的编排结论（全参数 8192 / f16，假估算 1212 MiB）。
    fn bge_admitted() -> EnginePlan {
        let p = plan_engine(
            &[entry("bge-m3-q8_0-gguf")],
            DeviceTier::Low,
            10_000,
            16_384,
            &EnginePlan::default(),
            &HashSet::new(),
            &Fake,
        );
        assert_eq!(p.models[0].need_mib, 1212);
        p
    }

    fn resident(ids: &[&str]) -> HashSet<String> {
        ids.iter().map(|id| (*id).to_owned()).collect()
    }

    /// ⑦：16 GB、系统可用约 30%（4915 MiB，余量 2457）。BGE 已常驻时系统可用已扣过它，
    /// 加回准入估算 1212 后，对话模型 2412 与 BGE 1212 都放得下；BGE 没在跑时照旧拒掉。
    #[test]
    fn a_resident_model_is_not_charged_twice_when_a_new_model_arrives() {
        let installed = [entry("qwen3.5-0.8b-q8_0-gguf"), entry("bge-m3-q8_0-gguf")];
        let ids = |p: &EnginePlan| p.models.iter().map(|m| m.id.clone()).collect::<Vec<_>>();
        let previous = bge_admitted();

        let kept = plan_engine(
            &installed,
            DeviceTier::Low,
            4915,
            16_384,
            &previous,
            &resident(&["bge-m3-q8_0-gguf"]),
            &Fake,
        );
        assert_eq!(ids(&kept), ["qwen3.5-0.8b-q8_0-gguf", "bge-m3-q8_0-gguf"]);
        assert!(kept.refused.is_empty());

        let cold = plan_engine(
            &installed,
            DeviceTier::Low,
            4915,
            16_384,
            &previous,
            &HashSet::new(),
            &Fake,
        );
        assert_eq!(ids(&cold), ["qwen3.5-0.8b-q8_0-gguf"]);
        assert_eq!(cold.refused[0].id, "bge-m3-q8_0-gguf");
    }

    /// 加回的只是常驻模型自己准入时那份：新装模型的需求照旧扣，正在删掉的模型（还在跑、
    /// 但已不在已装清单里）不加回。可用 3500 + BGE 1212 − 余量 2457 = 2255；对话模型退到
    /// q8_0 用掉 2156，剩 99，BGE 放不下。
    #[test]
    fn the_new_model_still_pays_for_itself() {
        let installed = [entry("qwen3.5-0.8b-q8_0-gguf"), entry("bge-m3-q8_0-gguf")];
        let mut previous = bge_admitted();
        let mut leaving = planned("hy-mt2-1.8b-q8_0-gguf");
        leaving.need_mib = 5000;
        previous.models.push(leaving);
        let p = plan_engine(
            &installed,
            DeviceTier::Low,
            3500,
            16_384,
            &previous,
            &resident(&["bge-m3-q8_0-gguf", "hy-mt2-1.8b-q8_0-gguf"]),
            &Fake,
        );
        assert_eq!(p.models.len(), 1);
        assert_eq!(p.models[0].id, "qwen3.5-0.8b-q8_0-gguf");
        assert!(p.models[0].degraded);
        assert_eq!(p.refused[0].id, "bge-m3-q8_0-gguf");
        assert_eq!(p.refused[0].budget_mib, Some(99));
    }

    /// 同一个模型重新编排：加回量正好是它准入时记下的估算，不多不少。
    #[test]
    fn the_add_back_is_exactly_the_admitted_estimate() {
        let previous = bge_admitted();
        let admitted = previous.models[0].need_mib;
        let p = plan_engine(
            &[entry("qwen3.5-0.8b-q8_0-gguf"), entry("bge-m3-q8_0-gguf")],
            DeviceTier::Low,
            3600,
            16_384,
            &previous,
            &resident(&["bge-m3-q8_0-gguf"]),
            &Fake,
        );
        let chat = p.models[0].need_mib;
        assert_eq!(
            p.refused[0].budget_mib,
            Some(3600 + admitted - margin_mib(16_384) - chat)
        );
    }

    /// 上次没收的模型何时值得重新编排：内存真够了才跑估算工具；已收的模型按在驻加回。
    #[test]
    fn a_refused_model_is_tried_again_only_once_memory_could_hold_it() {
        let mut plan = EnginePlan {
            models: vec![],
            refused: vec![refused("qwen", Some(3_779)), refused("odd", None)],
        };
        assert!(!may_fit_now(&plan, "qwen", 6_235, 2_457), "差 1 MiB");
        assert!(may_fit_now(&plan, "qwen", 6_236, 2_457), "正好");
        assert!(!may_fit_now(&plan, "odd", 60_000, 2_457), "估不出来");
        plan.models.push(PlannedModel {
            need_mib: 700,
            ..planned("bge-m3")
        });
        assert!(may_fit_now(&plan, "qwen", 5_536, 2_457), "加回在驻的");
    }

    /// 子实例按 `--alias` 认模型；没有这一项的进程不认。
    #[test]
    fn a_child_is_identified_by_its_alias() {
        let cmd = |args: &[&str]| {
            args.iter()
                .map(std::ffi::OsString::from)
                .collect::<Vec<_>>()
        };
        assert_eq!(
            model_alias(&cmd(&[
                "llama-server",
                "--alias",
                "bge-m3-q8_0-gguf",
                "--model",
                "/m/w"
            ])),
            Some("bge-m3-q8_0-gguf")
        );
        assert_eq!(model_alias(&cmd(&["llama-server", "--alias"])), None);
        assert_eq!(
            model_alias(&cmd(&["llama-server", "--models-preset", "/p"])),
            None
        );
    }

    #[test]
    fn an_estimator_failure_refuses_rather_than_guessing() {
        struct Broken;
        impl Estimator for Broken {
            fn estimate(&self, _: &str, _: u32, _: KvType) -> Result<Projection, String> {
                Err("missing".into())
            }
        }
        let p = plan_engine(
            &[entry("hy-mt2-1.8b-q8_0-gguf")],
            DeviceTier::High,
            64_000,
            65_536,
            &EnginePlan::default(),
            &HashSet::new(),
            &Broken,
        );
        assert!(p.models.is_empty());
        assert_eq!(p.refused[0].need_mib, None);
    }

    /// 启动钩子必须挂在 `app.manage(state)` 之后：它们经 `app.state::<AppState>()` 取监管器，
    /// 放在前面会在 setup 里 panic——setup 不能展开，应用启动即 abort。真机踩过一次
    /// （2026-10-07），headless 闸门全绿也抓不到，故用源码顺序钉住。
    #[test]
    fn startup_hooks_run_after_app_state_is_managed() {
        let lib = include_str!("lib.rs");
        let managed = lib
            .find("app.manage(state);")
            .expect("lib.rs manages AppState");
        for hook in [
            "local_engine::forward_status_changes(",
            "local_engine::spawn_startup(",
            "ipc::open_startup_vault_when_local(",
        ] {
            let at = lib
                .find(hook)
                .unwrap_or_else(|| panic!("{hook} not wired in lib.rs"));
            assert!(
                at > managed,
                "{hook} runs before app.manage(state) — setup would abort"
            );
        }
    }

    #[test]
    fn availability_comes_from_the_kernel_level_not_a_double_counted_formula() {
        // 真机那一刻：16 GB、内核报 53% 可用；sysinfo 公式给 0
        assert_eq!(level_to_mib(53, 16_384), 8683);
        assert_eq!(level_to_mib(150, 16_384), 16_384, "clamped");
        // 同一刻：1.9 GB 翻译模型（估 2.44 GiB）放得下，P0 事故那组（~14 GB）放不下
        let budget = level_to_mib(53, 16_384) - margin_mib(16_384);
        assert!(budget > 2500 && budget < 13_992);
        #[cfg(target_os = "macos")]
        assert!(
            memorystatus_level().is_some_and(|p| p <= 100),
            "sysctl readable on this host"
        );
    }

    #[test]
    fn tiers_scale_residency_and_sleep() {
        assert_eq!(tier_limits(DeviceTier::Low).models_max, 1);
        assert_eq!(tier_limits(DeviceTier::High).models_max, 3);
        assert!(
            tier_limits(DeviceTier::Low).sleep_idle_seconds
                < tier_limits(DeviceTier::High).sleep_idle_seconds
        );
    }
}
