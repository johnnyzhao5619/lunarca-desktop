//! 一个频道的连接：授权 → 取数 → 限时缓存 → 断开（TDD-12 §2.3）。
//!
//! **世代**是断开的地基：断开、取消、重新开始都先让它加一；每次请求前后都比一次，落盘时在同一把
//! 锁里再比一次，所以晚到的回答写不进任何地方。

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use chrono::Utc;
use tokio::sync::oneshot;

use crate::api::{millis, quota_resets, ChannelItem, Fault, Reader};
use crate::model::{
    YouTubeChannel, YouTubeChannelRef, YouTubeConnect, YouTubeDisconnect, YouTubeProblem,
    YouTubeRefresh, YouTubeStatus,
};
use crate::oauth::{Access, Attempt, Callback, ClientIdentity, Endpoints, Oauth, TokenError};

const FILE: &str = "youtube-channel.json";
/// 等浏览器里点同意最多多久。
const CONSENT_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const HTTP_TIMEOUT: Duration = Duration::from_secs(20);
/// 打开页面时，数字超过多久才自动刷新。
const STALE_MS: f64 = 6.0 * 3_600_000.0;
/// YouTube 的规定：没刷新的数据最多留 30 天。
const KEEP_MS: f64 = 30.0 * 24.0 * 3_600_000.0;

/// 宿主给的东西：联网许可，与存在本机保险箱里的长期令牌。
///
/// 读写令牌可能停在系统的授权框上，本 crate 只在阻塞线程上调它们。
pub trait Host: Send + Sync + 'static {
    /// 严格本地模式开着。
    fn strict_local(&self) -> bool;
    /// 「创作」生效（暂时停用 = 不联网，授权与数字留着）。
    fn enabled(&self) -> bool;
    /// 有没有存着的令牌；不读它的值。
    fn has_token(&self) -> bool;
    /// # Errors
    /// 保险箱这会儿读不了。
    fn read_token(&self) -> Result<Option<String>, String>;
    /// # Errors
    /// 保险箱写不进。
    fn write_token(&self, token: &str) -> Result<(), String>;
    /// # Errors
    /// 保险箱写不进。
    fn delete_token(&self) -> Result<(), String>;
}

#[derive(Default)]
struct State {
    generation: u64,
    access: Option<Access>,
    waiting: Option<Waiting>,
    pending: Option<Pending>,
    // shortcut: 只在内存里记；重启应用会多问一次才知道额度用完了。要省下这一次再落盘。
    quota_resumes_ms: Option<f64>,
}

/// 正等着浏览器回跳。
struct Waiting {
    url: String,
    cancel: oneshot::Sender<()>,
}

/// 授权到手、还等着用户选频道；这时保险箱里什么都没有。
struct Pending {
    refresh: String,
    access: Access,
    channels: Vec<ChannelItem>,
}

enum Read {
    Snapshot(YouTubeChannel),
    /// 缓存到期删掉之后，账号下有几个频道、不知道原来是哪一个。
    Ambiguous(Vec<ChannelItem>),
}

pub struct YouTube {
    oauth: Oauth,
    host: Arc<dyn Host>,
    file: PathBuf,
    state: Mutex<State>,
    /// 同一时刻只刷新一次；后来的等前一次的结果。
    refreshing: tokio::sync::Mutex<()>,
}

impl YouTube {
    /// `data_dir` 是应用数据目录，缓存文件放在它下面。
    ///
    /// # Panics
    /// TLS 后端起不来时（系统坏了；全应用的 HTTP 客户端都一样）。
    #[must_use]
    pub fn new(
        client: ClientIdentity,
        endpoints: Endpoints,
        data_dir: &Path,
        host: Arc<dyn Host>,
    ) -> Self {
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(HTTP_TIMEOUT)
            .build()
            .expect("http client");
        Self {
            oauth: Oauth {
                client,
                endpoints,
                http,
            },
            host,
            file: data_dir.join(FILE),
            state: Mutex::default(),
            refreshing: tokio::sync::Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn cached(&self) -> Option<YouTubeChannel> {
        serde_json::from_slice(&std::fs::read(&self.file).ok()?).ok()
    }

    /// 到期（30 天没刷新）、读不懂、或授权已经不在的数据，删掉。启动时、打开页面时、每满一天各一次。
    pub fn sweep(&self) {
        let _state = self.state();
        let keep = self.host.has_token()
            && self.cached().is_some_and(|c| {
                // 取绝对值：系统时间调回来以后，「未来」取的数据也不会一直留着。
                (millis(Utc::now()) - c.fetched_ms).abs() <= KEEP_MS
            });
        if !keep {
            self.delete_file();
        }
    }

    fn delete_file(&self) -> bool {
        match std::fs::remove_file(&self.file) {
            Err(err) if err.kind() != std::io::ErrorKind::NotFound => {
                eprintln!(
                    "[youtube] could not delete the cached channel: {}",
                    err.kind()
                );
                false
            }
            _ => true,
        }
    }

    /// 令牌删掉之后：短期令牌与数字一起清，并让此刻还在路上的读取作废。
    fn erase(&self) -> bool {
        let mut state = self.state();
        state.generation += 1;
        state.access = None;
        self.delete_file()
    }

    #[must_use]
    pub fn status(&self) -> YouTubeStatus {
        self.sweep();
        let connected = self.host.has_token();
        let channel = self.cached().filter(|_| connected);
        let old = channel
            .as_ref()
            .is_none_or(|c| millis(Utc::now()) - c.fetched_ms > STALE_MS);
        YouTubeStatus {
            strict_local: self.host.strict_local(),
            due: connected && old && self.allowed().is_ok(),
            connected,
            channel,
        }
    }

    /// 现在能不能向 YouTube 取数。
    fn allowed(&self) -> Result<(), YouTubeProblem> {
        if self.host.strict_local() {
            return Err(YouTubeProblem::StrictLocal);
        }
        if !self.host.enabled() {
            return Err(YouTubeProblem::Failed);
        }
        match self.state().quota_resumes_ms {
            Some(resumes_ms) if millis(Utc::now()) < resumes_ms => {
                Err(YouTubeProblem::Quota { resumes_ms })
            }
            _ => Ok(()),
        }
    }

    fn wanted(&self, generation: u64) -> bool {
        self.state().generation == generation && !self.host.strict_local() && self.host.enabled()
    }

    /// 在阻塞线程上用保险箱。
    async fn vault<T: Send + 'static>(
        &self,
        work: impl FnOnce(&dyn Host) -> Result<T, String> + Send + 'static,
    ) -> Result<T, YouTubeProblem> {
        let host = Arc::clone(&self.host);
        match tokio::task::spawn_blocking(move || work(&*host)).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(err)) => {
                eprintln!("[youtube] vault unavailable: {err}");
                Err(YouTubeProblem::Failed)
            }
            Err(_) => Err(YouTubeProblem::Failed),
        }
    }

    // ── 连接 ────────────────────────────────────────────────────────────────

    /// 打开系统浏览器授权，等到有结果为止。`page` 是回跳页上那一句；`open` 打开地址，打不开给
    /// `false`；`answered` 在用户于浏览器里同意或拒绝的那一刻调用（在应用里取消、等到超时都不调）。
    /// 只有返回 `Connected` 时本机才存了东西。
    pub async fn connect(
        &self,
        page: &str,
        open: impl FnOnce(&str) -> bool,
        answered: impl FnOnce(),
    ) -> YouTubeConnect {
        if self.host.has_token() {
            return YouTubeConnect::Connected;
        }
        match self.try_connect(page, open, answered).await {
            Ok(outcome) => outcome,
            Err(YouTubeProblem::Cancelled) => YouTubeConnect::Cancelled,
            Err(problem) => YouTubeConnect::Failed { problem },
        }
    }

    async fn try_connect(
        &self,
        page: &str,
        open: impl FnOnce(&str) -> bool,
        answered: impl FnOnce(),
    ) -> Result<YouTubeConnect, YouTubeProblem> {
        self.allowed()?;
        self.cancel_connect().await;
        let attempt = Attempt::start().await.map_err(|err| {
            eprintln!(
                "[youtube] could not listen for the redirect: {}",
                err.kind()
            );
            YouTubeProblem::Failed
        })?;
        let url = attempt
            .authorize_url(&self.oauth)
            .ok_or(YouTubeProblem::Failed)?;
        let (cancel, cancelled) = oneshot::channel();
        let generation = {
            let mut state = self.state();
            state.generation += 1;
            state.waiting = Some(Waiting {
                url: url.clone(),
                cancel,
            });
            state.generation
        };
        if !open(&url) {
            self.stop_waiting(generation);
            return Err(YouTubeProblem::Failed);
        }
        let callback = tokio::select! {
            callback = attempt.wait(page) => Some(callback),
            _ = cancelled => None,
            () = tokio::time::sleep(CONSENT_TIMEOUT) => None,
        };
        let (redirect, verifier) = (attempt.redirect.clone(), attempt.verifier.clone());
        drop(attempt);
        self.stop_waiting(generation);
        if callback.is_some() {
            answered();
        }
        let Some(Callback::Code(code)) = callback else {
            return Ok(YouTubeConnect::Cancelled);
        };
        if !self.wanted(generation) {
            return Ok(YouTubeConnect::Cancelled);
        }

        let grant = self.oauth.exchange(&code, &verifier, &redirect).await;
        let grant = grant.map_err(|_| YouTubeProblem::Failed)?;
        let Some(refresh) = grant.refresh else {
            return Err(YouTubeProblem::Failed);
        };
        let result = if grant.can_read {
            self.pick(generation, refresh.clone(), grant.access).await
        } else {
            Ok(YouTubeConnect::Cancelled)
        };
        if !matches!(
            result,
            Ok(YouTubeConnect::Connected | YouTubeConnect::Choose { .. })
        ) {
            self.discard(&refresh).await;
        }
        result
    }

    fn stop_waiting(&self, generation: u64) {
        let mut state = self.state();
        if state.generation == generation {
            state.waiting = None;
        }
    }

    /// 授权到手之后：没有频道、一个频道、还是要问一句。
    async fn pick(
        &self,
        generation: u64,
        refresh: String,
        access: Access,
    ) -> Result<YouTubeConnect, YouTubeProblem> {
        let read = self.reader(generation, &access).channels().await;
        let mut channels = read.map_err(|fault| self.problem(generation, &fault))?;
        match channels.len() {
            0 => Ok(YouTubeConnect::NoChannel),
            1 => {
                let only = channels.remove(0);
                self.adopt(generation, refresh, access, &only).await
            }
            _ => {
                let choices = refs(&channels);
                self.ask(generation, refresh, access, channels)?;
                Ok(YouTubeConnect::Choose { channels: choices })
            }
        }
    }

    fn ask(
        &self,
        generation: u64,
        refresh: String,
        access: Access,
        channels: Vec<ChannelItem>,
    ) -> Result<(), YouTubeProblem> {
        let mut state = self.state();
        if state.generation != generation {
            return Err(YouTubeProblem::Cancelled);
        }
        state.pending = Some(Pending {
            refresh,
            access,
            channels,
        });
        Ok(())
    }

    /// 选定频道：先把第一份数字读到手，再一起存下令牌与数字。
    async fn adopt(
        &self,
        generation: u64,
        refresh: String,
        access: Access,
        channel: &ChannelItem,
    ) -> Result<YouTubeConnect, YouTubeProblem> {
        let read = self.reader(generation, &access).snapshot(channel).await;
        let snapshot = read.map_err(|fault| self.problem(generation, &fault))?;
        // 重新认频道时令牌本来就存着：不重写，没认成也不删。
        let stored = self.host.has_token();
        if !stored {
            self.vault(move |host| host.write_token(&refresh)).await?;
        }
        if let Err(problem) = self.keep(generation, &snapshot, Some(access)) {
            if !stored {
                self.vault(|host| host.delete_token()).await?;
            }
            return Err(problem);
        }
        Ok(YouTubeConnect::Connected)
    }

    /// 用户在「连接哪个频道？」里选了一个。
    pub async fn choose_channel(&self, id: &str) -> YouTubeConnect {
        let (generation, pending) = {
            let mut state = self.state();
            (state.generation, state.pending.take())
        };
        let Some(pending) = pending else {
            return YouTubeConnect::Cancelled;
        };
        let Some(channel) = pending.channels.iter().find(|c| c.id == id) else {
            return YouTubeConnect::Cancelled;
        };
        let refresh = pending.refresh.clone();
        match self
            .adopt(generation, pending.refresh, pending.access, channel)
            .await
        {
            Ok(outcome) => outcome,
            Err(problem) => {
                self.discard(&refresh).await;
                match problem {
                    YouTubeProblem::Cancelled => YouTubeConnect::Cancelled,
                    problem => YouTubeConnect::Failed { problem },
                }
            }
        }
    }

    /// 取消等待或不选了：监听关掉，还没存下来的授权撤销。
    pub async fn cancel_connect(&self) {
        let (waiting, pending) = {
            let mut state = self.state();
            state.generation += 1;
            (state.waiting.take(), state.pending.take())
        };
        if let Some(waiting) = waiting {
            let _ = waiting.cancel.send(());
        }
        if let Some(pending) = pending {
            self.discard(&pending.refresh).await;
        }
    }

    /// 没存下来的授权不留在 Google 那边。已经连着、只是在重新认频道时，这份授权还要用。
    async fn discard(&self, refresh: &str) {
        if !self.host.has_token() && !self.host.strict_local() {
            self.oauth.revoke(refresh).await;
        }
    }

    /// 「重新打开浏览器」要打开的地址；没在等就是 `None`。
    #[must_use]
    pub fn reopen_url(&self) -> Option<String> {
        self.state().waiting.as_ref().map(|w| w.url.clone())
    }

    // ── 看数据 ──────────────────────────────────────────────────────────────

    /// 取一次最新的数字。没取到时旧的照留，并说明原因。
    pub async fn refresh(&self) -> YouTubeRefresh {
        let asked = millis(Utc::now());
        let _turn = self.refreshing.lock().await;
        let fresh = self.cached().is_some_and(|c| c.fetched_ms >= asked);
        let problem = if fresh {
            None
        } else {
            self.try_refresh().await.err()
        };
        YouTubeRefresh {
            channel: self.cached(),
            problem,
        }
    }

    async fn try_refresh(&self) -> Result<(), YouTubeProblem> {
        self.allowed()?;
        let generation = self.state().generation;
        let token = self.vault(|host| host.read_token()).await?;
        let Some(token) = token else {
            return self.forget(generation).await;
        };
        // 短期令牌被拒就换一张再来一次；换的时候才会知道授权是不是被撤销了。
        for attempt in 0..2 {
            let access = match self.access(generation, &token, attempt > 0).await {
                Ok(access) => access,
                Err(TokenError::Revoked) => return self.forget(generation).await,
                Err(TokenError::Failed) => return Err(self.failed(generation)),
            };
            match self.read(generation, &access).await {
                Ok(Read::Snapshot(snapshot)) => return self.keep(generation, &snapshot, None),
                Ok(Read::Ambiguous(channels)) => {
                    let choices = refs(&channels);
                    self.ask(generation, token, access, channels)?;
                    return Err(YouTubeProblem::Choose { channels: choices });
                }
                Err(Fault::Unauthorized) if attempt == 0 => {}
                Err(fault) => return Err(self.problem(generation, &fault)),
            }
        }
        Err(self.failed(generation))
    }

    async fn access(
        &self,
        generation: u64,
        refresh: &str,
        renew: bool,
    ) -> Result<Access, TokenError> {
        let current = self.state().access.clone();
        if let Some(access) = current.filter(|a| !renew && a.alive()) {
            return Ok(access);
        }
        if !self.wanted(generation) {
            return Err(TokenError::Failed);
        }
        let access = self.oauth.renew(refresh).await?.access;
        let mut state = self.state();
        if state.generation == generation {
            state.access = Some(access.clone());
        }
        Ok(access)
    }

    /// 授权失效：令牌与数字一起删。
    async fn forget(&self, generation: u64) -> Result<(), YouTubeProblem> {
        if self.state().generation != generation {
            return Err(YouTubeProblem::Cancelled);
        }
        self.vault(|host| host.delete_token()).await?;
        self.erase();
        Err(YouTubeProblem::Revoked)
    }

    /// 整份替换缓存；世代不对就什么都不写。
    fn keep(
        &self,
        generation: u64,
        snapshot: &YouTubeChannel,
        access: Option<Access>,
    ) -> Result<(), YouTubeProblem> {
        let mut state = self.state();
        if state.generation != generation {
            return Err(YouTubeProblem::Cancelled);
        }
        write_private(&self.file, snapshot).map_err(|err| {
            eprintln!("[youtube] could not store the channel: {}", err.kind());
            YouTubeProblem::Failed
        })?;
        if access.is_some() {
            state.access = access;
        }
        Ok(())
    }

    fn reader<'a>(&'a self, generation: u64, access: &'a Access) -> Reader<'a> {
        Reader {
            http: &self.oauth.http,
            endpoints: &self.oauth.endpoints,
            access,
            wanted: Box::new(move || self.wanted(generation)),
        }
    }

    /// 读一次连着的那个频道；记得它是哪一个就只认它。
    async fn read(&self, generation: u64, access: &Access) -> Result<Read, Fault> {
        let reader = self.reader(generation, access);
        let mut channels = reader.channels().await?;
        if let Some(known) = self.cached().map(|c| c.id) {
            channels.retain(|c| c.id == known);
        }
        match channels.as_slice() {
            [] => Err(Fault::Failed),
            [only] => Ok(Read::Snapshot(reader.snapshot(only).await?)),
            _ => Ok(Read::Ambiguous(channels)),
        }
    }

    fn problem(&self, generation: u64, fault: &Fault) -> YouTubeProblem {
        match fault {
            Fault::Quota => {
                let resumes_ms = millis(quota_resets(Utc::now()));
                self.state().quota_resumes_ms = Some(resumes_ms);
                YouTubeProblem::Quota { resumes_ms }
            }
            _ => self.failed(generation),
        }
    }

    /// 断开了、开了严格本地，还是真没读到。
    fn failed(&self, generation: u64) -> YouTubeProblem {
        if self.state().generation != generation {
            YouTubeProblem::Cancelled
        } else if self.host.strict_local() {
            YouTubeProblem::StrictLocal
        } else {
            YouTubeProblem::Failed
        }
    }

    // ── 断开 ────────────────────────────────────────────────────────────────

    /// 先撤销授权，再删本机的令牌与数字。撤销送不到（没网、严格本地、令牌读不出来）就什么都不删，交给用户决定；`local_only` =
    /// 用户选了「现在就删」，只删本机的、不联网。
    pub async fn disconnect(&self, local_only: bool) -> YouTubeDisconnect {
        {
            let mut state = self.state();
            state.generation += 1;
            state.access = None;
            state.pending = None;
        }
        if !local_only {
            if self.host.strict_local() {
                return YouTubeDisconnect::Unreachable;
            }
            let revoked = match self.vault(|host| host.read_token()).await {
                Ok(Some(token)) => self.oauth.revoke(&token).await,
                Ok(None) => !self.host.has_token(),
                Err(_) => false,
            };
            if !revoked {
                return YouTubeDisconnect::Unreachable;
            }
        }
        let gone = self.vault(|host| host.delete_token()).await.is_ok();
        if gone && self.erase() {
            YouTubeDisconnect::Done
        } else {
            YouTubeDisconnect::Failed
        }
    }
}

fn refs(channels: &[ChannelItem]) -> Vec<YouTubeChannelRef> {
    channels
        .iter()
        .map(|c| YouTubeChannelRef {
            id: c.id.clone(),
            title: c.snippet.title.clone(),
        })
        .collect()
}

/// 临时文件写全了再改名；临时文件缺省就是 0600。
fn write_private(path: &Path, snapshot: &YouTubeChannel) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    std::fs::create_dir_all(dir)?;
    let mut file = tempfile::NamedTempFile::new_in(dir)?;
    serde_json::to_writer(&mut file, snapshot)?;
    file.persist(path).map_err(|err| err.error)?;
    Ok(())
}
