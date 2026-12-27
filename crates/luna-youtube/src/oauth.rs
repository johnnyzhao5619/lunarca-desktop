//! 系统浏览器授权（TDD-12 §2.3）：PKCE（S256）+ `127.0.0.1` 上的一次性监听。

use std::time::{Duration, Instant};

use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine as _;
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc;

const READ_SCOPE: &str = "https://www.googleapis.com/auth/youtube.readonly";
const WATCH_TIME_SCOPE: &str = "https://www.googleapis.com/auth/yt-analytics.readonly";
/// 回跳请求头的上限，与一条连接最多等多久。
const REQUEST_LIMIT: usize = 16 * 1024;
const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
/// 短期令牌提前这么久换新，免得发出去时刚好过期。
const EXPIRY_MARGIN: Duration = Duration::from_secs(60);

/// Lunarca 在 Google 那边的身份。官方构建时注入，源码里没有（ADR-196 ⑧）。
#[derive(Clone)]
pub struct ClientIdentity {
    pub id: String,
    pub secret: Option<String>,
}

impl ClientIdentity {
    /// 构建时注入的那一份；没有就整项功能不出现。
    #[must_use]
    pub fn official() -> Option<Self> {
        let filled = |value: Option<&str>| value.filter(|v| !v.is_empty()).map(str::to_owned);
        Some(Self {
            id: filled(option_env!("LUNARCA_YOUTUBE_CLIENT_ID"))?,
            secret: filled(option_env!("LUNARCA_YOUTUBE_CLIENT_SECRET")),
        })
    }

    fn sign<'a>(&'a self, form: &mut Vec<(&'a str, &'a str)>) {
        form.push(("client_id", &self.id));
        if let Some(secret) = &self.secret {
            form.push(("client_secret", secret));
        }
    }
}

/// 全部联网地址；除此之外哪里都不去。
#[derive(Clone)]
pub struct Endpoints {
    authorize: String,
    token: String,
    revoke: String,
    pub(crate) data: String,
    pub(crate) reports: String,
}

impl Endpoints {
    #[must_use]
    pub fn google() -> Self {
        Self {
            authorize: "https://accounts.google.com/o/oauth2/v2/auth".into(),
            token: "https://oauth2.googleapis.com/token".into(),
            revoke: "https://oauth2.googleapis.com/revoke".into(),
            data: "https://www.googleapis.com/youtube/v3".into(),
            reports: "https://youtubeanalytics.googleapis.com/v2/reports".into(),
        }
    }

    /// 测试与开发用的假 Google（`tests/support/fake_google.rs`）。
    #[must_use]
    pub fn under(base: &str) -> Self {
        Self {
            authorize: format!("{base}/auth"),
            token: format!("{base}/token"),
            revoke: format!("{base}/revoke"),
            data: format!("{base}/youtube/v3"),
            reports: format!("{base}/v2/reports"),
        }
    }
}

/// 短期令牌，只在内存里。
#[derive(Clone)]
pub(crate) struct Access {
    pub(crate) token: String,
    /// 用户给了观看时长的权限。
    pub(crate) watch_time: bool,
    expires: Instant,
}

impl Access {
    pub(crate) fn alive(&self) -> bool {
        Instant::now() < self.expires
    }
}

/// 换来的一整份授权。
pub(crate) struct Grant {
    pub(crate) refresh: Option<String>,
    pub(crate) access: Access,
    /// 有没有看频道的权限；没有就按没授权处理。
    pub(crate) can_read: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum TokenError {
    /// 刷新令牌被撤销或失效（`invalid_grant`）。
    Revoked,
    Failed,
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    expires_in: u64,
    refresh_token: Option<String>,
    #[serde(default)]
    scope: String,
}

#[derive(Deserialize)]
struct ErrorReply {
    #[serde(default)]
    error: String,
}

/// 与 Google 的授权端说话的那一半。
pub(crate) struct Oauth {
    pub(crate) client: ClientIdentity,
    pub(crate) endpoints: Endpoints,
    pub(crate) http: reqwest::Client,
}

impl Oauth {
    pub(crate) async fn exchange(
        &self,
        code: &str,
        verifier: &str,
        redirect: &str,
    ) -> Result<Grant, TokenError> {
        self.token(vec![
            ("grant_type", "authorization_code"),
            ("code", code),
            ("code_verifier", verifier),
            ("redirect_uri", redirect),
        ])
        .await
    }

    pub(crate) async fn renew(&self, refresh: &str) -> Result<Grant, TokenError> {
        self.token(vec![
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh),
        ])
        .await
    }

    async fn token<'a>(&'a self, mut form: Vec<(&'a str, &'a str)>) -> Result<Grant, TokenError> {
        self.client.sign(&mut form);
        let request = self.http.post(&self.endpoints.token).form(&form).send();
        let response = request.await.map_err(|err| {
            log_unreachable("token", err);
            TokenError::Failed
        })?;
        let status = response.status();
        if !status.is_success() {
            let error = response.json::<ErrorReply>().await.map(|e| e.error);
            if error.is_ok_and(|e| e == "invalid_grant") {
                return Err(TokenError::Revoked);
            }
            eprintln!("[youtube] token request refused status={status}");
            return Err(TokenError::Failed);
        }
        let reply: TokenReply = response.json().await.map_err(|_| TokenError::Failed)?;
        let granted = |scope: &str| reply.scope.split(' ').any(|s| s == scope);
        let lifetime = Duration::from_secs(reply.expires_in).saturating_sub(EXPIRY_MARGIN);
        Ok(Grant {
            can_read: granted(READ_SCOPE),
            access: Access {
                watch_time: granted(WATCH_TIME_SCOPE),
                expires: Instant::now() + lifetime,
                token: reply.access_token,
            },
            refresh: reply.refresh_token,
        })
    }

    /// 撤销授权；Google 说它已经无效也算成功。`false` = 没送到。
    pub(crate) async fn revoke(&self, token: &str) -> bool {
        let request = self.http.post(&self.endpoints.revoke);
        match request.form(&[("token", token)]).send().await {
            Ok(response) if response.status().is_success() => true,
            Ok(response) => {
                let status = response.status();
                let error = response.json::<ErrorReply>().await.map(|e| e.error);
                let gone = error.is_ok_and(|e| e == "invalid_token");
                if !gone {
                    eprintln!("[youtube] revoke refused status={status}");
                }
                gone
            }
            Err(err) => {
                log_unreachable("revoke", err);
                false
            }
        }
    }
}

/// 只记步骤与错误种类：地址里带着频道与视频编号。
pub(crate) fn log_unreachable(step: &str, err: reqwest::Error) {
    eprintln!("[youtube] {step} unreachable: {}", err.without_url());
}

/// 一次授权的全部一次性材料。
pub(crate) struct Attempt {
    listener: TcpListener,
    pub(crate) redirect: String,
    pub(crate) verifier: String,
    state: String,
}

pub(crate) enum Callback {
    Code(String),
    Denied,
}

impl Attempt {
    pub(crate) async fn start() -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let redirect = format!("http://{}", listener.local_addr()?);
        Ok(Self {
            listener,
            redirect,
            verifier: random_token(),
            state: random_token(),
        })
    }

    /// 浏览器要打开的授权页。总让用户挑账号：「换个账号」与重新连接都要能换。
    pub(crate) fn authorize_url(&self, oauth: &Oauth) -> Option<String> {
        let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(self.verifier.as_bytes()));
        let scope = format!("{READ_SCOPE} {WATCH_TIME_SCOPE}");
        Url::parse_with_params(
            &oauth.endpoints.authorize,
            [
                ("client_id", oauth.client.id.as_str()),
                ("redirect_uri", &self.redirect),
                ("response_type", "code"),
                ("scope", &scope),
                ("state", &self.state),
                ("code_challenge", &challenge),
                ("code_challenge_method", "S256"),
                ("prompt", "select_account"),
            ],
        )
        .ok()
        .map(Into::into)
    }

    /// 等那一次 `state` 相符的回跳；返回时监听已关。别的请求一律 404，不打断等待。
    pub(crate) async fn wait(&self, page: &str) -> Callback {
        let (found, mut arrived) = mpsc::channel(1);
        // 浏览器会预先连上来却不发请求，所以逐条各自处理；`JoinSet` 随本函数结束一并收掉。
        let mut open = tokio::task::JoinSet::new();
        loop {
            tokio::select! {
                Some(callback) = arrived.recv() => return callback,
                accepted = self.listener.accept() => {
                    let Ok((stream, _)) = accepted else { continue };
                    let (state, page, found) = (self.state.clone(), page.to_owned(), found.clone());
                    open.spawn(async move {
                        let answer = tokio::time::timeout(REQUEST_TIMEOUT, receive(stream, &state, &page));
                        if let Ok(Some(callback)) = answer.await {
                            let _ = found.send(callback).await;
                        }
                    });
                }
            }
        }
    }
}

/// 244 位随机的十六进制串（64 字，落在 PKCE 要求的 43–128 之间）。
fn random_token() -> String {
    let half = || uuid::Uuid::new_v4().simple().to_string();
    half() + &half()
}

async fn receive(mut stream: TcpStream, state: &str, page: &str) -> Option<Callback> {
    let mut raw = Vec::new();
    let mut chunk = [0_u8; 2048];
    while !raw.windows(4).any(|w| w == b"\r\n\r\n") {
        let read = stream.read(&mut chunk).await.ok()?;
        if read == 0 || raw.len() + read > REQUEST_LIMIT {
            return None;
        }
        raw.extend_from_slice(&chunk[..read]);
    }
    let callback = parse_callback(&String::from_utf8_lossy(&raw), state);
    let (status, body) = match &callback {
        Some(_) => (
            "200 OK",
            format!("<!doctype html><title>Lunarca</title><p>{page}</p>"),
        ),
        None => ("404 Not Found", String::new()),
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
         Cache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.write_all(reply.as_bytes()).await;
    let _ = stream.shutdown().await;
    callback
}

/// 请求行里的回跳；`state` 不符、路径不对、没带结果的都不算。
fn parse_callback(request: &str, state: &str) -> Option<Callback> {
    let target = request.strip_prefix("GET ")?.split(' ').next()?;
    let url = Url::parse("http://127.0.0.1").ok()?.join(target).ok()?;
    let get = |name: &str| {
        url.query_pairs()
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.into_owned())
    };
    if url.path() != "/" || get("state")? != state {
        return None;
    }
    match get("code") {
        Some(code) => Some(Callback::Code(code)),
        None => get("error").map(|_| Callback::Denied),
    }
}
