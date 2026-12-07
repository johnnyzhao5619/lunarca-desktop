//! 在应用里批准浏览器授权（TDD-19 §6，PRD-23-004）的客户端行为：发前核对零网络、取同意内容与提交
//! 决定的线上形状、接入层稳定码到界面状态的映射、完成地址只认那台服务器且不进 `Debug`。
//!
//! 假服务端按路径依次作答并记下请求（[`super::device_limit_tests::serve_script`]）——「没发请求」
//! 看的是记下的条数。

use super::device_limit_tests::{read_request, serve_script, Seen};
use super::*;
use crate::oauth_approval::{ApprovalBlock, OAuthApprovalDto};
use crate::store::MemoryStore;
use luna_access_schema::oauth::{ApproveLink, RedirectTarget};
use std::io::Write;
use std::net::TcpListener;

const REQUEST: &str = "00000000-0000-4000-8000-000000000007";
const REQUEST_PATH: &str = "/v1/account/oauth/requests/00000000-0000-4000-8000-000000000007";

const VIEW: &str = r#"{"id":"00000000-0000-4000-8000-000000000007","client_name":"Claude",
    "client_verified":true,"redirect":{"kind":"website","host":"claude.ai"},
    "scopes":[{"scope":"inference","grantable":true},{"scope":"twin_drafts","grantable":false}],
    "connected":2,"max_connected":10,"expires_at":"2026-12-06T10:00:00Z"}"#;

fn client_for(base: &str, strict_local: bool) -> CloudClient {
    let client = CloudClient::new(Box::new(MemoryStore::new()), Arc::new(move || strict_local));
    client.account().set_server(crate::account::AccountServer {
        origin: base.to_owned(),
        display_name: None,
    });
    client.reconfigure();
    client
}

fn signed_in(base: &str) -> CloudClient {
    let client = client_for(base, false);
    client.cred_set(KEY_ACCESS, "access").unwrap();
    client.cred_set(KEY_REFRESH, "refresh").unwrap();
    client
}

fn link(server: &str) -> ApproveLink {
    ApproveLink {
        server: server.trim_end_matches('/').to_owned(),
        request: uuid::Uuid::parse_str(REQUEST).unwrap(),
    }
}

fn kind(dto: &OAuthApprovalDto) -> String {
    serde_json::to_value(dto).unwrap()["kind"]
        .as_str()
        .unwrap()
        .to_owned()
}

#[tokio::test]
async fn blocked_states_never_touch_the_network() {
    let (base, seen) = serve_script(vec![(REQUEST_PATH, 200, VIEW)]);

    let signed_out = client_for(&base, false);
    assert!(matches!(
        signed_out.authorization_request(&link(&base)).await,
        OAuthApprovalDto::NotSignedIn
    ));
    assert!(matches!(
        signed_out.decide_authorization(&link(&base), true).await,
        Err(OAuthApprovalDto::NotSignedIn)
    ));

    let strict = client_for(&base, true);
    strict.cred_set(KEY_REFRESH, "refresh").unwrap();
    assert!(matches!(
        strict.authorization_request(&link(&base)).await,
        OAuthApprovalDto::StrictLocal
    ));

    let other = signed_in(&base);
    match other
        .authorization_request(&link("https://evil.example/"))
        .await
    {
        OAuthApprovalDto::OtherServer { requested, current } => {
            assert_eq!(requested, "https://evil.example");
            assert_eq!(current, base);
        }
        dto => panic!("应为别的服务器，得到 {}", kind(&dto)),
    }
    assert!(matches!(
        other
            .decide_authorization(&link("https://evil.example"), true)
            .await,
        Err(OAuthApprovalDto::OtherServer { .. })
    ));

    assert!(
        seen.lock().unwrap().is_empty(),
        "核对不过时不得发出任何请求"
    );
}

#[tokio::test]
async fn the_request_is_fetched_with_the_session_and_rendered() {
    let (base, seen) = serve_script(vec![(REQUEST_PATH, 200, VIEW)]);
    // 深链里的地址写法与登录时不同（大小写、末尾 `/`）仍算同一台。
    let shouted = base.replace("http://", "HTTP://") + "/";
    let dto = signed_in(&base)
        .authorization_request(&link(&shouted))
        .await;
    let OAuthApprovalDto::Ready { request, block } = dto else {
        panic!("应为同意内容，得到 {}", kind(&dto));
    };
    assert_eq!(block, None);
    assert_eq!(request.client_name, "Claude");
    assert_eq!(
        request.redirect,
        RedirectTarget::Website {
            host: "claude.ai".into()
        }
    );
    let seen = seen.lock().unwrap();
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].0, "GET");
    assert_eq!(seen[0].1, REQUEST_PATH);
}

#[tokio::test]
async fn a_full_account_is_explained_before_approving() {
    let full = VIEW.replace(r#""connected":2"#, r#""connected":10"#);
    let full: &'static str = Box::leak(full.into_boxed_str());
    let (base, _) = serve_script(vec![(REQUEST_PATH, 200, full)]);
    assert!(matches!(
        signed_in(&base).authorization_request(&link(&base)).await,
        OAuthApprovalDto::Ready {
            block: Some(ApprovalBlock::Full),
            ..
        }
    ));
}

#[tokio::test]
async fn fetch_failures_map_to_their_states() {
    for (status, body, expected) in [
        (404, r#"{"error":"authorization_not_found"}"#, "expired"),
        (409, r#"{"error":"authorization_decided"}"#, "decided"),
        (500, r#"{"error":"internal"}"#, "failed"),
        (200, r#"{"unexpected":true}"#, "failed"),
    ] {
        let (base, _) = serve_script(vec![(REQUEST_PATH, status, body)]);
        let dto = signed_in(&base).authorization_request(&link(&base)).await;
        assert_eq!(kind(&dto), expected, "HTTP {status} {body}");
    }
}

#[tokio::test]
async fn a_rejected_session_asks_to_sign_in_again() {
    // 401 → 静默 refresh 也被拒 → 会话清掉，界面说「先登录」。
    let (base, _) = serve_script(vec![
        (REQUEST_PATH, 401, r#"{"error":"unauthorized"}"#),
        ("/v1/auth/refresh", 401, r#"{"error":"invalid_grant"}"#),
    ]);
    let client = signed_in(&base);
    assert!(matches!(
        client.authorization_request(&link(&base)).await,
        OAuthApprovalDto::NotSignedIn
    ));
    assert!(!client.logged_in());
}

/// 只答一条路径的假服务端；答复体由它自己的根地址算出（完成地址要落在这台服务器上）。
fn serve_decision(status: u16, body: impl Fn(&str) -> String + Send + 'static) -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    let seen: Seen = Arc::default();
    let log = Arc::clone(&seen);
    let root = base.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { return };
            let (method, path, request) = read_request(&mut stream);
            log.lock().unwrap().push((method, path, request));
            let body = body(&root);
            let response = format!(
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
                 Connection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = stream.write_all(response.as_bytes());
        }
    });
    (base, seen)
}

#[tokio::test]
async fn the_decision_is_posted_and_the_complete_url_returned() {
    for approve in [true, false] {
        let (base, seen) = serve_decision(200, |root| {
            format!(
                r#"{{"complete_url":"{root}/v1/oauth/authorize/complete?ticket=one_time_secret"}}"#
            )
        });
        let decided = signed_in(&base)
            .decide_authorization(&link(&base), approve)
            .await
            .expect("完成地址");
        assert!(decided
            .complete_url
            .starts_with(&format!("{base}/v1/oauth/")));
        assert!(!format!("{decided:?}").contains("one_time_secret"));
        let seen = seen.lock().unwrap();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "POST");
        assert_eq!(seen[0].1, REQUEST_PATH);
        assert_eq!(seen[0].2, serde_json::json!({ "approve": approve }));
    }
}

#[tokio::test]
async fn a_complete_url_elsewhere_is_refused() {
    let (base, _) = serve_decision(200, |_| {
        r#"{"complete_url":"https://evil.example/complete?ticket=one_time_secret"}"#.to_owned()
    });
    let refused = signed_in(&base)
        .decide_authorization(&link(&base), true)
        .await
        .expect_err("不在这台服务器上");
    assert_eq!(kind(&refused), "failed");
    assert!(!format!("{refused:?}").contains("one_time_secret"));
}

#[tokio::test]
async fn decision_failures_map_to_their_states() {
    for (status, code, expected) in [
        (403, "scope_unavailable", "scope_unavailable"),
        (409, "credentials_full", "credentials_full"),
        (409, "authorization_decided", "decided"),
        (404, "authorization_not_found", "expired"),
        (403, "account_frozen", "failed"),
    ] {
        let (base, _) = serve_decision(status, move |_| format!(r#"{{"error":"{code}"}}"#));
        let dto = signed_in(&base)
            .decide_authorization(&link(&base), true)
            .await
            .expect_err("服务端拒绝");
        assert_eq!(kind(&dto), expected, "HTTP {status} {code}");
    }
}
