//! 会议分身状态机的夹具：每条对应 TDD-18 §6.8 / PRD-22 的一条时序约束。

use super::*;
use luna_audio::PlayedPrefix;

const MS: Duration = Duration::from_millis(1);

fn voice() -> VoiceRef {
    VoiceRef {
        id: "v1".into(),
        label: "我".into(),
        supports_speed: true,
    }
}

fn draft(seq: u64, id: &str, text: &str) -> TwinDraftDto {
    TwinDraftDto {
        seq,
        draft_id: id.into(),
        turn_id: format!("t{seq}"),
        sender: "Claude".into(),
        text: text.into(),
        sources: vec![DraftSourceDto {
            label: "周报".into(),
            date: "2026-12-01".into(),
        }],
        remaining_ttl_ms: 60_000,
    }
}

/// 开好场、订阅连上、Speak 会话就绪、标识备好。
fn live(t: Instant) -> TwinMachine {
    let mut m = TwinMachine::new();
    m.handle(
        Input::Opened {
            session_id: "s1".into(),
            epoch: 1,
            lease_until: t + Duration::from_secs(60),
        },
        t,
    );
    m.handle(
        Input::Snapshot {
            epoch: 1,
            drafts: vec![],
        },
        t,
    );
    m.handle(
        Input::LaneOpened {
            voice: voice(),
            speed: SpeakSpeed::DEFAULT,
            epoch: 1,
        },
        t,
    );
    m.handle(
        Input::Lane {
            epoch: 1,
            event: SpeechEvent::State(SpeakSessionState::Ready),
        },
        t,
    );
    feed_ids(&mut m, t, 1);
    m
}

fn feed_ids(m: &mut TwinMachine, t: Instant, n: u32) -> Vec<Effect> {
    m.handle(
        Input::Ids {
            action_id: format!("a{n}"),
            utterance_id: format!("u{n}"),
        },
        t,
    )
}

fn speak(m: &mut TwinMachine, t: Instant) -> Vec<Effect> {
    m.handle(
        Input::Speak {
            action_id: "am".into(),
            utterance_id: "um".into(),
        },
        t,
    )
}

fn spoken_texts(effects: &[Effect]) -> Vec<String> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Send(SpeechCommand::Speak { text, .. }) => Some(text.clone()),
            _ => None,
        })
        .collect()
}

fn receipts(effects: &[Effect]) -> Vec<&Receipt> {
    effects
        .iter()
        .filter_map(|e| match e {
            Effect::Receipt(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn generation_of(effects: &[Effect]) -> u64 {
    effects
        .iter()
        .find_map(|e| match e {
            Effect::Arbitrate { generation } => Some(*generation),
            _ => None,
        })
        .expect("开了一句")
}

fn audible(generation: u64, at: Instant) -> Input {
    Input::Playback(PlaybackEvent::Audible { generation, at })
}

fn finished(generation: u64, at: Instant) -> Input {
    Input::Playback(PlaybackEvent::Finished {
        generation,
        at,
        played: PlayedPrefix {
            pcm: vec![7; 24],
            started_at: None,
        },
    })
}

fn stopped(generation: u64, samples: usize) -> Input {
    Input::Playback(PlaybackEvent::Stopped {
        generation,
        played: PlayedPrefix {
            pcm: vec![7; samples],
            started_at: None,
        },
    })
}

/// 切自动并取到水位。
fn go_auto(m: &mut TwinMachine, t: Instant, watermark: u64) -> Vec<Effect> {
    let arm = m.handle(Input::SetAuto(true), t);
    assert_eq!(
        arm,
        vec![Effect::FetchWatermark {
            session_id: "s1".into(),
            epoch: 1
        }]
    );
    assert_eq!(m.mode(), TwinMode::Arming, "取到水位才算自动开启");
    m.handle(
        Input::Watermark {
            epoch: 1,
            watermark,
        },
        t,
    )
}

#[test]
fn semi_auto_never_speaks_without_a_click_and_says_the_edited_text() {
    let t = Instant::now();
    let mut m = live(t);
    let effects = m.handle(Input::Draft(draft(1, "d1", "原稿")), t);
    assert!(effects.is_empty(), "收到不等于同意播放");
    let view = m.view(t);
    assert_eq!(view.drafts.len(), 1);
    assert_eq!(view.drafts[0].state, DraftState::Received);
    assert_eq!(view.drafts[0].sources[0].date, "2026-12-01");
    assert_eq!(view.drafts[0].expires_in_ms, Some(60_000));

    m.handle(Input::Select { draft_id: None }, t);
    m.handle(
        Input::Edit {
            text: "改过的稿".into(),
        },
        t,
    );
    let start = speak(&mut m, t);
    assert_eq!(
        spoken_texts(&start),
        vec!["改过的稿".to_owned()],
        "说出的是编辑后的最终文字"
    );
    let generation = generation_of(&start);
    assert_eq!(m.view(t).current.unwrap().state, DraftState::Speaking);

    let heard = m.handle(audible(generation, t + 400 * MS), t + 400 * MS);
    let started = receipts(&heard);
    assert_eq!(started.len(), 1);
    assert_eq!(started[0].kind, ReceiptTypeDto::SpeechStarted);
    assert_eq!(started[0].utterance_no, Some(1));
    assert_eq!(started[0].text.as_deref(), Some("改过的稿"));
    assert_eq!(started[0].at, t + 400 * MS, "按设备实际出声时刻");

    let end = m.handle(finished(generation, t + 2_500 * MS), t + 2_600 * MS);
    let done = receipts(&end);
    assert_eq!(done[0].kind, ReceiptTypeDto::SpeechFinished);
    assert_eq!(done[0].at, t + 2_500 * MS);
    assert!(end.contains(&Effect::VoicingEnded { generation }));
    assert!(end.iter().any(
        |e| matches!(e, Effect::Synthesized(take) if take.complete && take.text == "改过的稿")
    ));
    let view = m.view(t);
    assert!(m.slot_free(), "说完当前槽回到空白本地稿");
    assert_eq!(view.last.unwrap().state, DraftState::Spoken);
}

#[test]
fn invalid_drafts_are_only_counted() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "一")), t);
    m.handle(Input::Draft(draft(2, "d1", "重复")), t);
    m.handle(
        Input::Draft(TwinDraftDto {
            remaining_ttl_ms: 0,
            ..draft(3, "d3", "过期")
        }),
        t,
    );
    m.handle(Input::Draft(draft(4, "d4", "   ")), t);
    let view = m.view(t);
    assert_eq!(view.drafts.len(), 1);
    assert_eq!(view.ignored, 3);
    assert!(!format!("{view:?}").contains("重复"), "无效正文不保留");

    // 没有本场时到达的一律无效。
    let mut idle = TwinMachine::new();
    idle.handle(Input::Draft(draft(1, "x", "一")), t);
    assert_eq!(idle.view(t).ignored, 1);
    assert!(idle.view(t).drafts.is_empty());
}

#[test]
fn a_new_draft_never_replaces_the_current_one() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "一")), t);
    m.handle(
        Input::Select {
            draft_id: Some("d1".into()),
        },
        t,
    );
    m.handle(Input::Draft(draft(2, "d2", "二")), t);
    m.handle(
        Input::Select {
            draft_id: Some("d2".into()),
        },
        t,
    );
    let view = m.view(t);
    assert_eq!(view.current.unwrap().draft_id, "d1");
    assert_eq!(view.drafts[0].draft_id, "d2");

    m.handle(Input::Discard, t);
    let view = m.view(t);
    assert!(m.slot_free(), "舍弃后当前槽回到空白本地稿");
    assert_eq!(view.last.unwrap().state, DraftState::Discarded);
}

#[test]
fn auto_only_takes_live_drafts_after_the_watermark_in_arrival_order() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "old", "切换前积压")), t);
    m.handle(Input::SetAuto(true), t);
    // 取水位期间到达的先缓冲：seq 2 已在水位内（服务端早已收下），seq 3 在水位之后。
    m.handle(Input::Draft(draft(2, "inflight", "水位内")), t);
    m.handle(Input::Draft(draft(3, "fresh", "水位后")), t);
    let effects = m.handle(
        Input::Watermark {
            epoch: 1,
            watermark: 2,
        },
        t,
    );
    assert_eq!(m.mode(), TwinMode::Auto);
    assert_eq!(spoken_texts(&effects), vec!["水位后".to_owned()]);
    let first = generation_of(&effects);

    // 一句说完才说下一句，不重叠。
    let next = m.handle(Input::Draft(draft(4, "later", "再下一句")), t);
    assert!(spoken_texts(&next).is_empty());
    assert!(m
        .view(t)
        .drafts
        .iter()
        .any(|d| d.draft_id == "later" && d.queued));
    m.handle(audible(first, t + 300 * MS), t + 300 * MS);
    let end = m.handle(finished(first, t + MS * 1_500), t + 1_500 * MS);
    assert!(spoken_texts(&end).is_empty(), "缺一对新标识时等编排层补足");
    let resumed = feed_ids(&mut m, t + 1_500 * MS, 2);
    assert_eq!(spoken_texts(&resumed), vec!["再下一句".to_owned()]);

    // 切换前积压与水位内的旧稿留在新稿里，不自动说。
    let left: Vec<_> = m
        .view(t)
        .drafts
        .iter()
        .map(|d| d.draft_id.clone())
        .collect();
    assert_eq!(left, vec!["old".to_owned(), "inflight".to_owned()]);
}

#[test]
fn a_reconnect_snapshot_only_returns_drafts_to_the_list() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    m.handle(Input::Disconnected, t);
    assert_eq!(m.mode(), TwinMode::SemiAuto, "断网退回半自动");
    assert_eq!(m.view(t).notice, Some(TwinNotice::NetworkLost));
    let effects = m.handle(
        Input::Snapshot {
            epoch: 1,
            drafts: vec![draft(5, "snap", "快照里的")],
        },
        t,
    );
    assert!(spoken_texts(&effects).is_empty());
    go_auto(&mut m, t, 5);
    assert!(!m.view(t).drafts[0].queued, "快照回填的永不进自动队列");
}

#[test]
fn an_editing_current_draft_holds_the_auto_queue() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "在改")), t);
    m.handle(Input::Select { draft_id: None }, t);
    go_auto(&mut m, t, 1);
    let arrived = m.handle(Input::Draft(draft(2, "d2", "排队")), t);
    assert!(spoken_texts(&arrived).is_empty(), "编辑中的当前稿保持原位");
    let after = m.handle(Input::Discard, t);
    assert_eq!(spoken_texts(&after), vec!["排队".to_owned()]);
}

#[test]
fn stop_returns_the_queue_to_new_drafts_but_keeps_auto() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    let first = m.handle(Input::Draft(draft(1, "d1", "一")), t);
    let generation = generation_of(&first);
    m.handle(audible(generation, t + 200 * MS), t + 200 * MS);
    m.handle(Input::Draft(draft(2, "d2", "二")), t);

    let stop = m.handle(Input::Stop, t + 300 * MS);
    assert_eq!(stop[0], Effect::SilenceNow { generation }, "先本机静音");
    assert!(
        matches!(stop[1], Effect::Send(SpeechCommand::Cancel { .. })),
        "再发网络取消"
    );
    assert_eq!(m.mode(), TwinMode::Auto);
    feed_ids(&mut m, t, 2);
    let isolated = m.handle(stopped(generation, 12), t + 320 * MS);
    let cancel = receipts(&isolated);
    assert_eq!(cancel[0].kind, ReceiptTypeDto::SpeechCancelled);
    assert_eq!(cancel[0].cancel_reason, Some(CancelReasonDto::User));
    assert_eq!(
        cancel[0].text.as_deref(),
        Some("一"),
        "出声后取消带最终文字"
    );
    assert!(isolated
        .iter()
        .any(|e| matches!(e, Effect::Synthesized(take) if !take.complete)));
    assert!(spoken_texts(&isolated).is_empty(), "排队的退回新稿");
    assert!(!m.view(t).drafts[0].queued);

    // 之后到达的照常自动说出。
    let later = m.handle(Input::Draft(draft(3, "d3", "三")), t + 400 * MS);
    assert_eq!(spoken_texts(&later), vec!["三".to_owned()]);
}

#[test]
fn back_to_semi_auto_also_stops() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    let first = m.handle(Input::Draft(draft(1, "d1", "一")), t);
    let effects = m.handle(Input::SetAuto(false), t);
    assert_eq!(
        effects[0],
        Effect::SilenceNow {
            generation: generation_of(&first)
        }
    );
    assert_eq!(m.mode(), TwinMode::SemiAuto);
}

#[test]
fn locking_silences_and_falls_back_to_semi_auto() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    let first = m.handle(Input::Draft(draft(1, "d1", "一")), t);
    let generation = generation_of(&first);
    let lock = m.handle(Input::Locked, t + 100 * MS);
    assert_eq!(lock[0], Effect::SilenceNow { generation });
    assert_eq!(m.mode(), TwinMode::SemiAuto);
    let end = m.handle(stopped(generation, 0), t + 120 * MS);
    let cancel = receipts(&end);
    assert_eq!(cancel[0].cancel_reason, Some(CancelReasonDto::Locked));
    assert_eq!(cancel[0].text, None, "未出声即取消只带稿 ID、原因与时刻");
    assert!(
        !end.iter().any(|e| matches!(e, Effect::Synthesized(_))),
        "一个样本也没播出的不存"
    );
    assert_eq!(m.view(t).notice, Some(TwinNotice::Locked));

    // 恢复后不补播：之后到达的稿只进新稿列表。
    let after = m.handle(Input::Draft(draft(2, "d2", "二")), t);
    assert!(spoken_texts(&after).is_empty());
}

#[test]
fn two_seconds_without_sound_cancels_as_late() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "一")), t);
    m.handle(Input::Select { draft_id: None }, t);
    let start = speak(&mut m, t);
    let generation = generation_of(&start);
    assert!(m.handle(Input::Tick, t + 1_999 * MS).is_empty());
    let late = m.handle(Input::Tick, t + 2_000 * MS);
    assert_eq!(late[0], Effect::SilenceNow { generation });
    assert_eq!(m.view(t).notice, Some(TwinNotice::Late));
    // 晚帧丢弃。
    let tardy = m.handle(
        Input::Lane {
            epoch: 1,
            event: SpeechEvent::Audio {
                utterance_id: "um".into(),
                pcm: vec![1, 0],
            },
        },
        t + 2_100 * MS,
    );
    assert!(tardy.is_empty());
    let end = m.handle(stopped(generation, 0), t + 2_100 * MS);
    assert_eq!(receipts(&end)[0].cancel_reason, Some(CancelReasonDto::Late));
    assert_eq!(m.view(t).last.unwrap().state, DraftState::Failed);
}

#[test]
fn queued_drafts_that_expire_are_skipped_and_unqueued_ones_fade_out() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    let first = m.handle(Input::Draft(draft(1, "d1", "一")), t);
    let generation = generation_of(&first);
    m.handle(
        Input::Draft(TwinDraftDto {
            remaining_ttl_ms: 1_000,
            ..draft(2, "d2", "排队会过期")
        }),
        t,
    );
    m.handle(
        Input::Snapshot {
            epoch: 1,
            drafts: vec![TwinDraftDto {
                remaining_ttl_ms: 1_000,
                ..draft(9, "d9", "没排队")
            }],
        },
        t,
    );
    m.handle(audible(generation, t + 100 * MS), t + 100 * MS);
    let tick = m.handle(Input::Tick, t + 1_000 * MS);
    let skipped = receipts(&tick);
    assert_eq!(skipped.len(), 1);
    assert_eq!(skipped[0].kind, ReceiptTypeDto::DraftSkipped);
    assert_eq!(skipped[0].skip_reason, Some(SkipReasonDto::Expired));
    assert_eq!(skipped[0].text, None);
    let states: Vec<_> = m.view(t).drafts.iter().map(|d| d.state).collect();
    assert_eq!(states, vec![DraftState::Skipped, DraftState::Expired]);
    m.handle(Input::Tick, t + 1_000 * MS + ENDED_LINGER);
    assert!(m.view(t).drafts.is_empty(), "淡出后移除");
}

#[test]
fn system_tts_pauses_the_auto_queue_and_preempts_with_its_own_reason() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    m.handle(Input::SystemTts { playing: true }, t);
    let held = m.handle(Input::Draft(draft(1, "d1", "一")), t);
    assert!(spoken_texts(&held).is_empty(), "朗读在播时暂停出队");
    assert!(m.view(t).tts_paused);
    let resumed = m.handle(Input::SystemTts { playing: false }, t);
    let generation = generation_of(&resumed);

    let preempted = m.handle(
        Input::Preempted {
            generation,
            by_tts: true,
        },
        t,
    );
    assert!(matches!(
        preempted[0],
        Effect::Send(SpeechCommand::Cancel { .. })
    ));
    let end = m.handle(stopped(generation, 0), t);
    assert_eq!(
        receipts(&end)[0].cancel_reason,
        Some(CancelReasonDto::TtsPreempted)
    );
    assert_eq!(m.mode(), TwinMode::Auto, "抢占不退出自动");
}

#[test]
fn a_lapsed_lease_silences_and_blocks_speaking_until_renewed() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    let first = m.handle(Input::Draft(draft(1, "d1", "一")), t);
    let lapse = m.handle(Input::Tick, t + Duration::from_secs(60));
    assert_eq!(
        lapse[0],
        Effect::SilenceNow {
            generation: generation_of(&first)
        }
    );
    assert_eq!(m.mode(), TwinMode::SemiAuto);
    assert_eq!(m.view(t).notice, Some(TwinNotice::LeaseLost));
    assert!(
        m.handle(Input::SetAuto(true), t).is_empty(),
        "租约失效时不能切自动"
    );
    m.handle(
        Input::Renewed {
            epoch: 1,
            lease_until: t + Duration::from_secs(120),
        },
        t,
    );
    assert!(m.view(t).lease_ok);
}

#[test]
fn takeover_and_session_end_clear_everything() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "一")), t);
    m.handle(Input::Select { draft_id: None }, t);
    let start = speak(&mut m, t);
    let generation = generation_of(&start);
    m.handle(audible(generation, t), t);

    // 另一台设备请求接管：静音、本场仍有效时报取消、确认排空退场。
    let revoked = m.handle(Input::Revoked, t + 50 * MS);
    assert_eq!(revoked[0], Effect::SilenceNow { generation });
    assert_eq!(
        receipts(&revoked)[0].cancel_reason,
        Some(CancelReasonDto::Network)
    );
    assert!(revoked.contains(&Effect::EndSession {
        session_id: "s1".into(),
        epoch: 1
    }));
    assert!(revoked.contains(&Effect::CloseLane));
    let view = m.view(t);
    assert!(!view.active);
    assert!(view.drafts.is_empty() && view.current.is_none());
    assert_eq!(view.notice, Some(TwinNotice::TakenOver));
    // 旧代次的迟到播放事件不再起作用。
    assert!(m.handle(stopped(generation, 4), t).is_empty());

    // 快照代次变了：本机不再持有播放权。
    let mut n = live(t);
    let closed = n.handle(
        Input::Snapshot {
            epoch: 2,
            drafts: vec![draft(1, "x", "新场的")],
        },
        t,
    );
    assert!(closed.contains(&Effect::CloseLane));
    assert!(!n.active());
}

#[test]
fn ending_the_session_reports_the_cut_and_confirms_the_drain() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "一")), t);
    m.handle(Input::Select { draft_id: None }, t);
    let generation = generation_of(&speak(&mut m, t));
    let end = m.handle(Input::End, t + 10 * MS);
    assert_eq!(end[0], Effect::SilenceNow { generation });
    let cut = receipts(&end);
    assert_eq!(cut[0].cancel_reason, Some(CancelReasonDto::User));
    let order: Vec<_> = end
        .iter()
        .filter(|e| matches!(e, Effect::Receipt(_) | Effect::EndSession { .. }))
        .collect();
    assert!(matches!(order[0], Effect::Receipt(_)), "回执先于退场");
    assert!(!m.active());
}

#[test]
fn a_lost_device_or_dropped_lane_fails_the_sentence() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    let first = m.handle(Input::Draft(draft(1, "d1", "一")), t);
    let generation = generation_of(&first);
    let lost = m.handle(Input::Playback(PlaybackEvent::DeviceLost), t);
    assert!(lost.contains(&Effect::VoicingEnded { generation }));
    assert_eq!(
        receipts(&lost)[0].cancel_reason,
        Some(CancelReasonDto::DeviceLost)
    );
    assert_eq!(m.mode(), TwinMode::SemiAuto);

    m.handle(Input::Draft(draft(2, "d2", "二")), t);
    m.handle(Input::Select { draft_id: None }, t);
    let second = generation_of(&speak(&mut m, t));
    let dropped = m.handle(Input::LaneClosed { epoch: 1 }, t);
    assert_eq!(dropped[0], Effect::SilenceNow { generation: second });
    let end = m.handle(stopped(second, 0), t);
    assert_eq!(
        receipts(&end)[0].cancel_reason,
        Some(CancelReasonDto::Network)
    );
    // 会话没了：手动说出提示未就绪。
    m.handle(Input::Draft(draft(3, "d3", "三")), t);
    m.handle(Input::Select { draft_id: None }, t);
    assert!(speak(&mut m, t).is_empty());
    assert_eq!(
        m.view(t).notice,
        Some(TwinNotice::Speak(SpeakNotice::NotReady))
    );
}

#[test]
fn view_serializes_the_shapes_the_ui_reads() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Disconnected, t);
    m.handle(Input::Draft(draft(1, "d1", "一")), t);
    m.handle(Input::Select { draft_id: None }, t);
    speak(&mut m, t);
    let json = serde_json::to_value(m.view(t)).unwrap();
    assert_eq!(json["mode"], "semi_auto");
    assert_eq!(
        json["notice"],
        serde_json::json!({ "kind": "network_lost" })
    );
    assert_eq!(json["current"]["state"], "editing");
    m.handle(
        Input::Snapshot {
            epoch: 1,
            drafts: vec![],
        },
        t,
    );
    m.handle(Input::Edit { text: " ".into() }, t);
    speak(&mut m, t);
    assert_eq!(
        serde_json::to_value(m.view(t)).unwrap()["notice"],
        serde_json::json!({ "kind": "speak", "notice": "text_empty" })
    );
}

/// PRD-22-063：本场中没有当前稿时，当前槽就是一条空白的本地稿；打字即成本地稿，改回空白即回到
/// 空白；说出时由桌面生成稿 ID，回执带 `origin = local`。
#[test]
fn without_a_current_draft_the_slot_is_a_blank_local_draft_spoken_as_local() {
    let t = Instant::now();
    assert_eq!(
        TwinMachine::new().view(t).current,
        None,
        "没有本场没有输入框"
    );
    let mut m = live(t);
    let blank = m.view(t).current.expect("本场中有空白本地稿");
    assert_eq!(
        (
            blank.origin,
            blank.text.as_str(),
            blank.expires_in_ms,
            blank.sender
        ),
        (ReceiptOrigin::Local, "", None, None)
    );
    assert!(m.slot_free());

    m.handle(
        Input::Edit {
            text: "Give me a second.".into(),
        },
        t,
    );
    assert!(!m.slot_free());
    m.handle(
        Input::Edit {
            text: String::new(),
        },
        t,
    );
    assert!(m.slot_free(), "本地稿改回空白即回到空白");

    m.handle(
        Input::Edit {
            text: "Give me a second.".into(),
        },
        t,
    );
    let started = speak(&mut m, t);
    assert_eq!(spoken_texts(&started), ["Give me a second."]);
    let generation = generation_of(&started);
    let heard = m.handle(audible(generation, t + 100 * MS), t + 100 * MS);
    let finished = m.handle(finished(generation, t + 900 * MS), t + 900 * MS);
    let all: Vec<_> = receipts(&heard)
        .into_iter()
        .chain(receipts(&finished))
        .collect();
    assert_eq!(all.len(), 2);
    for receipt in all {
        assert_eq!(receipt.origin, Some(ReceiptOrigin::Local));
        assert_eq!(receipt.draft_id, "local-um", "稿 ID 由桌面生成");
    }
    assert_eq!(m.view(t).last.map(|d| d.state), Some(DraftState::Spoken));
    assert!(m.slot_free(), "说完回到空白本地稿");
}

/// PRD-22-064：「填入」只在当前槽空着时生效，且不出声；助手稿在当前槽时不动它。
#[test]
fn filling_a_phrase_never_speaks_and_only_lands_in_an_empty_slot() {
    let t = Instant::now();
    let mut m = live(t);
    let filled = m.handle(
        Input::Fill {
            text: "Sorry, could you repeat that?".into(),
        },
        t,
    );
    assert!(filled.is_empty(), "填入不出声");
    let current = m.view(t).current.unwrap();
    assert_eq!(current.text, "Sorry, could you repeat that?");
    assert_eq!(current.origin, ReceiptOrigin::Local);
    m.handle(
        Input::Fill {
            text: "Thanks!".into(),
        },
        t,
    );
    assert_eq!(
        m.view(t).current.unwrap().text,
        "Sorry, could you repeat that?",
        "改过的本地稿不被覆盖"
    );

    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "助手的稿")), t);
    m.handle(Input::Select { draft_id: None }, t);
    m.handle(
        Input::Fill {
            text: "Thanks!".into(),
        },
        t,
    );
    let current = m.view(t).current.unwrap();
    assert_eq!(current.text, "助手的稿");
    assert_eq!(current.origin, ReceiptOrigin::Assistant);
    assert_eq!(current.sender.as_deref(), Some("Claude"), "送稿方随稿下发");
}

/// 助手稿的回执带 `origin = assistant`；跳过不带来源。
#[test]
fn assistant_receipts_carry_their_origin_and_skips_carry_none() {
    let t = Instant::now();
    let mut m = live(t);
    m.handle(Input::Draft(draft(1, "d1", "一")), t);
    m.handle(Input::Select { draft_id: None }, t);
    let generation = generation_of(&speak(&mut m, t));
    let heard = m.handle(audible(generation, t + 100 * MS), t + 100 * MS);
    let receipt = receipts(&heard)[0].clone();
    assert_eq!(receipt.origin, Some(ReceiptOrigin::Assistant));
    assert_eq!(receipt.draft_id, "d1");

    let mut m = live(t);
    go_auto(&mut m, t, 0);
    m.handle(
        Input::Edit {
            text: "我自己的一句".into(),
        },
        t,
    );
    m.handle(
        Input::Draft(TwinDraftDto {
            remaining_ttl_ms: 500,
            ..draft(1, "d1", "排队")
        }),
        t,
    );
    assert!(
        m.view(t).drafts[0].queued,
        "改过的本地稿占着当前槽：自动队列等它说出或舍弃"
    );
    let tick = m.handle(Input::Tick, t + 600 * MS);
    let skipped = receipts(&tick);
    assert_eq!(skipped[0].kind, ReceiptTypeDto::DraftSkipped);
    assert_eq!(skipped[0].origin, None);
}

/// 空白本地稿不挡自动队列。
#[test]
fn a_blank_local_draft_does_not_hold_the_auto_queue() {
    let t = Instant::now();
    let mut m = live(t);
    go_auto(&mut m, t, 0);
    let effects = m.handle(Input::Draft(draft(1, "d1", "自动说")), t);
    assert_eq!(spoken_texts(&effects), ["自动说"]);
}
