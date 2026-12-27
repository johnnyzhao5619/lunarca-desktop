//! 知识库自己跟上改动（TDD-06 §3.9.3）：不管改动从哪条路来（同步、拖入、还原、创作页面、别的应用），
//! 当前库静下来一阵就核对一次全库，缺的向量与没打成的标签由扫描收尾处补上；没有改动也每小时核对
//! 一次，接住算失败的与监听没报的（访达里改文件夹名）。核对什么都没发现就什么都不写，不会自己
//! 再引来下一次。

use super::vaults;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// 多久看一眼该不该核对。
const TICK: Duration = Duration::from_secs(60);
/// 没有改动时多久核对一次。
const RECHECK: Duration = Duration::from_secs(3600);
/// 超过这么多篇算大活：用电池时等接上电源再做，做完才发通知。
pub(crate) const LARGE: usize = 20;

/// 当前库最近一次改动的时刻；核对过后清掉。
static CHANGED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// 当前库里有改动：所有改动都经过 [`super::emit_vault_changes`]，只在那里调。
pub(crate) fn note_change() {
    if let Ok(mut at) = CHANGED_AT.lock() {
        *at = Some(Instant::now());
    }
}

/// 这一眼要不要核对：改动已静下来、离上次够久，或刚接上电源（可能有等着的大活）。
fn due(quiet_for: Option<Duration>, since_last: Duration, plugged_in: bool) -> bool {
    quiet_for.is_some_and(|quiet| quiet >= super::quiet::QUIET)
        || since_last >= RECHECK
        || plugged_in
}

/// 要补这么多篇，此刻该不该等接上电源。
pub(crate) fn waits_for_power(count: usize) -> bool {
    holds_for_power(count, crate::platform::on_external_power())
}

fn holds_for_power(count: usize, on_power: bool) -> bool {
    count > LARGE && !on_power
}

/// 核对开始之后又有改动的，要留给下一次。
fn clear_change(seen: Option<Instant>) {
    if let Ok(mut at) = CHANGED_AT.lock() {
        if *at == seen {
            *at = None;
        }
    }
}

/// 应用装配时起一次，随进程常驻。开库那一次由开库扫描自己做。
pub(crate) fn start_upkeep_watch(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut last = Instant::now();
        let mut on_power = crate::platform::on_external_power();
        loop {
            tokio::time::sleep(TICK).await;
            // 过热或电量低：什么都不记，等好了再看这一眼。
            if crate::platform::strain().is_some() {
                continue;
            }
            let had_power = std::mem::replace(&mut on_power, crate::platform::on_external_power());
            let changed = CHANGED_AT.lock().ok().and_then(|at| *at);
            let quiet_for = changed.map(|at| at.elapsed());
            if due(quiet_for, last.elapsed(), on_power && !had_power) && vaults::sweep_vault(&app) {
                last = Instant::now();
                clear_change(changed);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_check_waits_for_quiet_and_never_goes_an_hour_without_one() {
        let quiet = crate::ipc::quiet::QUIET;
        let second = Duration::from_secs(1);
        assert!(
            !due(None, RECHECK - second, false),
            "没有改动，也没到一小时"
        );
        assert!(!due(Some(quiet - second), quiet, false), "还在改");
        assert!(due(Some(quiet), quiet, false), "静下来了");
        assert!(due(None, RECHECK, false), "没有改动也每小时一次");
        assert!(
            due(Some(second), RECHECK, false),
            "一直在改也不能一直不核对"
        );
        assert!(due(None, second, true), "刚接上电源");
    }

    #[test]
    fn only_large_batches_wait_for_power() {
        assert!(!holds_for_power(LARGE, false));
        assert!(holds_for_power(LARGE + 1, false));
        assert!(!holds_for_power(LARGE + 1, true));
    }

    /// 核对期间又来的改动不能被这一次清掉，否则要再等一小时。
    #[test]
    fn a_change_during_the_check_is_kept_for_the_next_one() {
        note_change();
        let seen = *CHANGED_AT.lock().unwrap();
        assert!(seen.is_some());
        std::thread::sleep(Duration::from_millis(2));
        note_change();
        clear_change(seen);
        let later = *CHANGED_AT.lock().unwrap();
        assert!(later.is_some() && later != seen);
        clear_change(later);
        assert!(CHANGED_AT.lock().unwrap().is_none());
    }

    /// 所有改动都从这一个边界过，核对随进程常驻，且过热 / 电量低时先不做。
    #[test]
    fn every_vault_change_reaches_the_resident_check() {
        let boundary = crate::ipc::source_without_tests(include_str!("mod.rs"))
            .split("\nfn emit_vault_changes_in_scope(")
            .nth(1)
            .and_then(|rest| rest.split("\n}\n").next())
            .expect("找得到改动边界")
            .to_owned();
        let secondary = boundary.find("if !active {").expect("副库在这里止步");
        assert!(
            boundary.find("upkeep::note_change()").expect("标记改动") > secondary,
            "副库的改动不该引来主库的核对"
        );
        assert!(
            crate::ipc::source_without_tests(include_str!("../lib.rs"))
                .contains("ipc::start_upkeep_watch(app.handle().clone())"),
            "没有随应用起"
        );
        let watch = crate::ipc::source_without_tests(include_str!("upkeep.rs"));
        let strain = watch.find("platform::strain()").expect("过热 / 电量低先等");
        assert!(
            strain
                < watch
                    .find("vaults::sweep_vault(")
                    .expect("复用现成的增量扫描")
        );
    }
}
