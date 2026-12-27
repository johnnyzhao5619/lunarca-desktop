//! 假的 Google：授权页、换令牌、撤销、频道 / 上传列表 / 视频 / 观看时长。集成测试与
//! `examples/fake_google.rs`（开发时在应用里走一遍）共用；数字都是编的。

use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

pub const READ: &str = "https://www.googleapis.com/auth/youtube.readonly";
pub const WATCH: &str = "https://www.googleapis.com/auth/yt-analytics.readonly";

/// 可调的行为；缺省是一切正常、一个频道。
#[derive(Clone)]
pub struct Knobs {
    pub scope: String,
    pub channels: Vec<(&'static str, &'static str)>,
    /// 刷新令牌已失效。
    pub invalid_grant: bool,
    pub quota_exceeded: bool,
    /// 撤销：200、400 invalid_token、或 500。
    pub revoke: (u16, &'static str),
    /// 观看时长：带编号筛选时报 400。
    pub reject_video_filter: bool,
    pub analytics_down: bool,
    /// 数据接口回一次 401（短期令牌被作废）。
    pub unauthorized_once: bool,
    /// 数据接口改成跳转到别的地址。
    pub redirect_to: Option<String>,
    /// 数据接口回答前先等一次通知。
    pub hold: Option<Arc<tokio::sync::Notify>>,
}

impl Default for Knobs {
    fn default() -> Self {
        Self {
            scope: format!("{READ} {WATCH}"),
            channels: vec![("UC_demo_main", "周五剪片")],
            invalid_grant: false,
            quota_exceeded: false,
            revoke: (200, "{}"),
            reject_video_filter: false,
            analytics_down: false,
            unauthorized_once: false,
            redirect_to: None,
            hold: None,
        }
    }
}

pub struct FakeGoogle {
    pub base: String,
    pub knobs: Arc<Mutex<Knobs>>,
    /// 收到的请求：`GET /youtube/v3/channels?…` 或 `POST /token <表单>`。
    pub requests: Arc<Mutex<Vec<String>>>,
}

impl FakeGoogle {
    pub async fn start(port: u16) -> Self {
        let listener = TcpListener::bind(("127.0.0.1", port)).await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let knobs = Arc::new(Mutex::new(Knobs::default()));
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (shared, seen) = (Arc::clone(&knobs), Arc::clone(&requests));
        tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                tokio::spawn(serve(stream, Arc::clone(&shared), Arc::clone(&seen)));
            }
        });
        Self {
            base,
            knobs,
            requests,
        }
    }

    #[allow(dead_code)]
    pub fn set(&self, change: impl FnOnce(&mut Knobs)) {
        change(&mut self.knobs.lock().unwrap());
    }

    /// 收到过的、以 `prefix` 开头的请求。
    #[allow(dead_code)]
    pub fn seen(&self, prefix: &str) -> Vec<String> {
        let requests = self.requests.lock().unwrap();
        requests
            .iter()
            .filter(|line| line.starts_with(prefix))
            .cloned()
            .collect()
    }
}

async fn serve(mut stream: TcpStream, knobs: Arc<Mutex<Knobs>>, seen: Arc<Mutex<Vec<String>>>) {
    let Some((line, body)) = read_request(&mut stream).await else {
        return;
    };
    let mut parts = line.split(' ');
    let (method, target) = (
        parts.next().unwrap_or_default(),
        parts.next().unwrap_or_default(),
    );
    seen.lock()
        .unwrap()
        .push(format!("{method} {target} {body}").trim_end().to_owned());
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let now = knobs.lock().unwrap().clone();
    if path.starts_with("/youtube/v3/") {
        if let Some(hold) = &now.hold {
            hold.notified().await;
        }
        if let Some(to) = &now.redirect_to {
            let head = format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
            let _ = stream.write_all(head.as_bytes()).await;
            return;
        }
        if now.unauthorized_once {
            knobs.lock().unwrap().unauthorized_once = false;
            return reply(&mut stream, 401, "application/json", "{}").await;
        }
    }
    let (status, kind, text) = answer(path, query, &body, &now);
    reply(&mut stream, status, kind, &text).await;
}

async fn read_request(stream: &mut TcpStream) -> Option<(String, String)> {
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 4096];
    loop {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 {
            return None;
        }
        raw.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&raw).into_owned();
        let Some((head, body)) = text.split_once("\r\n\r\n") else {
            continue;
        };
        let length = head
            .lines()
            .find_map(|l| {
                l.to_ascii_lowercase()
                    .strip_prefix("content-length:")
                    .map(|v| v.trim().parse::<usize>().unwrap_or(0))
            })
            .unwrap_or(0);
        if body.len() >= length {
            return Some((
                head.lines().next().unwrap_or_default().to_owned(),
                body.to_owned(),
            ));
        }
    }
}

async fn reply(stream: &mut TcpStream, status: u16, kind: &str, body: &str) {
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: {kind}; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    let _ = stream.write_all(head.as_bytes()).await;
    let _ = stream.write_all(body.as_bytes()).await;
}

fn param<'a>(query: &'a str, name: &str) -> &'a str {
    query
        .split('&')
        .find_map(|pair| pair.strip_prefix(name)?.strip_prefix('='))
        .unwrap_or_default()
}

fn error(reason: &str, code: u16) -> (u16, &'static str, String) {
    let body = json!({"error": {"code": code, "errors": [{"reason": reason}]}});
    (code, "application/json", body.to_string())
}

fn answer(path: &str, query: &str, body: &str, knobs: &Knobs) -> (u16, &'static str, String) {
    let json = |value: Value| (200, "application/json", value.to_string());
    match path {
        "/auth" => (200, "text/html", consent_page(query)),
        "/token" if body.contains("grant_type=refresh_token") && knobs.invalid_grant => (
            400,
            "application/json",
            json!({"error": "invalid_grant"}).to_string(),
        ),
        "/token" => json(json!({
            "access_token": "access-1",
            "expires_in": 3600,
            "refresh_token": "refresh-1",
            "scope": knobs.scope,
            "token_type": "Bearer",
        })),
        "/revoke" => (
            knobs.revoke.0,
            "application/json",
            knobs.revoke.1.to_owned(),
        ),
        _ if path.starts_with("/youtube/v3/") && knobs.quota_exceeded => {
            error("quotaExceeded", 403)
        }
        "/youtube/v3/channels" => json(channels(knobs)),
        "/youtube/v3/playlistItems" => json(json!({
            "items": VIDEOS.iter().map(|v| json!({"contentDetails": {"videoId": v.0}})).collect::<Vec<_>>(),
        })),
        "/youtube/v3/videos" => json(videos(param(query, "id"))),
        "/v2/reports" if knobs.analytics_down => error("backendError", 503),
        "/v2/reports" if knobs.reject_video_filter && query.contains("filters=") => {
            error("badRequest", 400)
        }
        "/v2/reports" => json(json!({
            "columnHeaders": [{"name": "video"}, {"name": "views"}, {"name": "averageViewDuration"}, {"name": "averageViewPercentage"}],
            "rows": VIDEOS.iter().filter(|v| v.7 > 0).map(|v| json!([v.0, v.4, v.7, v.8])).collect::<Vec<_>>(),
        })),
        _ => error("notFound", 404),
    }
}

/// 假授权页：两个链接，同意与拒绝（浏览器点哪个就回跳哪个）。
fn consent_page(query: &str) -> String {
    let redirect = param(query, "redirect_uri")
        .replace("%3A", ":")
        .replace("%2F", "/");
    let state = param(query, "state");
    format!(
        "<!doctype html><title>Fake Google</title><h1>假的 Google 授权页</h1>\
         <p><a href=\"{redirect}/?state={state}&code=code-1\">同意</a></p>\
         <p><a href=\"{redirect}/?state={state}&error=access_denied\">拒绝</a></p>"
    )
}

fn channels(knobs: &Knobs) -> Value {
    if knobs.channels.is_empty() {
        return json!({"pageInfo": {"totalResults": 0}});
    }
    let items: Vec<Value> = knobs
        .channels
        .iter()
        .map(|(id, title)| {
            json!({
                "id": id,
                "snippet": {"title": title},
                "contentDetails": {"relatedPlaylists": {"uploads": format!("UU_{id}")}},
                "statistics": {"viewCount": "1284306", "subscriberCount": "12800", "hiddenSubscriberCount": false, "videoCount": "46"},
            })
        })
        .collect();
    json!({"items": items})
}

/// 编号、标题、公开范围、发布时刻、观看、喜欢、评论、平均观看秒数（0 = 没给）、平均看完百分比。
type Row = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    u64,
    u64,
    u64,
    u64,
    f64,
);

const VIDEOS: [Row; 6] = [
    (
        "vid_weekly01",
        "八秒看完的周报怎么写",
        "public",
        "2026-12-18T09:00:00Z",
        8412,
        623,
        57,
        192,
        61.2,
    ),
    (
        "vid_record02",
        "录音笔退休了：我的采访流程",
        "public",
        "2026-12-11T09:00:00Z",
        5930,
        402,
        38,
        245,
        48.0,
    ),
    (
        "vid_shots003",
        "三个镜头讲清一件事",
        "public",
        "2026-12-04T09:00:00Z",
        14207,
        1180,
        126,
        161,
        72.4,
    ),
    (
        "vid_rough004",
        "年终片粗剪",
        "unlisted",
        "2026-12-02T09:00:00Z",
        23,
        4,
        1,
        320,
        55.0,
    ),
    (
        "vid_draft005",
        "没拍好的那条",
        "private",
        "2026-11-27T09:00:00Z",
        2,
        0,
        0,
        0,
        0.0,
    ),
    (
        "vid_micro006",
        "便宜麦克风能用吗",
        "public",
        "2026-11-20T09:00:00Z",
        21655,
        1904,
        311,
        228,
        57.1,
    ),
];

/// 视频接口不保证按请求的次序回：这里倒着给，读的一方要按上传列表的次序排。
fn videos(ids: &str) -> Value {
    let items: Vec<Value> = VIDEOS
        .iter()
        .rev()
        .filter(|v| ids.contains(v.0))
        .map(|v| {
            let mut statistics = json!({"viewCount": v.4.to_string(), "likeCount": v.5.to_string(), "commentCount": v.6.to_string()});
            // 关掉评论的视频不给评论数。
            if v.0 == "vid_shots003" {
                statistics.as_object_mut().unwrap().remove("commentCount");
            }
            json!({
                "id": v.0,
                "snippet": {"title": v.1, "publishedAt": v.3},
                "status": {"privacyStatus": v.2},
                "statistics": statistics,
            })
        })
        .collect();
    json!({"items": items})
}
