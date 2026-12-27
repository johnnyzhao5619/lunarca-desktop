//! 连接 → 看数据 → 断开的整条路径，对着假的 Google 跑（TDD-12 §2.3 的每一条规矩一个用例）。

#[path = "support/fake_google.rs"]
mod fake_google;

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fake_google::{FakeGoogle, READ, WATCH};
use luna_youtube::{
    ClientIdentity, Endpoints, Host, YouTube, YouTubeChannel, YouTubeConnect, YouTubeDisconnect,
    YouTubeProblem, YouTubeVisibility,
};

#[derive(Default)]
struct TestHost {
    token: Mutex<Option<String>>,
    strict_local: AtomicBool,
    disabled: AtomicBool,
    /// 保险箱读不出令牌时给什么：锁着是 `Err`，主密钥换过是 `Ok(None)`。条目都还在。
    unreadable: Mutex<Option<Result<Option<String>, String>>>,
}

impl Host for TestHost {
    fn strict_local(&self) -> bool {
        self.strict_local.load(Ordering::SeqCst)
    }
    fn enabled(&self) -> bool {
        !self.disabled.load(Ordering::SeqCst)
    }
    fn has_token(&self) -> bool {
        self.token.lock().unwrap().is_some()
    }
    fn read_token(&self) -> Result<Option<String>, String> {
        match self.unreadable.lock().unwrap().clone() {
            Some(answer) => answer,
            None => Ok(self.token.lock().unwrap().clone()),
        }
    }
    fn write_token(&self, token: &str) -> Result<(), String> {
        *self.token.lock().unwrap() = Some(token.to_owned());
        Ok(())
    }
    fn delete_token(&self) -> Result<(), String> {
        *self.token.lock().unwrap() = None;
        Ok(())
    }
}

struct Rig {
    google: FakeGoogle,
    host: Arc<TestHost>,
    youtube: Arc<YouTube>,
    dir: tempfile::TempDir,
    /// 用户在浏览器里答复过几次（应用据此回到前台）。
    answered: AtomicUsize,
}

impl Rig {
    async fn new() -> Self {
        let google = FakeGoogle::start(0).await;
        let host = Arc::new(TestHost::default());
        let dir = tempfile::tempdir().unwrap();
        let youtube = Arc::new(YouTube::new(
            ClientIdentity {
                id: "client-1".into(),
                secret: None,
            },
            Endpoints::under(&google.base),
            dir.path(),
            Arc::clone(&host) as Arc<dyn Host>,
        ));
        Self {
            google,
            host,
            youtube,
            dir,
            answered: AtomicUsize::new(0),
        }
    }

    async fn connected() -> Self {
        let rig = Self::new().await;
        assert_eq!(rig.connect("&code=code-1").await, YouTubeConnect::Connected);
        assert_eq!(rig.answered.load(Ordering::SeqCst), 1);
        rig.google.requests.lock().unwrap().clear();
        rig
    }

    /// 走一遍连接；`answer` 是浏览器回跳时带的参数（`state` 自动带上）。
    async fn connect(&self, answer: &'static str) -> YouTubeConnect {
        self.youtube
            .connect(
                "可以回到 Lunarca 了",
                |url| {
                    tokio::spawn(browser(url.to_owned(), answer));
                    true
                },
                || {
                    self.answered.fetch_add(1, Ordering::SeqCst);
                },
            )
            .await
    }

    fn file(&self) -> PathBuf {
        self.dir.path().join("youtube-channel.json")
    }

    /// 什么都没留下：没有令牌，也没有数据文件。
    fn assert_nothing_left(&self) {
        assert!(!self.host.has_token());
        assert!(!self.file().exists());
    }

    /// 把缓存的取回时间往前拨。
    fn age_by(&self, ms: f64) {
        let mut cached: YouTubeChannel =
            serde_json::from_slice(&std::fs::read(self.file()).unwrap()).unwrap();
        cached.fetched_ms -= ms;
        std::fs::write(self.file(), serde_json::to_vec(&cached).unwrap()).unwrap();
    }
}

const HOUR: f64 = 3_600_000.0;

/// 扮演系统浏览器：从授权地址里取出回跳地址与 state，带着答案访问它。
async fn browser(url: String, answer: &str) -> (u16, String) {
    let url = reqwest::Url::parse(&url).unwrap();
    let get = |name: &str| {
        let pair = url.query_pairs().find(|(key, _)| key == name);
        pair.unwrap().1.into_owned()
    };
    let back = format!("{}/?state={}{answer}", get("redirect_uri"), get("state"));
    let response = reqwest::get(back).await.unwrap();
    (response.status().as_u16(), response.text().await.unwrap())
}

#[tokio::test]
async fn connecting_stores_the_token_and_one_snapshot() {
    let rig = Rig::new().await;
    assert_eq!(rig.connect("&code=code-1").await, YouTubeConnect::Connected);

    assert_eq!(rig.host.read_token().unwrap().as_deref(), Some("refresh-1"));
    let status = rig.youtube.status();
    assert!(status.connected && !status.due);
    let channel = status.channel.unwrap();
    assert_eq!(channel.title, "周五剪片");
    assert_eq!(channel.url, "https://www.youtube.com/channel/UC_demo_main");
    assert_eq!(channel.subscribers, Some(12_800.0));
    assert_eq!(channel.views, 1_284_306.0);
    assert_eq!(channel.video_count, 46.0);
    assert!(channel.watch_time);

    // 次序照上传列表，不照视频接口回的次序。
    let titles: Vec<&str> = channel.videos.iter().map(|v| v.title.as_str()).collect();
    assert_eq!(titles[0], "八秒看完的周报怎么写");
    assert_eq!(titles[5], "便宜麦克风能用吗");
    let first = &channel.videos[0];
    assert_eq!(first.url, "https://www.youtube.com/watch?v=vid_weekly01");
    assert_eq!(first.views, Some(8412.0));
    assert_eq!(first.avg_view_seconds, Some(192.0));
    assert_eq!(first.avg_view_percent, Some(61.2));
    // 没给的留空，不当 0：关掉评论的那条、播放太少的那条。
    assert_eq!(channel.videos[2].comments, None);
    assert_eq!(channel.videos[4].visibility, YouTubeVisibility::Private);
    assert_eq!(channel.videos[4].avg_view_seconds, None);

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = std::fs::metadata(rig.file()).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    // 令牌不进数据文件。
    let on_disk = std::fs::read_to_string(rig.file()).unwrap();
    assert!(!on_disk.contains("refresh-1") && !on_disk.contains("access-1"));
    assert!(rig.google.seen("GET /youtube/v3/search").is_empty());
}

#[tokio::test]
async fn the_code_is_exchanged_with_pkce_and_the_same_redirect_address() {
    let rig = Rig::new().await;
    let opened = Arc::new(Mutex::new(String::new()));
    let seen = Arc::clone(&opened);
    let outcome = rig
        .youtube
        .connect(
            "回来吧",
            move |url| {
                *seen.lock().unwrap() = url.to_owned();
                tokio::spawn(browser(url.to_owned(), "&code=code-1"));
                true
            },
            || (),
        )
        .await;
    assert_eq!(outcome, YouTubeConnect::Connected);

    let url = reqwest::Url::parse(&opened.lock().unwrap()).unwrap();
    let query: std::collections::HashMap<String, String> = url.query_pairs().into_owned().collect();
    assert_eq!(query["scope"], format!("{READ} {WATCH}"));
    assert_eq!(query["code_challenge_method"], "S256");
    assert_eq!(query["response_type"], "code");
    assert!(query["redirect_uri"].starts_with("http://127.0.0.1:"));

    let exchange = &rig.google.seen("POST /token")[0];
    let form = reqwest::Url::parse(&format!(
        "http://x/?{}",
        exchange.rsplit(' ').next().unwrap()
    ));
    let form: std::collections::HashMap<String, String> =
        form.unwrap().query_pairs().into_owned().collect();
    assert_eq!(form["redirect_uri"], query["redirect_uri"]);
    assert_eq!(form["code"], "code-1");
    assert!(form["code_verifier"].len() >= 43);
    assert_ne!(form["code_verifier"], query["code_challenge"]);
}

#[tokio::test]
async fn a_wrong_state_is_refused_and_the_right_one_still_lands() {
    let rig = Rig::new().await;
    let refused = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&refused);
    let outcome = rig
        .youtube
        .connect(
            "可以回到 Lunarca 了",
            move |url| {
                let url = url.to_owned();
                tokio::spawn(async move {
                    let port = reqwest::Url::parse(&url).unwrap();
                    let back = port
                        .query_pairs()
                        .find(|(k, _)| k == "redirect_uri")
                        .unwrap()
                        .1
                        .into_owned();
                    // 浏览器会预先连上来却什么都不发；它不能挡住后面的。
                    let _idle = tokio::net::TcpStream::connect(back.trim_start_matches("http://"))
                        .await
                        .unwrap();
                    let forged = reqwest::get(format!("{back}/?state=guess&code=evil"))
                        .await
                        .unwrap();
                    *seen.lock().unwrap() = Some(forged.status().as_u16());
                    let (status, page) = browser(url, "&code=code-1").await;
                    assert_eq!(status, 200);
                    assert!(page.contains("可以回到 Lunarca 了"));
                });
                true
            },
            || (),
        )
        .await;
    assert_eq!(outcome, YouTubeConnect::Connected);
    assert_eq!(*refused.lock().unwrap(), Some(404));
    assert!(rig
        .google
        .seen("POST /token")
        .iter()
        .all(|r| !r.contains("evil")));
}

#[tokio::test]
async fn refusing_or_cancelling_leaves_nothing() {
    let rig = Rig::new().await;
    assert_eq!(
        rig.connect("&error=access_denied").await,
        YouTubeConnect::Cancelled
    );
    rig.assert_nothing_left();
    assert_eq!(rig.answered.load(Ordering::SeqCst), 1);

    // 在应用里取消时人就在应用里，没有「回来」这回事。
    let youtube = Arc::clone(&rig.youtube);
    let waiting = tokio::spawn(async move {
        let answered = || panic!("没人在浏览器里答复");
        youtube.connect("x", |_| true, answered).await
    });
    while rig.youtube.reopen_url().is_none() {
        tokio::task::yield_now().await;
    }
    let url = rig.youtube.reopen_url().unwrap();
    rig.youtube.cancel_connect().await;
    assert_eq!(waiting.await.unwrap(), YouTubeConnect::Cancelled);
    assert!(rig.youtube.reopen_url().is_none());
    // 监听也关了：迟到的回跳没有人接。
    let url = reqwest::Url::parse(&url).unwrap();
    let back = url
        .query_pairs()
        .find(|(k, _)| k == "redirect_uri")
        .unwrap()
        .1
        .into_owned();
    assert!(reqwest::get(back).await.is_err());
    rig.assert_nothing_left();
    assert!(rig.google.seen("POST /token").is_empty());
}

#[tokio::test]
async fn without_the_channel_scope_the_grant_is_revoked() {
    let rig = Rig::new().await;
    rig.google.set(|k| k.scope = WATCH.into());
    assert_eq!(rig.connect("&code=code-1").await, YouTubeConnect::Cancelled);
    rig.assert_nothing_left();
    assert_eq!(rig.google.seen("POST /revoke").len(), 1);
    assert!(rig.google.seen("GET /youtube").is_empty());
}

#[tokio::test]
async fn without_the_watch_time_scope_it_connects_and_skips_that_report() {
    let rig = Rig::new().await;
    rig.google.set(|k| k.scope = READ.into());
    assert_eq!(rig.connect("&code=code-1").await, YouTubeConnect::Connected);
    let channel = rig.youtube.status().channel.unwrap();
    assert!(!channel.watch_time);
    assert!(rig.google.seen("GET /v2/reports").is_empty());
}

#[tokio::test]
async fn several_channels_ask_first_and_store_only_after_the_choice() {
    let rig = Rig::new().await;
    rig.google
        .set(|k| k.channels.push(("UC_demo_side", "周五剪片 · 花絮")));
    let YouTubeConnect::Choose { channels } = rig.connect("&code=code-1").await else {
        panic!("expected a choice");
    };
    assert_eq!(channels[1].title, "周五剪片 · 花絮");
    rig.assert_nothing_left();

    assert_eq!(
        rig.youtube.choose_channel("UC_demo_side").await,
        YouTubeConnect::Connected
    );
    assert_eq!(rig.youtube.status().channel.unwrap().id, "UC_demo_side");
    // 之后刷新的还是选中的那一个。
    let refreshed = rig.youtube.refresh().await;
    assert_eq!(refreshed.problem, None);
    assert_eq!(refreshed.channel.unwrap().id, "UC_demo_side");
}

#[tokio::test]
async fn walking_away_from_the_choice_revokes_the_grant() {
    let rig = Rig::new().await;
    rig.google
        .set(|k| k.channels.push(("UC_demo_side", "周五剪片 · 花絮")));
    let _ = rig.connect("&code=code-1").await;
    rig.youtube.cancel_connect().await;
    rig.assert_nothing_left();
    assert_eq!(rig.google.seen("POST /revoke").len(), 1);
    assert_eq!(
        rig.youtube.choose_channel("UC_demo_side").await,
        YouTubeConnect::Cancelled
    );
}

#[tokio::test]
async fn an_account_without_a_channel_leaves_nothing() {
    let rig = Rig::new().await;
    rig.google.set(|k| k.channels.clear());
    assert_eq!(rig.connect("&code=code-1").await, YouTubeConnect::NoChannel);
    rig.assert_nothing_left();
    assert_eq!(rig.google.seen("POST /revoke").len(), 1);
}

#[tokio::test]
async fn a_failed_first_read_leaves_nothing() {
    let rig = Rig::new().await;
    rig.google.set(|k| k.quota_exceeded = true);
    let outcome = rig.connect("&code=code-1").await;
    assert!(matches!(
        outcome,
        YouTubeConnect::Failed {
            problem: YouTubeProblem::Quota { .. }
        }
    ));
    rig.assert_nothing_left();
}

#[tokio::test]
async fn numbers_older_than_six_hours_are_due_for_a_refresh() {
    let rig = Rig::connected().await;
    rig.age_by(5.0 * HOUR);
    assert!(!rig.youtube.status().due);
    rig.age_by(2.0 * HOUR);
    assert!(rig.youtube.status().due);
    rig.host.strict_local.store(true, Ordering::SeqCst);
    assert!(!rig.youtube.status().due, "严格本地下不自动去取");
}

#[tokio::test]
async fn a_revoked_grant_removes_the_token_and_the_numbers() {
    let rig = Rig::connected().await;
    rig.google.set(|k| {
        k.invalid_grant = true;
        k.unauthorized_once = true;
    });
    let refreshed = rig.youtube.refresh().await;
    assert_eq!(refreshed.problem, Some(YouTubeProblem::Revoked));
    assert_eq!(refreshed.channel, None);
    rig.assert_nothing_left();
}

#[tokio::test]
async fn an_expired_short_token_is_renewed_once() {
    let rig = Rig::connected().await;
    rig.google.set(|k| k.unauthorized_once = true);
    assert_eq!(rig.youtube.refresh().await.problem, None);
    assert_eq!(rig.google.seen("POST /token").len(), 1);
}

#[tokio::test]
async fn a_failed_refresh_keeps_the_last_numbers() {
    let rig = Rig::connected().await;
    rig.age_by(7.0 * HOUR);
    let before = rig.youtube.status().channel.unwrap();
    rig.google
        .set(|k| k.redirect_to = Some("http://127.0.0.1:9/".into()));
    let refreshed = rig.youtube.refresh().await;
    assert_eq!(refreshed.problem, Some(YouTubeProblem::Failed));
    assert_eq!(refreshed.channel.unwrap(), before);
    assert!(rig.host.has_token());
}

#[tokio::test]
async fn redirects_are_not_followed() {
    let rig = Rig::connected().await;
    let elsewhere = FakeGoogle::start(0).await;
    let to = format!("{}/stolen", elsewhere.base);
    rig.google.set(|k| k.redirect_to = Some(to));
    assert_eq!(
        rig.youtube.refresh().await.problem,
        Some(YouTubeProblem::Failed)
    );
    assert!(elsewhere.seen("").is_empty());
}

#[tokio::test]
async fn once_the_quota_is_gone_it_stops_asking() {
    let rig = Rig::connected().await;
    rig.google.set(|k| k.quota_exceeded = true);
    let Some(YouTubeProblem::Quota { resumes_ms }) = rig.youtube.refresh().await.problem else {
        panic!("expected a quota problem");
    };
    #[allow(clippy::cast_precision_loss)]
    let now = chrono::Utc::now().timestamp_millis() as f64;
    assert!(resumes_ms > now && resumes_ms <= now + 25.0 * HOUR);
    let asked = rig.google.seen("").len();
    assert!(matches!(
        rig.youtube.refresh().await.problem,
        Some(YouTubeProblem::Quota { .. })
    ));
    assert_eq!(rig.google.seen("").len(), asked);
    rig.age_by(7.0 * HOUR);
    assert!(!rig.youtube.status().due);
}

#[tokio::test]
async fn watch_time_falls_back_and_never_costs_the_other_columns() {
    let rig = Rig::connected().await;
    rig.google.set(|k| k.reject_video_filter = true);
    let channel = rig.youtube.refresh().await.channel.unwrap();
    assert_eq!(channel.videos[0].avg_view_seconds, Some(192.0));
    let asked = rig.google.seen("GET /v2/reports");
    assert!(asked[0].contains("filters=") && !asked[1].contains("filters="));

    rig.google.set(|k| k.analytics_down = true);
    let refreshed = rig.youtube.refresh().await;
    assert_eq!(refreshed.problem, None);
    let channel = refreshed.channel.unwrap();
    assert_eq!(channel.videos[0].views, Some(8412.0));
    assert_eq!(channel.videos[0].avg_view_seconds, None);
    assert!(channel.watch_time, "列还在，只是这一次没取到");
}

#[tokio::test]
async fn strict_local_and_a_paused_app_send_nothing() {
    let rig = Rig::connected().await;
    rig.host.strict_local.store(true, Ordering::SeqCst);
    let refreshed = rig.youtube.refresh().await;
    assert_eq!(refreshed.problem, Some(YouTubeProblem::StrictLocal));
    assert!(refreshed.channel.is_some());
    assert_eq!(
        rig.youtube.disconnect(false).await,
        YouTubeDisconnect::Unreachable
    );
    assert!(rig.host.has_token() && rig.file().exists());

    rig.host.strict_local.store(false, Ordering::SeqCst);
    rig.host.disabled.store(true, Ordering::SeqCst);
    assert_eq!(
        rig.youtube.refresh().await.problem,
        Some(YouTubeProblem::Failed)
    );
    assert!(rig.google.seen("").is_empty());
}

#[tokio::test]
async fn strict_local_refuses_to_start_connecting() {
    let rig = Rig::new().await;
    rig.host.strict_local.store(true, Ordering::SeqCst);
    let outcome = rig
        .youtube
        .connect("x", |_| panic!("不该打开浏览器"), || ())
        .await;
    assert_eq!(
        outcome,
        YouTubeConnect::Failed {
            problem: YouTubeProblem::StrictLocal
        }
    );
}

#[tokio::test]
async fn disconnecting_revokes_then_deletes() {
    let rig = Rig::connected().await;
    assert_eq!(rig.youtube.disconnect(false).await, YouTubeDisconnect::Done);
    assert!(rig.google.seen("POST /revoke")[0].contains("token=refresh-1"));
    rig.assert_nothing_left();
    assert!(!rig.youtube.status().connected);

    // Google 说令牌已经无效，也算断开了。
    let rig = Rig::connected().await;
    rig.google
        .set(|k| k.revoke = (400, r#"{"error":"invalid_token"}"#));
    assert_eq!(rig.youtube.disconnect(false).await, YouTubeDisconnect::Done);
    rig.assert_nothing_left();
}

#[tokio::test]
async fn when_the_revocation_cannot_be_sent_the_user_decides() {
    let rig = Rig::connected().await;
    rig.google.set(|k| k.revoke = (503, "{}"));
    assert_eq!(
        rig.youtube.disconnect(false).await,
        YouTubeDisconnect::Unreachable
    );
    assert!(rig.host.has_token() && rig.file().exists());
    // 以后再断开：照常能用。
    assert_eq!(rig.youtube.refresh().await.problem, None);

    rig.google.requests.lock().unwrap().clear();
    assert_eq!(rig.youtube.disconnect(true).await, YouTubeDisconnect::Done);
    rig.assert_nothing_left();
    assert!(rig.google.seen("").is_empty());
}

/// 令牌读不出来就撤销不了：不能说成已断开，也不能让用户没路可走。
#[tokio::test]
async fn a_token_that_cannot_be_read_is_not_reported_as_revoked() {
    for unreadable in [Err("locked".to_owned()), Ok(None)] {
        let rig = Rig::connected().await;
        *rig.host.unreadable.lock().unwrap() = Some(unreadable);
        assert_eq!(
            rig.youtube.disconnect(false).await,
            YouTubeDisconnect::Unreachable
        );
        assert!(rig.host.has_token() && rig.file().exists());
        assert_eq!(rig.youtube.disconnect(true).await, YouTubeDisconnect::Done);
        rig.assert_nothing_left();
        assert!(rig.google.seen("").is_empty());
    }
}

#[tokio::test]
async fn a_late_answer_after_disconnecting_is_dropped() {
    let rig = Rig::connected().await;
    let hold = Arc::new(tokio::sync::Notify::new());
    rig.google.set(|k| k.hold = Some(Arc::clone(&hold)));
    let youtube = Arc::clone(&rig.youtube);
    let refreshing = tokio::spawn(async move { youtube.refresh().await });
    while rig.google.seen("GET /youtube/v3/channels").is_empty() {
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert_eq!(rig.youtube.disconnect(true).await, YouTubeDisconnect::Done);
    rig.google.set(|k| k.hold = None);
    hold.notify_one();
    let refreshed = refreshing.await.unwrap();
    assert_eq!(refreshed.problem, Some(YouTubeProblem::Cancelled));
    assert_eq!(refreshed.channel, None);
    rig.assert_nothing_left();
}

#[tokio::test]
async fn numbers_not_refreshed_for_thirty_days_are_deleted() {
    let rig = Rig::connected().await;
    rig.age_by(29.0 * 24.0 * HOUR);
    rig.youtube.sweep();
    assert!(rig.file().exists());
    rig.age_by(2.0 * 24.0 * HOUR);
    rig.youtube.sweep();
    assert!(!rig.file().exists());
    // 授权还在：再打开就重新取。
    let status = rig.youtube.status();
    assert!(status.connected && status.due && status.channel.is_none());
    assert_eq!(
        rig.youtube.refresh().await.channel.unwrap().title,
        "周五剪片"
    );
}

#[tokio::test]
async fn numbers_without_a_token_do_not_survive_a_sweep() {
    let rig = Rig::connected().await;
    rig.host.delete_token().unwrap();
    rig.youtube.sweep();
    rig.assert_nothing_left();
}

#[tokio::test]
async fn after_the_purge_an_ambiguous_account_asks_again() {
    let rig = Rig::connected().await;
    std::fs::remove_file(rig.file()).unwrap();
    rig.google
        .set(|k| k.channels.push(("UC_demo_side", "周五剪片 · 花絮")));
    let Some(YouTubeProblem::Choose { channels }) = rig.youtube.refresh().await.problem else {
        panic!("expected a choice");
    };
    assert_eq!(channels.len(), 2);
    assert_eq!(
        rig.youtube.choose_channel("UC_demo_main").await,
        YouTubeConnect::Connected
    );
    assert_eq!(rig.youtube.status().channel.unwrap().id, "UC_demo_main");
}

/// 只是在重新认频道：没认成也不能把原来的连接弄丢。
#[tokio::test]
async fn failing_to_choose_again_keeps_the_connection() {
    let rig = Rig::connected().await;
    std::fs::remove_file(rig.file()).unwrap();
    rig.google
        .set(|k| k.channels.push(("UC_demo_side", "周五剪片 · 花絮")));
    let asked = rig.youtube.refresh().await.problem;
    assert!(matches!(asked, Some(YouTubeProblem::Choose { .. })));
    // 文件名被一个文件夹占着：数字存不下。
    std::fs::create_dir(rig.file()).unwrap();
    assert!(matches!(
        rig.youtube.choose_channel("UC_demo_main").await,
        YouTubeConnect::Failed { .. }
    ));
    assert!(rig.host.has_token());
    assert!(rig.google.seen("POST /revoke").is_empty());
}

#[tokio::test]
async fn disconnecting_also_withdraws_an_open_choice() {
    let rig = Rig::connected().await;
    std::fs::remove_file(rig.file()).unwrap();
    rig.google
        .set(|k| k.channels.push(("UC_demo_side", "周五剪片 · 花絮")));
    let asked = rig.youtube.refresh().await.problem;
    assert!(matches!(asked, Some(YouTubeProblem::Choose { .. })));
    assert_eq!(rig.youtube.disconnect(true).await, YouTubeDisconnect::Done);
    assert_eq!(
        rig.youtube.choose_channel("UC_demo_main").await,
        YouTubeConnect::Cancelled
    );
    rig.assert_nothing_left();
}
