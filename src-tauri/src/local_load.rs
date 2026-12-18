//! 这台电脑忙不忙（ADR-193 ⑤）：过热、电量低时，先去本机的任务改走云端，后台任务先等着。
//!
//! 「本机已有一件没做完」不在这里：它随每件任务起落，由队列现数
//! （`ComputePolicyHandle::local_text_running`）。

use luna_core::RouteReason;
use std::time::{Duration, Instant};
use tauri::{AppHandle, Manager};

/// 多久看一次。
const SAMPLE_EVERY: Duration = Duration::from_secs(15);
/// 连续不忙这么久才算缓过来，免得在门槛上来回换边。
const CALM_AFTER: Duration = Duration::from_secs(60);

/// 忙立刻算数，不忙要连续满 [`CALM_AFTER`]。
#[derive(Debug, Default)]
struct LoadGate {
    busy: Option<RouteReason>,
    calm_since: Option<Instant>,
}

impl LoadGate {
    fn observe(&mut self, now: Instant, seen: Option<RouteReason>) -> Option<RouteReason> {
        if seen.is_some() {
            self.busy = seen;
            self.calm_since = None;
        } else if self.busy.is_some() {
            let since = *self.calm_since.get_or_insert(now);
            if now.duration_since(since) >= CALM_AFTER {
                *self = Self::default();
            }
        }
        self.busy
    }
}

/// 起采样（应用装配时调一次）。
pub(crate) fn start(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        let mut gate = LoadGate::default();
        loop {
            let busy = gate.observe(Instant::now(), crate::platform::strain());
            let policy = app
                .state::<crate::ipc::AppState>()
                .queue_handle()
                .compute_policy();
            if policy.update(|policy| policy.busy = busy) {
                eprintln!(
                    "[compute] 本机负载：{}",
                    busy.map_or("normal", RouteReason::as_str)
                );
                // 对话换了边，上下文窗也跟着换。
                crate::ipc::chat::spawn_chat_context_window_refresh(&app);
                crate::ipc::emit_compute_status_changed(&app);
            }
            tokio::time::sleep(SAMPLE_EVERY).await;
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn busy_counts_at_once_and_calm_needs_a_full_minute() {
        let start = Instant::now();
        let at = |secs| start + Duration::from_secs(secs);
        let mut gate = LoadGate::default();
        assert_eq!(gate.observe(at(0), None), None);
        let hot = Some(RouteReason::Heat);
        assert_eq!(gate.observe(at(15), hot), hot);
        assert_eq!(gate.observe(at(30), None), hot);
        assert_eq!(gate.observe(at(75), hot), hot, "又热了，重新计时");
        assert_eq!(gate.observe(at(90), None), hot);
        assert_eq!(gate.observe(at(149), None), hot);
        assert_eq!(gate.observe(at(150), None), None);
    }
}
