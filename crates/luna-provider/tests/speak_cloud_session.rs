//! 云端 Speak 会话的行为测试（TDD-18 §3.2 / §6.3），对着一台可编排的本地假服务端跑。
//!
//! wire 是真的（真 WebSocket、真握手头与查询串），断线是真的（直接丢掉 socket），只有服务端
//! 回什么是编排出来的。不连真实服务端、不连供应商。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use futures::{SinkExt, StreamExt};
use luna_core::{
    AIProvider, CancelToken, Job, JobError, JobEvent, JobKind, JobOrigin, OutboundGate,
    SpeakErrorCode, SpeakPurpose, SpeakSessionState, SpeechCommand, SpeechEvent,
    SpeechRegistration, StreamId, StreamingSpeech,
};
use luna_provider::asr_remote::BearerSource;
use luna_provider::speak_cloud::{CloudSpeakConfig, CloudSpeakProvider};
use tokio::net::TcpListener;
use tokio_tungstenite::tungstenite::handshake::server::{
    ErrorResponse, Request as HandshakeRequest, Response as HandshakeResponse,
};
use tokio_tungstenite::tungstenite::http::{Response as HttpResponse, StatusCode};
use tokio_tungstenite::tungstenite::Message;

// ─── 测试替身 ────────────────────────────────────────────────────────────────

/// 会轮换的设备令牌：`t0` 起，每次 refresh 换下一枚。
struct RotatingToken(Mutex<u32>);

#[async_trait::async_trait]
impl BearerSource for RotatingToken {
    async fn bearer(&self) -> Option<String> {
        Some("t0".into())
    }
    async fn refresh(&self, _rejected: &str) -> Option<String> {
        let mut issued = self.0.lock().unwrap();
        *issued += 1;
        Some(format!("t{issued}"))
    }
}

struct Gate(AtomicBool);

impl OutboundGate for Gate {
    fn allows_outbound(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
}

fn provider(base: &str, gate: Arc<Gate>) -> CloudSpeakProvider {
    provider_with_timeout(
        base,
        gate,
        luna_provider::speak_cloud::DEFAULT_UTTERANCE_TIMEOUT,
    )
}

fn provider_with_timeout(base: &str, gate: Arc<Gate>, timeout: Duration) -> CloudSpeakProvider {
    CloudSpeakProvider::new(CloudSpeakConfig {
        api_base: base.to_owned(),
        bearer: Arc::new(RotatingToken(Mutex::new(0))),
        gate,
        utterance_timeout: timeout,
    })
}

fn open_gate() -> Arc<Gate> {
    Arc::new(Gate(AtomicBool::new(true)))
}

fn speak_job_for(stream: StreamId) -> Job {
    Job::new(
        JobKind::Speak {
            stream,
            voice: "voice-1".into(),
            purpose: SpeakPurpose::Preview,
            speed: luna_core::SpeakSpeed::DEFAULT,
        },
        JobOrigin::VoiceClone,
    )
}

/// 一次握手看到的东西。
#[derive(Clone, Debug)]
struct Seen {
    path_and_query: String,
    authorization: Option<String>,
}

/// 服务端每条连接的剧本：拿到 socket 与握手信息后自己编排。
type Script = Box<
    dyn Fn(
            usize,
            tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
        ) -> futures::future::BoxFuture<'static, ()>
        + Send
        + Sync,
>;

/// 起假服务端。`reject` 给第 n 条连接返回的握手拒绝（状态码 + 正文）。
// `accept_hdr_async` 的握手回调签名由 tungstenite 定死：`Err` 变体是 `http::Response<Option<String>>`，
// 本就偏大——这是契约要求的类型，不是我们能改的。
#[allow(clippy::result_large_err)]
async fn serve(
    script: Script,
    reject: Arc<dyn Fn(usize) -> Option<(StatusCode, &'static str)> + Send + Sync>,
) -> (String, Arc<Mutex<Vec<Seen>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_server = Arc::clone(&seen);
    let script = Arc::new(script);
    tokio::spawn(async move {
        let mut index = 0usize;
        while let Ok((tcp, _)) = listener.accept().await {
            let n = index;
            index += 1;
            let seen = Arc::clone(&seen_server);
            let reject = Arc::clone(&reject);
            let callback = move |request: &HandshakeRequest,
                                 response: HandshakeResponse|
                  -> Result<HandshakeResponse, ErrorResponse> {
                seen.lock().unwrap().push(Seen {
                    path_and_query: request
                        .uri()
                        .path_and_query()
                        .map(ToString::to_string)
                        .unwrap_or_default(),
                    authorization: request
                        .headers()
                        .get("authorization")
                        .and_then(|v| v.to_str().ok())
                        .map(ToOwned::to_owned),
                });
                match reject(n) {
                    Some((status, body)) => Err(HttpResponse::builder()
                        .status(status)
                        .body(Some(body.to_owned()))
                        .unwrap()),
                    None => Ok(response),
                }
            };
            if let Ok(socket) = tokio_tungstenite::accept_hdr_async(tcp, callback).await {
                tokio::spawn((script)(n, socket));
            }
        }
    });
    (format!("http://{address}"), seen)
}

fn no_reject() -> Arc<dyn Fn(usize) -> Option<(StatusCode, &'static str)> + Send + Sync> {
    Arc::new(|_| None)
}

/// 起会话：登记 → 执行（Job 事件流在后台收集）。
fn start(
    provider: Arc<CloudSpeakProvider>,
) -> (SpeechRegistration, tokio::task::JoinHandle<Vec<JobEvent>>) {
    let stream = StreamId::new();
    let registration = provider.register_speech(stream);
    let job = speak_job_for(stream);
    let handle = tokio::spawn(async move {
        let mut events = provider.execute(job, CancelToken::new()).await;
        let mut all = Vec::new();
        while let Some(event) = events.next().await {
            all.push(event);
        }
        all
    });
    (registration, handle)
}

/// 在阻塞线程上等下一个会话事件（编排层本来就在阻塞线程上读）。
async fn next_event(registration: &SpeechRegistration) -> SpeechEvent {
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    loop {
        match registration.event_rx.try_recv() {
            Ok(event) => return event,
            Err(std::sync::mpsc::TryRecvError::Empty) => {
                assert!(std::time::Instant::now() < deadline, "5 秒内没有会话事件");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Err(std::sync::mpsc::TryRecvError::Disconnected) => panic!("事件端已关闭"),
        }
    }
}

fn speak(utterance: &str, text: &str) -> SpeechCommand {
    SpeechCommand::Speak {
        action_id: "act-1".into(),
        utterance_id: utterance.into(),
        segment_no: 1,
        text: text.into(),
        is_final: true,
    }
}

async fn read_text(
    socket: &mut tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>,
) -> serde_json::Value {
    loop {
        match socket.next().await {
            Some(Ok(Message::Text(text))) => return serde_json::from_str(&text).unwrap(),
            Some(Ok(_)) => {}
            other => panic!("客户端没发文本帧：{other:?}"),
        }
    }
}

// ─── 用例 ────────────────────────────────────────────────────────────────────

/// 一句完整往返：握手带 Bearer 头与查询串；ready → 说 → PCM → done；丢掉命令端即正常收场。
#[tokio::test]
async fn one_sentence_round_trips_and_dropping_the_handle_finishes_the_session() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"preparing"}"#.into()))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    r#"{"state":"ready","executed_by":{},"format":"pcm_s16le","sample_rate":24000,"channels":1}"#.into(),
                ))
                .await
                .unwrap();
            let frame = read_text(&mut socket).await;
            assert_eq!(
                frame,
                serde_json::json!({"speak":{"action_id":"act-1","utterance_id":"u1","segment_no":1,"text":"Hello there.","final":true}})
            );
            socket
                .send(Message::Binary(vec![1, 0, 2, 0]))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    r#"{"done":{"utterance_id":"u1","characters":12}}"#.into(),
                ))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, seen) = serve(script, no_reject()).await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));

    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Preparing)
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready)
    );
    registration
        .command_tx
        .send(speak("u1", "Hello there."))
        .unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Audio {
            utterance_id: "u1".into(),
            pcm: vec![1, 0, 2, 0]
        }
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Done {
            utterance_id: "u1".into(),
            characters: 12
        }
    );
    let SpeechRegistration {
        command_tx,
        event_rx,
        release,
    } = registration;
    drop(command_tx);
    let events = handle.await.unwrap();
    assert!(
        matches!(events.last(), Some(JobEvent::Finished(_))),
        "{events:?}"
    );
    drop((event_rx, release));

    let seen = seen.lock().unwrap();
    assert_eq!(
        seen[0].path_and_query,
        "/inference/v1/speak/stream?voice=voice-1&purpose=preview"
    );
    assert_eq!(
        seen[0].authorization.as_deref(),
        Some("Bearer t0"),
        "凭据只走请求头"
    );
    assert!(!seen[0].path_and_query.contains("t0"));
}

/// 取消：发 cancel 帧；收到 cancelled 之后到达的旧句 PCM 不再转给编排层。
#[tokio::test]
async fn cancelling_sends_the_frame_and_late_audio_is_dropped() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            let _speak = read_text(&mut socket).await;
            socket.send(Message::Binary(vec![9, 9])).await.unwrap();
            let cancel = read_text(&mut socket).await;
            assert_eq!(cancel, serde_json::json!({"cancel":{"utterance_id":"u1"}}));
            socket
                .send(Message::Text(
                    r#"{"cancelled":{"utterance_id":"u1"}}"#.into(),
                ))
                .await
                .unwrap();
            // 取消后迟到的残余音频。
            socket.send(Message::Binary(vec![7, 7])).await.unwrap();
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, _seen) = serve(script, no_reject()).await;
    let (registration, _handle) = start(Arc::new(provider(&base, open_gate())));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready)
    );
    registration
        .command_tx
        .send(speak("u1", "Stop me."))
        .unwrap();
    assert!(matches!(
        next_event(&registration).await,
        SpeechEvent::Audio { .. }
    ));
    registration
        .command_tx
        .send(SpeechCommand::Cancel {
            utterance_id: "u1".into(),
        })
        .unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Cancelled {
            utterance_id: "u1".into()
        }
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready),
        "迟到的旧句 PCM 必须被丢弃，不得夹在中间"
    );
}

/// 空闲断线静默重连；在途一句断线即判这一句失败、不重发。
#[tokio::test]
async fn idle_drops_reconnect_silently_but_an_in_flight_sentence_fails() {
    let script: Script = Box::new(|n, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            match n {
                // 第一条：空闲时直接丢 socket（没有 close 握手）。
                0 => drop(socket),
                // 第二条：收到一句后在途断线。
                1 => {
                    let _speak = read_text(&mut socket).await;
                    socket.send(Message::Binary(vec![1, 1])).await.unwrap();
                    drop(socket);
                }
                // 第三条：再次就绪，不应收到任何重发。
                _ => {
                    let mut got = Vec::new();
                    while let Ok(Some(Ok(Message::Text(text)))) =
                        tokio::time::timeout(Duration::from_millis(300), socket.next()).await
                    {
                        got.push(text.to_string());
                    }
                    assert!(got.is_empty(), "断线后不得重发在途句：{got:?}");
                }
            }
        })
    });
    let (base, seen) = serve(script, no_reject()).await;
    let (registration, _handle) = start(Arc::new(provider(&base, open_gate())));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready)
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Reconnecting)
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready),
        "空闲断线后静默重连"
    );
    registration.command_tx.send(speak("u2", "Hi.")).unwrap();
    assert!(matches!(
        next_event(&registration).await,
        SpeechEvent::Audio { .. }
    ));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Error {
            code: SpeakErrorCode::UpstreamFailed,
            utterance_id: Some("u2".into())
        },
        "在途一句断线即判失败"
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Reconnecting)
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready)
    );
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(seen.lock().unwrap().len(), 3);
}

/// 会话级错误（撤权）：转给编排层并结束 Job；句级错误只结束那一句。
#[tokio::test]
async fn a_session_level_error_ends_the_job_while_a_sentence_error_does_not() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            let _speak = read_text(&mut socket).await;
            socket
                .send(Message::Text(
                    r#"{"error":"text_too_long","utterance_id":"u1"}"#.into(),
                ))
                .await
                .unwrap();
            socket
                .send(Message::Text(
                    r#"{"error":"capability_not_allowed"}"#.into(),
                ))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, _seen) = serve(script, no_reject()).await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    let _ready = next_event(&registration).await;
    registration.command_tx.send(speak("u1", "Long.")).unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Error {
            code: SpeakErrorCode::TextTooLong,
            utterance_id: Some("u1".into())
        }
    );
    let revoked = next_event(&registration).await;
    assert_eq!(
        revoked,
        SpeechEvent::Error {
            code: SpeakErrorCode::CapabilityNotAllowed,
            utterance_id: None
        }
    );
    let events = handle.await.unwrap();
    assert!(
        matches!(events.last(), Some(JobEvent::Failed(JobError::Upstream { code: Some(code), .. })) if code == "capability_not_allowed"),
        "{events:?}"
    );
}

/// 严格本地：一个字节都不发（不建连）；会话中途打开严格本地，下一次外发即断流。
#[tokio::test]
async fn strict_local_blocks_before_connecting_and_mid_session() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, seen) = serve(script, no_reject()).await;

    let closed = Arc::new(Gate(AtomicBool::new(false)));
    let (_registration, handle) = start(Arc::new(provider(&base, closed)));
    let events = handle.await.unwrap();
    assert!(matches!(
        events.last(),
        Some(JobEvent::Failed(JobError::StrictLocalBlocked { .. }))
    ));
    assert!(seen.lock().unwrap().is_empty(), "严格本地下不得建连");

    let gate = open_gate();
    let (registration, handle) = start(Arc::new(provider(&base, Arc::clone(&gate))));
    let _ready = next_event(&registration).await;
    gate.0.store(false, Ordering::Release);
    registration
        .command_tx
        .send(speak("u1", "Private."))
        .unwrap();
    let events = handle.await.unwrap();
    assert!(matches!(
        events.last(),
        Some(JobEvent::Failed(JobError::StrictLocalBlocked { .. }))
    ));
}

/// 握手 401：换一枚设备令牌重连；403 带稳定码（如 `key_scope`）即结束、不重试。
#[tokio::test]
async fn an_expired_token_is_rotated_and_a_refused_handshake_is_final() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, seen) = serve(
        script,
        Arc::new(|n| (n == 0).then_some((StatusCode::UNAUTHORIZED, r#"{"error":"unauthorized"}"#))),
    )
    .await;
    let (registration, _handle) = start(Arc::new(provider(&base, open_gate())));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready)
    );
    let seen = seen.lock().unwrap().clone();
    assert_eq!(seen[0].authorization.as_deref(), Some("Bearer t0"));
    assert_eq!(seen[1].authorization.as_deref(), Some("Bearer t1"));

    let script: Script = Box::new(|_, _socket| Box::pin(async {}));
    let (base, seen) = serve(
        script,
        Arc::new(|_| Some((StatusCode::FORBIDDEN, r#"{"error":"key_scope"}"#))),
    )
    .await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Error {
            code: SpeakErrorCode::KeyScope,
            utterance_id: None
        }
    );
    let events = handle.await.unwrap();
    assert!(matches!(events.last(), Some(JobEvent::Failed(_))));
    assert_eq!(seen.lock().unwrap().len(), 1, "被拒的握手不重试");
}

/// `speak_busy`（服务端定稿：不带句 ID、不结束会话）：客户端先取消服务端还在途的上一句，再把这一句
/// 重发一次；会话不断开。
#[tokio::test]
async fn speak_busy_cancels_the_previous_sentence_and_resends_without_ending_the_session() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            // u1 发来但不给 done（服务端认为它还在途）。
            let first = read_text(&mut socket).await;
            assert_eq!(first["speak"]["utterance_id"], "u1");
            // u2 来了：忙。
            let second = read_text(&mut socket).await;
            assert_eq!(second["speak"]["utterance_id"], "u2");
            socket
                .send(Message::Text(r#"{"error":"speak_busy"}"#.into()))
                .await
                .unwrap();
            let cancel = read_text(&mut socket).await;
            assert_eq!(cancel, serde_json::json!({"cancel":{"utterance_id":"u1"}}));
            socket
                .send(Message::Text(
                    r#"{"cancelled":{"utterance_id":"u1"}}"#.into(),
                ))
                .await
                .unwrap();
            let resent = read_text(&mut socket).await;
            assert_eq!(resent["speak"]["utterance_id"], "u2", "忙之后重发这一句");
            socket.send(Message::Binary(vec![5, 0])).await.unwrap();
            socket
                .send(Message::Text(
                    r#"{"done":{"utterance_id":"u2","characters":3}}"#.into(),
                ))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, _seen) = serve(script, no_reject()).await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    let _ready = next_event(&registration).await;
    registration.command_tx.send(speak("u1", "One.")).unwrap();
    registration.command_tx.send(speak("u2", "Two.")).unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Cancelled {
            utterance_id: "u1".into()
        }
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Audio {
            utterance_id: "u2".into(),
            pcm: vec![5, 0]
        }
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Done {
            utterance_id: "u2".into(),
            characters: 3
        }
    );
    assert!(!handle.is_finished(), "忙不结束会话");
}

/// 等值重发一个已结算的段时服务端不回任何帧：客户端不无限等，按这一句超时处理，会话照常。
#[tokio::test]
async fn a_sentence_that_never_gets_an_answer_times_out_and_the_session_continues() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            let _silent = read_text(&mut socket).await;
            let next = read_text(&mut socket).await;
            assert_eq!(next["speak"]["utterance_id"], "u2");
            socket
                .send(Message::Text(
                    r#"{"done":{"utterance_id":"u2","characters":1}}"#.into(),
                ))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, _seen) = serve(script, no_reject()).await;
    let (registration, handle) = start(Arc::new(provider_with_timeout(
        &base,
        open_gate(),
        Duration::from_millis(200),
    )));
    let _ready = next_event(&registration).await;
    registration.command_tx.send(speak("u1", "Again.")).unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Error {
            code: SpeakErrorCode::UpstreamTimeout,
            utterance_id: Some("u1".into())
        }
    );
    registration.command_tx.send(speak("u2", "B.")).unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Done {
            utterance_id: "u2".into(),
            characters: 1
        }
    );
    assert!(!handle.is_finished());
}

/// 握手 4xx（部署开关关着的 404、参数错误的 400）是最终拒绝：不当网络故障重连。
#[tokio::test]
async fn a_client_error_handshake_is_final_and_never_retried() {
    let script: Script = Box::new(|_, _socket| Box::pin(async {}));
    let (base, seen) = serve(script, Arc::new(|_| Some((StatusCode::NOT_FOUND, "")))).await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Error {
            code: SpeakErrorCode::RouteLaneEmpty,
            utterance_id: None
        }
    );
    let events = handle.await.unwrap();
    assert!(matches!(events.last(), Some(JobEvent::Failed(_))));
    assert_eq!(seen.lock().unwrap().len(), 1, "4xx 不重连");
}

/// 被顶掉的上一句在它的终帧之前还有残余音频：丢掉，不当新句播出（TDD-18 §3.2 终帧前不接受下一句，
/// 同一连接上帧有序）。收场时 Job 交出本会话合成的字符数（各句 done 之和）。
#[tokio::test]
async fn residue_of_the_previous_sentence_is_dropped_and_the_job_reports_characters() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            let first = read_text(&mut socket).await;
            assert_eq!(first["speak"]["utterance_id"], "u1");
            socket.send(Message::Binary(vec![1, 0])).await.unwrap();
            let second = read_text(&mut socket).await;
            assert_eq!(second["speak"]["utterance_id"], "u2");
            // u1 还没收尾：这一帧是它的残余。
            socket.send(Message::Binary(vec![2, 0])).await.unwrap();
            socket
                .send(Message::Text(
                    r#"{"done":{"utterance_id":"u1","characters":4}}"#.into(),
                ))
                .await
                .unwrap();
            socket.send(Message::Binary(vec![3, 0])).await.unwrap();
            socket
                .send(Message::Text(
                    r#"{"done":{"utterance_id":"u2","characters":2}}"#.into(),
                ))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, _seen) = serve(script, no_reject()).await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    let _ready = next_event(&registration).await;
    registration.command_tx.send(speak("u1", "Four")).unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Audio {
            utterance_id: "u1".into(),
            pcm: vec![1, 0]
        }
    );
    registration.command_tx.send(speak("u2", "Tw")).unwrap();
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Done {
            utterance_id: "u1".into(),
            characters: 4
        },
        "u1 的残余帧不得作为 u2 的音频交出"
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Audio {
            utterance_id: "u2".into(),
            pcm: vec![3, 0]
        }
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Done {
            utterance_id: "u2".into(),
            characters: 2
        }
    );
    let SpeechRegistration {
        command_tx,
        event_rx,
        release,
    } = registration;
    drop(command_tx);
    let events = handle.await.unwrap();
    let Some(JobEvent::Finished(result)) = events.last() else {
        panic!("会话应正常收场：{events:?}");
    };
    assert_eq!(
        result.usage.characters,
        Some(6),
        "用量 = 各句 done 的字符数之和"
    );
    drop((event_rx, release));
}

/// 握手被限流（429）是暂时的：退避后重连，重连上就照常就绪。
#[tokio::test]
async fn a_rate_limited_handshake_is_retried() {
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            while socket.next().await.is_some() {}
        })
    });
    let (base, seen) = serve(
        script,
        Arc::new(|n| {
            (n == 0).then_some((StatusCode::TOO_MANY_REQUESTS, r#"{"error":"rate_limited"}"#))
        }),
    )
    .await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Reconnecting)
    );
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready)
    );
    assert_eq!(seen.lock().unwrap().len(), 2);
    assert!(!handle.is_finished());
}

/// 一直被限流：重连额度用尽才报 `rate_limited`（不是最终拒绝的「失败」，也不是撤权）。
#[tokio::test]
async fn a_handshake_that_stays_rate_limited_is_reported_after_the_retries() {
    let script: Script = Box::new(|_, _socket| Box::pin(async {}));
    let (base, seen) = serve(
        script,
        Arc::new(|_| Some((StatusCode::TOO_MANY_REQUESTS, r#"{"error":"rate_limited"}"#))),
    )
    .await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    for _ in 0..3 {
        assert_eq!(
            next_event(&registration).await,
            SpeechEvent::State(SpeakSessionState::Reconnecting)
        );
    }
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::Error {
            code: SpeakErrorCode::RateLimited,
            utterance_id: None
        }
    );
    let events = handle.await.unwrap();
    assert!(
        matches!(
            events.last(),
            Some(JobEvent::Failed(JobError::RateLimited { .. }))
        ),
        "{events:?}"
    );
    assert_eq!(seen.lock().unwrap().len(), 4, "首连 + 三次重连");
}

/// v4 Turbo 的形状（服务端走 text-to-dialogue：单流、按轮次、没有 context）：一句的音频分多帧到，
/// 帧不带句 ID；句尾一个 `done`；上一句收完才说下一句。客户端这一侧：握手按默认语速不带 `speed`，
/// 每一帧都归到在途那一句、按到达顺序原样交出，`done` 收尾，下一句的帧归下一句——一帧不丢。
#[tokio::test]
async fn a_turn_based_model_streams_every_frame_of_each_turn_to_its_sentence() {
    const FRAMES: [&[u8]; 4] = [&[1, 0, 2, 0], &[3, 0], &[4, 0, 5, 0, 6, 0], &[7, 0]];
    let script: Script = Box::new(|_, mut socket| {
        Box::pin(async move {
            socket
                .send(Message::Text(r#"{"state":"ready"}"#.into()))
                .await
                .unwrap();
            for (turn, utterance) in ["u1", "u2"].into_iter().enumerate() {
                let frame = read_text(&mut socket).await;
                assert_eq!(frame["speak"]["utterance_id"], utterance);
                for pcm in FRAMES {
                    let mut bytes = pcm.to_vec();
                    bytes[0] += u8::try_from(turn * 10).unwrap();
                    socket.send(Message::Binary(bytes)).await.unwrap();
                }
                socket
                    .send(Message::Text(format!(
                        r#"{{"done":{{"utterance_id":"{utterance}","characters":6}}}}"#
                    )))
                    .await
                    .unwrap();
            }
            while socket.next().await.is_some() {}
        })
    });
    let (base, seen) = serve(script, no_reject()).await;
    let (registration, handle) = start(Arc::new(provider(&base, open_gate())));
    assert_eq!(
        next_event(&registration).await,
        SpeechEvent::State(SpeakSessionState::Ready)
    );
    for (turn, utterance) in ["u1", "u2"].into_iter().enumerate() {
        registration
            .command_tx
            .send(speak(utterance, "Turn by turn."))
            .unwrap();
        for pcm in FRAMES {
            let mut bytes = pcm.to_vec();
            bytes[0] += u8::try_from(turn * 10).unwrap();
            assert_eq!(
                next_event(&registration).await,
                SpeechEvent::Audio {
                    utterance_id: utterance.into(),
                    pcm: bytes
                },
                "{utterance} 的每一帧都归它"
            );
        }
        assert_eq!(
            next_event(&registration).await,
            SpeechEvent::Done {
                utterance_id: utterance.into(),
                characters: 6
            }
        );
    }
    let SpeechRegistration {
        command_tx,
        event_rx,
        release,
    } = registration;
    drop(command_tx);
    let events = handle.await.unwrap();
    assert!(
        matches!(events.last(), Some(JobEvent::Finished(_))),
        "{events:?}"
    );
    drop((event_rx, release));
    assert_eq!(
        seen.lock().unwrap()[0].path_and_query,
        "/inference/v1/speak/stream?voice=voice-1&purpose=preview",
        "不认语速的模型握手不带 speed"
    );
}
