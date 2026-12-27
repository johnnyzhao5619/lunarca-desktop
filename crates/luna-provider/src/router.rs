//! 路由（TDD-01 §4）：Job → 有序候选 Provider 列表（首选→兜底）。

use crate::registry::ProviderRegistry;
use luna_core::{
    AudioRef, Capability, ComputeMode, ComputePolicy, ComputeTask, ExhaustedReason, Job, JobKind,
    Placement, ProviderId, ProviderLocation, RouteReason,
};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, PoisonError, RwLock};

/// 可热切换的选路依据（`Router`、设置副作用与账户刷新共享同一份）。
#[derive(Clone, Debug, Default)]
pub struct ComputePolicyHandle {
    policy: Arc<RwLock<ComputePolicy>>,
    quota_refused: Arc<tokio::sync::Notify>,
    local_text: Arc<AtomicUsize>,
}

/// 一件正在本机跑的文本任务；丢弃即算做完。
pub struct LocalTextRunning(Arc<AtomicUsize>);

impl Drop for LocalTextRunning {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::Relaxed);
    }
}

impl ComputePolicyHandle {
    /// 此刻的依据。「本机已有一件没做完」现数，不进存着的那份：它随每件任务起落。
    #[must_use]
    pub fn get(&self) -> ComputePolicy {
        let mut policy = self
            .policy
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        if policy.busy.is_none() && self.local_text.load(Ordering::Relaxed) > 0 {
            policy.busy = Some(RouteReason::Occupied);
        }
        policy
    }

    /// 记一件文本任务开始在本机跑。
    #[must_use]
    pub fn local_text_running(&self) -> LocalTextRunning {
        self.local_text.fetch_add(1, Ordering::Relaxed);
        LocalTextRunning(Arc::clone(&self.local_text))
    }

    /// 服务端刚以额度为由拒绝了一次：本机记着的额度状态多半过时了。状态本身仍只由服务端的
    /// 答复写（这一次可能只是这一项放不下），这里只叫醒去重取的那一方。
    pub fn note_quota_refusal(&self) {
        self.quota_refused.notify_one();
    }

    /// 等下一次 [`Self::note_quota_refusal`]。
    pub async fn quota_refused(&self) {
        self.quota_refused.notified().await;
    }

    /// 改其中一部分，回「变没变」。设置一侧与账户一侧各写各的字段，互不覆盖。
    pub fn update(&self, change: impl FnOnce(&mut ComputePolicy)) -> bool {
        let mut policy = self.policy.write().unwrap_or_else(PoisonError::into_inner);
        let before = policy.clone();
        change(&mut policy);
        *policy != before
    }
}

/// 路由失败。
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum RouteError {
    /// 没有任何 Provider 支持该能力。
    #[error("no provider supports capability {0:?}")]
    NoProvider(Capability),
    /// 有 Provider 支持，但严格本地模式把它们（外发型）全过滤了。
    #[error("strict-local mode: no local provider supports capability {0:?}")]
    NoLocalProvider(Capability),
    /// 云端额度用完，而本机没有能接手的 Provider，或这项任务要等额度恢复（ADR-193 ③）。
    #[error("cloud quota exhausted and capability {capability:?} is not handed to this device")]
    QuotaExhausted {
        capability: Capability,
        reason: ExhaustedReason,
    },
    /// 流式会话没有指明由谁执行。见 [`Router::resolve`] 里那段论证。
    #[error("streaming transcribe job has no preferred provider (it must match the one given to register_stream)")]
    StreamNotPinned,
    /// 流式会话钉的那个 Provider 此刻不在候选里（未注册，或被严格本地挡掉）。
    #[error("the provider owning this stream session ({0}) is unavailable")]
    StreamProviderUnavailable(ProviderId),
}

/// 路由器：按能力 + 策略把 Job 解析为有序候选 Provider。
pub struct Router {
    registry: Arc<ProviderRegistry>,
    policy: ComputePolicyHandle,
}

impl Router {
    /// 用一个注册表构造。
    #[must_use]
    pub fn new(registry: Arc<ProviderRegistry>) -> Self {
        Self {
            registry,
            policy: ComputePolicyHandle::default(),
        }
    }

    /// 选路依据的句柄：改一次，之后每次 `resolve` 都按新的排。
    #[must_use]
    pub fn policy_handle(&self) -> ComputePolicyHandle {
        self.policy.clone()
    }

    /// 这次调用的任务类（按此刻的任务表归类）。
    #[must_use]
    pub fn task_of(&self, job: &Job) -> ComputeTask {
        self.policy
            .get()
            .task_of(job.kind.capability(), job.origin, job.input_chars())
    }

    fn placement(&self, job: &Job) -> Placement {
        let placement = self
            .policy
            .get()
            .placement_for(job.kind.capability(), self.task_of(job));
        if placement == Placement::LocalFirst && job.routing.reason.is_some() {
            return Placement::CloudFirst; // 后台任务等够了，调用方已标明改道
        }
        placement
    }

    /// 解析候选 Provider（有序：首选→兜底）。
    ///
    /// 顺序（TDD-01 §4）：① 硬约束（能力匹配 + 严格本地过滤掉外发型）；② 用户明确
    /// 指定的 Provider；③ 这项任务此刻的去向（[`ComputePolicy::placement_for`]）。顺序由领域
    /// 位置与稳定 id 决定，不依赖启动时序或注册先后。
    ///
    /// # Errors
    /// 无候选时返回 [`RouteError`]，并区分"压根没有"与"被严格本地挡掉"。
    pub fn resolve(&self, job: &Job) -> Result<Vec<ProviderId>, RouteError> {
        let cap = job.kind.capability();
        let stand_in = self.task_model(job);
        if let Some(reason) = self.policy.get().exhausted_for(cap) {
            if self.waits_for_quota(job) {
                return Err(RouteError::QuotaExhausted {
                    capability: cap,
                    reason,
                });
            }
        }
        let placement = self.placement(job);
        // 严格本地（隐私闸）、运行方式「本机」与额度用完在这里合流：都不让外部 Provider 进候选。
        let local_only = job.routing.local_only || placement == Placement::LocalOnly;
        // 任务表限定的模型在时，槽位定向（如专用翻译模型）不接这类任务：任务表说它不够格。
        let preferred = if stand_in.is_some() {
            None
        } else {
            self.preferred_for(job)
        };

        // 嵌入钉了谁就只问谁：换一方算出来的是另一个向量空间（ADR-198 ④）。
        let bound = matches!(job.kind, JobKind::Embed { .. }) && self.is_pinned(job);
        let providers = self.registry.all();
        let mut candidates: Vec<(ProviderId, ProviderLocation)> = providers
            .iter()
            .filter(|p| {
                let caps = p.capabilities();
                let explicitly_selected = preferred
                    .as_ref()
                    .or(stand_in.as_ref())
                    .is_some_and(|preferred| preferred == &p.id());
                caps.supports(cap)
                    && (!(caps.explicit_only || bound) || explicitly_selected)
                    && !(local_only && caps.location.is_external())
            })
            .map(|p| (p.id(), p.capabilities().location))
            .collect();

        if candidates.is_empty() {
            let any_supports = providers.iter().any(|p| p.capabilities().supports(cap));
            return Err(if any_supports && local_only {
                // 严格本地或「本机」在前：那是用户选的，额度与此无关。
                let policy = self.policy.get();
                match policy.exhausted_for(cap) {
                    Some(reason)
                        if !job.routing.local_only && policy.mode != ComputeMode::Local =>
                    {
                        RouteError::QuotaExhausted {
                            capability: cap,
                            reason,
                        }
                    }
                    _ => RouteError::NoLocalProvider(cap),
                }
            } else {
                RouteError::NoProvider(cap)
            });
        }

        // 流式会话**绑定在具体 Provider 实例上**：`StreamId` 登记在那一个实例的表里，
        // 采集侧的窗口也只投进它的通道。
        //
        // 于是兜底链在这里不只是无用，而是有害：换一条腿去执行，它的登记表里根本没有
        // 这个 `StreamId`，用户拿到的是「未注册的流式会话」——一条完全指错方向的错误，
        // 真正的原因是首选那条不可用。而在 ADR-038 之后注册表里确实同时存在多个流式
        // 转写 Provider（本机 whisper / 服务端实时 / 两者的降级组合），这不再是假想。
        if matches!(
            &job.kind,
            JobKind::Transcribe {
                audio: AudioRef::Stream(_),
                ..
            }
        ) {
            // **流式腿只认调用点显式钉的那一个，不接受槽位映射代填**：会话绑定在
            // **Provider 实例**上（`StreamId` 登在它的登记表里），而槽位映射解析出来的是
            // 「设置里配的那个 id」——两者平时相同，一旦不同，用户拿到的是「未注册的流式
            // 会话」这条完全指错方向的错误。故这里读的是 `routing.preferred_provider`
            // 本身，不是 `preferred`。
            let Some(pinned) = job.routing.preferred_provider.clone() else {
                return Err(RouteError::StreamNotPinned);
            };
            return if candidates.iter().any(|(id, _)| id == &pinned) {
                Ok(vec![pinned])
            } else {
                Err(RouteError::StreamProviderUnavailable(pinned))
            };
        }

        let local_first = placement != Placement::CloudFirst;
        candidates.sort_by(|(left_id, left_location), (right_id, right_location)| {
            let rank = |location: ProviderLocation| {
                if local_first {
                    u8::from(location.is_external())
                } else {
                    u8::from(!location.is_external())
                }
            };
            let left_preferred = preferred.as_ref().is_some_and(|p| p == left_id);
            let right_preferred = preferred.as_ref().is_some_and(|p| p == right_id);
            // 限定的模型排在本机这一侧的最前：云端先去时它是第一个兜底。
            let left_stand_in = stand_in.as_ref() == Some(left_id);
            let right_stand_in = stand_in.as_ref() == Some(right_id);
            right_preferred
                .cmp(&left_preferred)
                .then_with(|| rank(*left_location).cmp(&rank(*right_location)))
                .then_with(|| right_stand_in.cmp(&left_stand_in))
                .then_with(|| left_id.as_str().cmp(right_id.as_str()))
        });

        Ok(candidates.into_iter().map(|(id, _)| id).collect())
    }

    /// 本次路由的**定向 Provider**：调用点显式钉的那一个，否则按「泳道 → 模型槽位」
    /// 总映射（[`Job::model_slot`]）从注册表的槽位分配表里解析。
    ///
    /// **选路收敛成一处是 ADR-083 ⑥ 的全部
    /// 内容**。此前档位由各调用点自己解析槽位、再把结果当 `preferred_provider` 传下来，
    /// 那个做法有两处必然失效：① 调用点解析出来的只可能是**本机**的 provider id
    ///（`realtime_llm_provider_id`），所以算力一交给服务端「实时档」这个区分当场消失，
    /// 而设置页仍显示它生效；② 声明是会漏的——弹窗翻译这条调用点从头到尾没进过那条装配，
    /// 于是本该最看重延迟的调用落在质量档上。现在档位由 `Job` 的形状推导，调用点一律不传。
    ///
    /// 仍然保留「调用点显式钉」这条通路：它表达的是**实例绑定**（流式会话钉在
    /// `register_stream` 的那一个实例上、批量 ASR 钉在 `explicit_only` 的批量档 whisper 上），
    /// 与「这次调用要哪一档服务」是两个问题。
    /// 这项任务在本机不可达、尚无可见输出时，可否交给外部候选（ADR-187 ③）。
    ///
    /// 只对**按任务表先去本机**的任务放开。被钉在某个 Provider 上的任务（调用点定向，或整槽
    /// 分配——用户选的本机模型）不放开：显式的本机选择不因为它失败就开始外发。
    #[must_use]
    pub fn allows_local_to_cloud(&self, job: &Job) -> bool {
        // 看的是不忙时的去向：这一件自己正在本机跑，也会让本机算作「忙」。
        luna_core::is_text_task(job.kind.capability())
            && self.policy.get().placement_at_rest(self.task_of(job)) == Placement::LocalFirst
            && !self.is_pinned(job)
    }

    /// 云端以额度为由做不了时，这一件等恢复，不换到本机（[`ComputePolicy::waits_for_quota`]）。
    /// 用户当面点的（`Interactive`）、只许在本机的、指定了本机模型的不等；任务表限定的本机
    /// 模型装着时也不等，交给它。
    #[must_use]
    pub fn waits_for_quota(&self, job: &Job) -> bool {
        luna_core::is_text_task(job.kind.capability())
            && job.priority != luna_core::Priority::Interactive
            && !job.routing.local_only
            && !self.is_pinned(job)
            && self.task_model(job).is_none()
            && self.policy.get().waits_for_quota(self.task_of(job))
    }

    /// 任务表给这类任务限定、且已装的本机模型（应用按任务表登记）；只许在本机的、指定了模型的照旧。
    fn task_model(&self, job: &Job) -> Option<ProviderId> {
        let id = crate::local_task_provider_id(self.task_of(job));
        (!job.routing.local_only && !self.is_pinned(job) && self.registry.get(&id).is_some())
            .then_some(id)
    }

    /// 被钉在某个 Provider 上：调用点定向，或用户的整槽分配。
    fn is_pinned(&self, job: &Job) -> bool {
        job.routing.preferred_provider.is_some()
            || job
                .model_slot()
                .and_then(|slot| self.registry.slot_assignment(slot))
                .is_some_and(|(_, local_first_only)| !local_first_only)
    }

    /// 排在首位的这一侧是不是因为本机忙或额度用完才轮到它的（写进执行记录）。
    ///
    /// 没连云端时本机忙不忙都是本机，那不叫改道。
    #[must_use]
    pub fn diverted(&self, job: &Job, first: &ProviderId) -> Option<RouteReason> {
        let capability = job.kind.capability();
        if !luna_core::is_text_task(capability) || job.routing.local_only || self.is_pinned(job) {
            return None;
        }
        let reason = job
            .routing
            .reason
            .or_else(|| self.policy.get().diverted(self.task_of(job)))?;
        let external = |provider: &Arc<dyn luna_core::AIProvider>| {
            provider.capabilities().location.is_external()
        };
        let holds = match reason {
            RouteReason::QuotaExhausted => self
                .registry
                .all()
                .iter()
                .any(|p| external(p) && p.capabilities().supports(capability)),
            _ => self.registry.get(first).is_some_and(|p| external(&p)),
        };
        holds.then_some(reason)
    }

    fn preferred_for(&self, job: &Job) -> Option<ProviderId> {
        job.routing.preferred_provider.clone().or_else(|| {
            let (provider, local_first_only) = self.registry.slot_assignment(job.model_slot()?)?;
            // 只服务先去本机的任务的定向（ADR-187 ⑥）：否则随装的专用翻译模型会把先去云端的
            // 二次翻译与实时转译也排到云端前面。判据与排序同一句。
            let applies = !local_first_only || self.placement(job) != Placement::CloudFirst;
            applies.then_some(provider)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mock::{capability_set, MockProvider, MockScript};
    use luna_core::{Job, JobKind, JobOrigin, Lang, ProviderLocation, RoutingHint, TextRef};

    fn translate_job(routing: RoutingHint) -> Job {
        let mut job = Job::new(
            JobKind::Translate {
                text: TextRef::Inline("hi".into()),
                source: None,
                target: Lang::from("zh"),
                instruction: None,
                template: None,
            },
            JobOrigin::PopupTranslate,
        );
        job.routing = routing;
        job
    }

    fn registry_with(
        providers: Vec<(&str, ProviderLocation, Capability)>,
    ) -> Arc<ProviderRegistry> {
        let reg = ProviderRegistry::new();
        for (id, loc, cap) in providers {
            reg.register(Arc::new(MockProvider::new(
                id,
                capability_set(&[cap], loc),
                MockScript::TextResult("x".into()),
            )));
        }
        Arc::new(reg)
    }

    #[test]
    fn explicit_only_provider_never_enters_an_untargeted_fallback_chain() {
        let reg = ProviderRegistry::new();
        reg.register(Arc::new(MockProvider::new(
            "default",
            capability_set(&[Capability::Translate], ProviderLocation::Cloud),
            MockScript::TextResult("default".into()),
        )));
        let mut realtime_caps =
            capability_set(&[Capability::Translate], ProviderLocation::LocalService);
        realtime_caps.explicit_only = true;
        reg.register(Arc::new(MockProvider::new(
            "realtime",
            realtime_caps,
            MockScript::TextResult("realtime".into()),
        )));
        let reg = Arc::new(reg);

        let untargeted = Router::new(Arc::clone(&reg))
            .resolve(&translate_job(RoutingHint::default()))
            .unwrap();
        assert_eq!(untargeted, vec![ProviderId::from("default")]);

        let targeted = Router::new(reg)
            .resolve(&translate_job(RoutingHint {
                preferred_provider: Some(ProviderId::from("realtime")),
                ..RoutingHint::default()
            }))
            .unwrap();
        assert_eq!(
            targeted,
            vec![ProviderId::from("realtime"), ProviderId::from("default")]
        );
    }

    #[test]
    fn capability_filter_is_cloud_first_independent_of_registration_order() {
        let reg = registry_with(vec![
            (
                "local",
                ProviderLocation::LocalService,
                Capability::Translate,
            ),
            ("cloud", ProviderLocation::Cloud, Capability::Translate),
            ("asr", ProviderLocation::Device, Capability::Transcribe),
        ]);
        let router = Router::new(reg);
        set_mode(&router, ComputeMode::Cloud);
        let got = router
            .resolve(&translate_job(RoutingHint::default()))
            .unwrap();
        assert_eq!(
            got,
            vec![ProviderId::from("cloud"), ProviderId::from("local")]
        );
    }

    #[test]
    fn cloud_first_order_is_stable_when_registration_order_changes() {
        let first = registry_with(vec![
            (
                "local",
                ProviderLocation::LocalService,
                Capability::Translate,
            ),
            ("cloud", ProviderLocation::Cloud, Capability::Translate),
        ]);
        let second = registry_with(vec![
            ("cloud", ProviderLocation::Cloud, Capability::Translate),
            (
                "local",
                ProviderLocation::LocalService,
                Capability::Translate,
            ),
        ]);
        let job = translate_job(RoutingHint::default());
        assert_eq!(
            Router::new(first).resolve(&job),
            Router::new(second).resolve(&job)
        );
    }

    #[test]
    fn local_only_excludes_external() {
        let reg = registry_with(vec![
            (
                "local",
                ProviderLocation::LocalService,
                Capability::Translate,
            ),
            ("cloud", ProviderLocation::Cloud, Capability::Translate),
        ]);
        let routing = RoutingHint {
            local_only: true,
            ..Default::default()
        };
        let got = Router::new(reg).resolve(&translate_job(routing)).unwrap();
        assert_eq!(got, vec![ProviderId::from("local")]);
    }

    #[test]
    fn local_only_with_only_cloud_errors_distinctly() {
        let reg = registry_with(vec![(
            "cloud",
            ProviderLocation::Cloud,
            Capability::Translate,
        )]);
        let routing = RoutingHint {
            local_only: true,
            ..Default::default()
        };
        assert_eq!(
            Router::new(reg).resolve(&translate_job(routing)),
            Err(RouteError::NoLocalProvider(Capability::Translate))
        );
    }

    #[test]
    fn no_provider_for_capability() {
        let reg = registry_with(vec![(
            "asr",
            ProviderLocation::Device,
            Capability::Transcribe,
        )]);
        assert_eq!(
            Router::new(reg).resolve(&translate_job(RoutingHint::default())),
            Err(RouteError::NoProvider(Capability::Translate))
        );
    }

    fn two_sided_router() -> Router {
        let reg = ProviderRegistry::new();
        for (id, location) in [
            ("cloud", ProviderLocation::Cloud),
            ("local", ProviderLocation::LocalService),
        ] {
            reg.register(Arc::new(MockProvider::new(
                id,
                capability_set(&[Capability::Translate, Capability::Chat], location),
                MockScript::TextResult("x".into()),
            )));
        }
        Router::new(Arc::new(reg))
    }

    fn ids(router: &Router, job: &Job) -> Vec<String> {
        router
            .resolve(job)
            .unwrap()
            .iter()
            .map(|id| id.as_str().to_owned())
            .collect()
    }

    fn set_mode(router: &Router, mode: ComputeMode) {
        router.policy_handle().update(|p| p.mode = mode);
    }

    /// 同一份注册表：自动档下短的翻译先本机，长的、二次翻译与对话先云端；显式定向压过它，
    /// 严格本地与「本机」把外部候选拿掉。
    #[test]
    fn candidates_follow_each_tasks_placement() {
        use luna_core::{ChatMessage, ChatRole};
        let router = two_sided_router();
        let translate = |chars: usize, origin, routing| {
            let mut job = translate_job(routing);
            job.kind = JobKind::Translate {
                text: TextRef::Inline("字".repeat(chars)),
                source: None,
                target: Lang::from("zh"),
                instruction: None,
                template: None,
            };
            job.origin = origin;
            job
        };
        let plain = |chars, origin| translate(chars, origin, RoutingHint::default());
        // 按字符数而不是字节数：1,000 个汉字仍是短文本。
        let short = plain(1_000, JobOrigin::PopupTranslate);
        assert_eq!(ids(&router, &short), ["local", "cloud"]);
        assert_eq!(
            ids(&router, &plain(1_001, JobOrigin::PopupTranslate)),
            ["cloud", "local"]
        );
        assert_eq!(
            ids(&router, &plain(20, JobOrigin::SecondPass)),
            ["cloud", "local"]
        );
        let chat = Job::new(
            JobKind::Chat {
                messages: vec![ChatMessage::new(ChatRole::User, "hi")],
                tools: Vec::new(),
            },
            JobOrigin::Chat,
        );
        assert_eq!(ids(&router, &chat), ["cloud", "local"]);

        let pinned = translate(
            20,
            JobOrigin::PopupTranslate,
            RoutingHint {
                preferred_provider: Some(ProviderId::from("cloud")),
                ..RoutingHint::default()
            },
        );
        assert_eq!(ids(&router, &pinned), ["cloud", "local"]);
        let strict = translate(
            2_000,
            JobOrigin::PopupTranslate,
            RoutingHint {
                local_only: true,
                ..RoutingHint::default()
            },
        );
        assert_eq!(ids(&router, &strict), ["local"]);

        set_mode(&router, ComputeMode::Cloud);
        assert_eq!(ids(&router, &short), ["cloud", "local"]);
        assert!(!router.allows_local_to_cloud(&short));
        set_mode(&router, ComputeMode::Local);
        assert_eq!(ids(&router, &short), ["local"]);
        assert!(!router.allows_local_to_cloud(&short));
        // 任务表一换，同一个 Job 当场换边。
        set_mode(&router, ComputeMode::Auto);
        router
            .policy_handle()
            .update(|p| p.account.table.quick_max_chars = 999);
        assert_eq!(ids(&router, &short), ["cloud", "local"]);
    }

    /// 额度用完：有本机模型就只在本机；没有就如实说额度用完，而不是「严格本地拦下」。
    #[test]
    fn an_exhausted_quota_routes_locally_or_says_why() {
        let router = two_sided_router();
        let exhaust = |router: &Router| {
            router
                .policy_handle()
                .update(|p| p.account.text_exhausted = Some(ExhaustedReason::SpendCap))
        };
        assert!(exhaust(&router));
        assert!(!exhaust(&router), "没变就不算变");
        let job = translate_job(RoutingHint::default());
        assert_eq!(ids(&router, &job), ["local"]);

        let cloud_only = Router::new(registry_with(vec![(
            "cloud",
            ProviderLocation::Cloud,
            Capability::Translate,
        )]));
        exhaust(&cloud_only);
        assert_eq!(
            cloud_only.resolve(&job),
            Err(RouteError::QuotaExhausted {
                capability: Capability::Translate,
                reason: ExhaustedReason::SpendCap,
            })
        );
        set_mode(&cloud_only, ComputeMode::Local);
        assert_eq!(
            cloud_only.resolve(&job),
            Err(RouteError::NoLocalProvider(Capability::Translate)),
            "用户自己选了本机，额度与此无关"
        );
    }

    /// 二次翻译额度用完就等，不落到本机；只许在本机的、指定了本机模型的、用户当面点的照常做。
    #[test]
    fn second_pass_waits_for_quota_instead_of_moving_to_this_device() {
        let router = two_sided_router();
        let mut job = translate_job(RoutingHint::default());
        job.origin = JobOrigin::SecondPass;
        job.priority = luna_core::Priority::Normal;
        assert_eq!(ids(&router, &job)[0], "cloud", "没用完照常走云端");
        router
            .policy_handle()
            .update(|p| p.account.text_exhausted = Some(ExhaustedReason::Quota));
        assert!(matches!(
            router.resolve(&job),
            Err(RouteError::QuotaExhausted { .. })
        ));

        let mut on_device = job.clone();
        on_device.routing.local_only = true;
        assert_eq!(ids(&router, &on_device), ["local"]);
        let mut asked = job.clone();
        asked.priority = luna_core::Priority::Interactive;
        assert_eq!(ids(&router, &asked), ["local"]);
        router
            .registry
            .assign_slot(luna_core::ModelSlot::RealtimeLlm, Some("local".into()));
        assert_eq!(ids(&router, &job), ["local"]);
    }

    /// 任务表给二次翻译限定的本机模型装着：额度用完时交给它，平常是云端之后的第一个兜底；专用
    /// 翻译模型不接二次翻译，其余翻译照旧。
    #[test]
    fn second_pass_moves_to_the_stand_in_instead_of_waiting() {
        let reg = ProviderRegistry::new();
        for (id, location, explicit_only) in [
            ("cloud", ProviderLocation::Cloud, false),
            ("local-llm", ProviderLocation::LocalService, false),
            ("translator", ProviderLocation::LocalService, true),
            (
                crate::local_task_provider_id(ComputeTask::SecondPass).as_str(),
                ProviderLocation::LocalService,
                true,
            ),
        ] {
            let mut caps = capability_set(&[Capability::Translate], location);
            caps.explicit_only = explicit_only;
            reg.register(Arc::new(MockProvider::new(
                id,
                caps,
                MockScript::TextResult(id.into()),
            )));
        }
        let reg = Arc::new(reg);
        reg.assign_slot_scoped(
            luna_core::ModelSlot::RealtimeLlm,
            Some("translator".into()),
            true,
        );
        let router = Router::new(Arc::clone(&reg));
        let mut job = translate_job(RoutingHint::default());
        job.origin = JobOrigin::SecondPass;
        job.priority = luna_core::Priority::Normal;
        assert_eq!(
            ids(&router, &job),
            ["cloud", "local-llm-second_pass", "local-llm"]
        );
        router
            .policy_handle()
            .update(|p| p.account.text_exhausted = Some(ExhaustedReason::Quota));
        assert!(!router.waits_for_quota(&job));
        assert_eq!(ids(&router, &job), ["local-llm-second_pass", "local-llm"]);
        // 实时与弹窗翻译仍归专用翻译模型。
        assert_eq!(
            ids(&router, &translate_job(RoutingHint::default()))[0],
            "translator"
        );
        // 用户给翻译指定了模型就照用户的。
        reg.assign_slot(luna_core::ModelSlot::RealtimeLlm, Some("translator".into()));
        assert_eq!(ids(&router, &job)[0], "translator");
    }

    /// 专用翻译模型的定向（ADR-187 ⑥）：为短翻译装配的只接短翻译，显式分配的接全部翻译。
    #[test]
    fn a_scoped_slot_applies_only_to_local_first_jobs() {
        use luna_core::ModelSlot;
        let reg = ProviderRegistry::new();
        reg.register(Arc::new(MockProvider::new(
            "cloud",
            capability_set(&[Capability::Translate], ProviderLocation::Cloud),
            MockScript::TextResult("c".into()),
        )));
        let mut dedicated =
            capability_set(&[Capability::Translate], ProviderLocation::LocalService);
        dedicated.explicit_only = true;
        reg.register(Arc::new(MockProvider::new(
            "translator",
            dedicated,
            MockScript::TextResult("t".into()),
        )));
        let reg = Arc::new(reg);
        let router = Router::new(Arc::clone(&reg));
        let first = |origin| {
            let mut job = translate_job(RoutingHint::default());
            job.origin = origin;
            router.resolve(&job).unwrap()[0].as_str().to_owned()
        };

        reg.assign_slot_scoped(ModelSlot::RealtimeLlm, Some("translator".into()), true);
        assert_eq!(first(JobOrigin::PopupTranslate), "translator");
        assert_eq!(first(JobOrigin::SecondPass), "cloud");
        assert_eq!(first(JobOrigin::Recording), "cloud");

        reg.assign_slot(ModelSlot::RealtimeLlm, Some("translator".into()));
        assert_eq!(
            first(JobOrigin::SecondPass),
            "translator",
            "显式分配压过预设"
        );

        // 回落许可跟着同一份事实走：没被钉住的短翻译可以交给云端，云端优先的任务与
        // 被整槽钉在本机模型上的翻译不可以。
        let allows = |origin| {
            let mut job = translate_job(RoutingHint::default());
            job.origin = origin;
            router.allows_local_to_cloud(&job)
        };
        assert!(
            !allows(JobOrigin::PopupTranslate),
            "整槽分配 = 用户选的本机模型"
        );
        reg.assign_slot_scoped(ModelSlot::RealtimeLlm, Some("translator".into()), true);
        assert!(allows(JobOrigin::PopupTranslate));
        assert!(!allows(JobOrigin::SecondPass));
        assert!(!router.allows_local_to_cloud(&translate_job(RoutingHint {
            preferred_provider: Some(ProviderId::from("translator")),
            ..RoutingHint::default()
        })));

        set_mode(&router, ComputeMode::Cloud);
        assert_eq!(first(JobOrigin::PopupTranslate), "cloud");
        // 额度用完：实时转译也归本机，用得上那个专用翻译模型。
        router
            .policy_handle()
            .update(|p| p.account.text_exhausted = Some(ExhaustedReason::Quota));
        assert_eq!(first(JobOrigin::Recording), "translator");
    }

    /// 本机忙（ADR-193 ⑤）：有人等着的改走云端；后台任务不自己改道，调用方标明了才改；
    /// 没连云端、或被钉在本机时谈不上改道。
    #[test]
    fn a_busy_computer_sends_waited_for_tasks_to_the_cloud() {
        let both = || {
            vec![
                (
                    "local",
                    ProviderLocation::LocalService,
                    Capability::Translate,
                ),
                ("cloud", ProviderLocation::Cloud, Capability::Translate),
            ]
        };
        let router = Router::new(registry_with(both()));
        let first = |router: &Router, job: &Job| router.resolve(job).unwrap()[0].clone();
        let quick = translate_job(RoutingHint::default());
        assert_eq!(first(&router, &quick).as_str(), "local");

        let running = router.policy_handle().local_text_running();
        let moved = first(&router, &quick);
        assert_eq!(moved.as_str(), "cloud");
        assert_eq!(router.diverted(&quick, &moved), Some(RouteReason::Occupied));
        assert!(
            router.allows_local_to_cloud(&quick),
            "自己正在跑不算改了去向"
        );
        drop(running);
        assert_eq!(first(&router, &quick).as_str(), "local");

        // 来源为 VoiceClone 的短翻译是短任务：先本机；调用方标了本机正忙就先云端、本机兜底。
        let mut voice = translate_job(RoutingHint::default());
        voice.origin = JobOrigin::VoiceClone;
        assert_eq!(ids(&router, &voice), ["local", "cloud"]);
        let mut yielding = voice.clone();
        yielding.routing.reason = Some(RouteReason::Occupied);
        assert_eq!(ids(&router, &yielding), ["cloud", "local"]);
        assert_eq!(
            router.diverted(&yielding, &"cloud".into()),
            Some(RouteReason::Occupied)
        );
        let local_alone = Router::new(registry_with(both()[..1].to_vec()));
        assert_eq!(ids(&local_alone, &yielding), ["local"]);
        let exhausted = Router::new(registry_with(both()));
        exhausted
            .policy_handle()
            .update(|p| p.account.text_exhausted = Some(ExhaustedReason::Quota));
        assert_eq!(ids(&exhausted, &voice), ["local"]);
        assert_eq!(ids(&exhausted, &yielding), ["local"]);

        router.policy_handle().update(|p| {
            p.busy = Some(RouteReason::Heat);
            p.account.table.tasks.second_pass.prefer = luna_core::ComputeSide::Local;
        });
        let mut second_pass = translate_job(RoutingHint::default());
        second_pass.origin = JobOrigin::SecondPass;
        assert_eq!(first(&router, &second_pass).as_str(), "local");
        second_pass.routing.reason = Some(RouteReason::Heat);
        let moved = first(&router, &second_pass);
        assert_eq!(moved.as_str(), "cloud");
        assert_eq!(
            router.diverted(&second_pass, &moved),
            Some(RouteReason::Heat)
        );

        let pinned = translate_job(RoutingHint {
            preferred_provider: Some("local".into()),
            ..RoutingHint::default()
        });
        assert_eq!(first(&router, &pinned).as_str(), "local");
        assert_eq!(router.diverted(&pinned, &"local".into()), None);

        let offline = Router::new(registry_with(both()[..1].to_vec()));
        offline
            .policy_handle()
            .update(|p| p.busy = Some(RouteReason::Heat));
        let only = first(&offline, &quick);
        assert_eq!(offline.diverted(&quick, &only), None);
    }

    #[test]
    fn preferred_provider_bumped_to_front() {
        let reg = registry_with(vec![
            (
                "local",
                ProviderLocation::LocalService,
                Capability::Translate,
            ),
            ("cloud", ProviderLocation::Cloud, Capability::Translate),
        ]);
        let routing = RoutingHint {
            preferred_provider: Some(ProviderId::from("cloud")),
            ..Default::default()
        };
        let got = Router::new(reg).resolve(&translate_job(routing)).unwrap();
        assert_eq!(
            got,
            vec![ProviderId::from("cloud"), ProviderId::from("local")]
        );
    }

    /// 嵌入钉了谁就只问谁（ADR-198 ④）：另一方算出来的是另一个向量空间，混进来不报错，只是搜不准。
    #[test]
    fn a_pinned_embedding_never_falls_back_to_another_provider() {
        let reg = registry_with(vec![
            ("local", ProviderLocation::LocalService, Capability::Embed),
            ("cloud", ProviderLocation::Cloud, Capability::Embed),
        ]);
        let router = Router::new(Arc::clone(&reg));
        let mut job = Job::new(
            JobKind::Embed {
                purpose: luna_core::EmbeddingPurpose::Query,
                texts: vec!["问".into()],
            },
            JobOrigin::Embed,
        );
        for pinned in ["local", "cloud"] {
            job.routing.preferred_provider = Some(pinned.into());
            assert_eq!(ids(&router, &job), [pinned]);
        }
        job.routing.local_only = true;
        assert!(matches!(
            router.resolve(&job),
            Err(RouteError::NoLocalProvider(_))
        ));
        job.routing = RoutingHint {
            preferred_provider: Some("local".into()),
            ..Default::default()
        };
        reg.remove(&"local".into());
        assert!(matches!(
            router.resolve(&job),
            Err(RouteError::NoProvider(_))
        ));
        // 没钉的（命令行、评测）照旧。
        job.routing = RoutingHint::default();
        assert_eq!(ids(&router, &job), ["cloud"]);
    }
}
