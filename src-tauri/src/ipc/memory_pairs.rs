//! 记忆条目的重复与冲突（ADR-185 ⑩ D4，TDD-06 §3.10.5）：后台一轮 = 嵌入生效条目 → 同节候选对 →
//! 本机模型逐对判同义 / 矛盾 / 无关 → 记进派生表 `memory_pairs`。体检按它出卡，用户在卡上合并或
//! 忘掉一条；本模块不写记忆页。
//!
//! - 时机：每分钟看一眼生效条目（节 + 正文）的签名；变了、且已稳定一分钟（去抖）、接着电源、记忆
//!   总开关开着，才排一轮。一轮跑过（不论成败）就等下一次变化或重启，不重试风暴；判过的对按两条
//!   指纹记下，不再判。
//! - 只用本机：嵌入与判定都 `local_only`，本机没有模型就失败、等下一次，不上云。嵌入模型的 profile
//!   没标定过阈值（只有 bge-m3 标定过）时整轮跳过。
//! - 日志只记动作、码与条数；条目正文不进日志。

use super::*;
use luna_core::{
    Job, JobEvent, JobKind, JobOrigin, Priority, ResultPayload, SummaryStyle, TextRef,
};
use luna_vault::memory::{self, MemoryRow, MemorySection, PairVerdict};

/// 多久看一眼条目签名；签名要连续两眼相同才算稳定。
const TICK: std::time::Duration = std::time::Duration::from_secs(60);
/// 判定的输出预算：闸的是含思维链的 `tokens_out`，与体检判定同一下限与理由（ADR-089 ④）。
const COMPARE_OUTPUT_TOKENS: u32 = 2_048;
const _: () = assert!(COMPARE_OUTPUT_TOKENS >= 1_024);
/// 连续几对判不出来就结束这一轮（本机模型多半没跑起来）。
const HALT_AFTER_UNPARSED: u32 = 3;

/// 这一眼要不要排一轮：签名稳定、这个签名还没跑过、记忆开着、接着电源。
fn should_run(stable: bool, already_ran: bool, memory_enabled: bool, on_power: bool) -> bool {
    stable && !already_ran && memory_enabled && on_power
}

/// 生效条目的签名（库代际 + 各条的节与正文）；没开库为 `None`。
fn live_signature(state: &AppState) -> Option<u64> {
    use std::hash::{Hash as _, Hasher as _};
    let rows = {
        let guard = state.vault.lock().ok()?;
        guard.as_ref()?.memory_items().ok()?
    };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    state.vault_generation().hash(&mut hasher);
    for row in rows
        .iter()
        .filter(|row| row.section != MemorySection::History)
    {
        row.section.key().hash(&mut hasher);
        row.text.hash(&mut hasher);
    }
    Some(hasher.finish())
}

/// 应用装配时起一次，随进程常驻。
pub(crate) fn start_memory_pair_watch(app: tauri::AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut seen = None;
        let mut ran = None;
        loop {
            tokio::time::sleep(TICK).await;
            let state = app.state::<AppState>();
            let signature = live_signature(&state);
            let stable = signature.is_some() && signature == seen;
            seen = signature;
            let memory_enabled = state
                .settings_snapshot()
                .get_bool("memory.enabled")
                .unwrap_or(true);
            if should_run(
                stable,
                ran == signature,
                memory_enabled,
                crate::platform::on_external_power(),
            ) {
                ran = signature;
                run_round(&app, &state).await;
            }
        }
    });
}

/// 一轮：至多 [`memory::MEMORY_PAIRS_PER_ROUND`] 对，余弦高的先判。
async fn run_round(app: &tauri::AppHandle, state: &AppState) {
    let generation = state.vault_generation();
    let (rows, judged, spaces) = {
        let Ok(guard) = state.vault.lock() else {
            return;
        };
        let Some(vault) = guard.as_ref() else { return };
        let (Ok(rows), Ok(pairs), Ok(spaces)) =
            (vault.memory_items(), vault.memory_pairs(), vault.spaces())
        else {
            return;
        };
        let rows: Vec<MemoryRow> = rows
            .into_iter()
            .filter(|row| row.section != MemorySection::History)
            .collect();
        (rows, pairs.into_keys().collect(), spaces)
    };
    if rows.len() < 2 {
        return;
    }
    let texts = rows.iter().map(|row| row.text.clone()).collect();
    let Some((threshold, vectors)) = super::embed::memory_item_vectors(state, texts).await else {
        eprintln!("[memory] pairs result=skipped code=no-local-embedding");
        return;
    };
    let candidates = memory::pair_candidates(
        &spaces,
        &rows,
        &vectors,
        &judged,
        threshold,
        memory::MEMORY_PAIRS_PER_ROUND,
    );
    let zh = super::knowledge::is_zh(app);
    let (mut same, mut conflict, mut unrelated) = (0, 0, 0);
    // `streak` 只数连续认不出的（到 3 就停），`unreadable` 数这一轮一共认不出的。
    let (mut streak, mut unreadable, mut code) = (0, 0, "done");
    for (i, j) in &candidates {
        if !state.still_current_vault(generation) {
            code = "vault-switched";
            break;
        }
        match judge_pair(state, &rows[*i].text, &rows[*j].text, zh).await {
            Ok(Some(verdict)) => {
                streak = 0;
                same += usize::from(verdict == PairVerdict::Same);
                conflict += usize::from(verdict == PairVerdict::Conflict);
                unrelated += usize::from(verdict == PairVerdict::Unrelated);
                let fingerprint =
                    |row: &MemoryRow| memory::pair_fingerprint(row.section, &row.text);
                if state.still_current_vault(generation) {
                    if let Ok(guard) = state.vault.lock() {
                        if let Some(vault) = guard.as_ref() {
                            let _ = vault.record_memory_pair(
                                &fingerprint(&rows[*i]),
                                &fingerprint(&rows[*j]),
                                verdict,
                            );
                        }
                    }
                }
            }
            Ok(None) => {
                streak += 1;
                unreadable += 1;
                if streak >= HALT_AFTER_UNPARSED {
                    code = "unparsed";
                    break;
                }
            }
            Err(failure) => {
                code = failure;
                break;
            }
        }
    }
    let count = candidates.len();
    eprintln!("[memory] pairs result={code} candidates={count} same={same} conflict={conflict} unrelated={unrelated} unreadable={unreadable}");
}

/// 本机模型判一对；`Ok(None)` = 答了但认不出判定词，`Err` = 这一轮该停（本机模型不可用等）。
async fn judge_pair(
    state: &AppState,
    a: &str,
    b: &str,
    zh: bool,
) -> Result<Option<PairVerdict>, &'static str> {
    let mut job = Job::new(
        JobKind::Summarize {
            text: TextRef::Inline(format!("1. {a}\n2. {b}")),
            style: SummaryStyle::Faithful,
            instruction: Some(luna_core::prompt::registry().instruction_for_locale(
                luna_core::PromptScope::Knowledge,
                "memory_compare",
                if zh { Some("zh-CN") } else { None },
                &[],
            )),
        },
        JobOrigin::Checkup,
    );
    job.priority = Priority::Background;
    job.routing.local_only = true;
    job.options.output_budget = Some(COMPARE_OUTPUT_TOKENS);
    let mut handle = state.queue.submit(job);
    while let Some(event) = handle.recv().await {
        match event {
            JobEvent::Finished(result) => {
                let text = match result.payload {
                    ResultPayload::Text(text) => text,
                    ResultPayload::Chat(message) => message.content,
                    ResultPayload::Segments(_) | ResultPayload::Embeddings(_) => String::new(),
                };
                return Ok(parse_pair_verdict(&text));
            }
            JobEvent::Failed(err) => return Err(err.code()),
            JobEvent::Cancelled => return Err("cancelled"),
            _ => {}
        }
    }
    Err("no-result")
}

fn parse_pair_verdict(raw: &str) -> Option<PairVerdict> {
    super::checkup::parse_keyword(
        raw,
        &[
            ("SAME", PairVerdict::Same),
            ("CONFLICT", PairVerdict::Conflict),
            ("UNRELATED", PairVerdict::Unrelated),
        ],
    )
    .map(|(verdict, _)| verdict)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_round_waits_for_a_stable_change_on_power_with_memory_on() {
        assert!(should_run(true, false, true, true));
        assert!(!should_run(false, false, true, true), "刚变的还没稳定");
        assert!(!should_run(true, true, true, true), "这个签名跑过了");
        assert!(!should_run(true, false, false, true), "记忆总开关关着");
        assert!(!should_run(true, false, true, false), "用电池供电");
        assert!(crate::platform::is_external_power(None), "读不到电源算接着");
        assert!(crate::platform::is_external_power(Some((false, 10))));
        assert!(!crate::platform::is_external_power(Some((true, 90))));
    }

    /// 日志只记动作、码与条数（ADR-185 ⑩，同 `memory_write` 的守护）：条目正文绝不进日志。
    #[test]
    fn logs_carry_only_codes_and_counts() {
        let source = include_str!("memory_pairs.rs");
        let body = source.split("#[cfg(test)]").next().unwrap();
        let logs: Vec<&str> = body.lines().filter(|l| l.contains("eprintln!(")).collect();
        assert_eq!(logs.len(), 2);
        for line in logs {
            let format = line.split('"').nth(1).unwrap();
            assert!(format.starts_with("[memory] pairs "), "{line}");
            for hole in format.split('{').skip(1) {
                let name = hole.split('}').next().unwrap();
                assert!(
                    [
                        "code",
                        "count",
                        "same",
                        "conflict",
                        "unrelated",
                        "unreadable"
                    ]
                    .contains(&name),
                    "{line}"
                );
            }
            assert!(line.trim_end().ends_with("\");"), "不带位置参数：{line}");
        }
    }

    #[test]
    fn the_verdict_is_one_unambiguous_word() {
        assert_eq!(parse_pair_verdict("SAME"), Some(PairVerdict::Same));
        assert_eq!(
            parse_pair_verdict("<think>两条说的不是一回事</think>\nConflict\n地点不同"),
            Some(PairVerdict::Conflict)
        );
        assert_eq!(
            parse_pair_verdict("unrelated"),
            Some(PairVerdict::Unrelated)
        );
        assert_eq!(
            parse_pair_verdict("SAME / CONFLICT / UNRELATED"),
            None,
            "复述选项不是判定"
        );
        assert_eq!(parse_pair_verdict("我觉得差不多"), None);
    }
}
