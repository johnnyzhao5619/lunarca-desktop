//! 只读事件分页（TDD-20 §2.2）。每个来源、查询区间和用途独立持有一个快照。
//! 本层不持有 OAuth 凭据，不发起网络请求，错误不包含链接或正文。
use chrono::{DateTime, TimeDelta, Utc};
use reqwest::Url;
use serde::{Deserialize, Serialize};

pub mod cache;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncError {
    Unavailable,
    InvalidPage,
    Rebuild,
    RateLimited,
    Disconnected,
}

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum Feed {
    Google {
        calendar: String,
    },
    Outlook {
        calendar: Option<String>,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    },
}

impl Feed {
    fn initial(&self) -> Result<Url, SyncError> {
        let endpoint = match self {
            Self::Google { .. } => "https://www.googleapis.com/calendar/v3/calendars",
            Self::Outlook { calendar: None, .. } => {
                "https://graph.microsoft.com/v1.0/me/calendarView/delta"
            }
            Self::Outlook {
                calendar: Some(_), ..
            } => "https://graph.microsoft.com/v1.0/me/calendars",
        };
        let mut url = Url::parse(endpoint).map_err(|_| SyncError::Unavailable)?;
        let path = match self {
            Self::Google { calendar } => Some((calendar, "events")),
            Self::Outlook {
                calendar: Some(calendar),
                ..
            } => Some((calendar, "calendarView")),
            _ => None,
        };
        if let Some((id, tail)) = path {
            if matches!(id.trim(), "" | "." | "..") {
                return Err(SyncError::Unavailable);
            }
            url.path_segments_mut()
                .map_err(|_| SyncError::Unavailable)?
                .push(id)
                .push(tail);
        }
        match self {
            Self::Google { .. } => {
                url.query_pairs_mut()
                    .append_pair("singleEvents", "true")
                    .append_pair("showDeleted", "true");
            }
            Self::Outlook { start, end, .. } => {
                if start >= end {
                    return Err(SyncError::Unavailable);
                }
                url.query_pairs_mut()
                    .append_pair("startDateTime", &start.to_rfc3339())
                    .append_pair("endDateTime", &end.to_rfc3339());
            }
        }
        Ok(url)
    }

    fn continuation(&self, token: &str, page: bool) -> Result<Url, SyncError> {
        if token.trim().is_empty() || token.len() > 16384 {
            return Err(SyncError::InvalidPage);
        }
        let mut expected = self.initial()?;
        if matches!(self, Self::Google { .. }) {
            expected
                .query_pairs_mut()
                .append_pair(if page { "pageToken" } else { "syncToken" }, token);
            return Ok(expected);
        }
        let next = Url::parse(token).map_err(|_| SyncError::InvalidPage)?;
        if next.origin() != expected.origin()
            || next.path() != expected.path()
            || !next.username().is_empty()
            || next.password().is_some()
            || next.fragment().is_some()
            || next.query().is_none()
        {
            return Err(SyncError::InvalidPage);
        }
        Ok(next)
    }
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EventTime {
    pub date: Option<String>,
    pub date_time: Option<String>,
    pub time_zone: Option<String>,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExternalEvent {
    pub id: String,
    #[serde(alias = "subject")]
    pub summary: Option<String>,
    pub start: Option<EventTime>,
    pub end: Option<EventTime>,
    #[serde(alias = "seriesMasterId")]
    pub recurring_event_id: Option<String>,
    pub original_start_time: Option<EventTime>,
    pub original_start: Option<String>,
    pub is_all_day: Option<bool>,
    #[serde(rename = "iCalUID", alias = "iCalUId", skip_serializing)]
    uid: Option<String>,
    #[serde(skip_serializing)]
    organizer: Option<Organizer>,
    #[serde(default)]
    invitation: Option<String>,
    #[serde(default)]
    reply: Reply,
    status: Option<String>,
    is_cancelled: Option<bool>,
    #[serde(rename = "@removed", skip_serializing)]
    removed: Option<serde::de::IgnoredAny>,
    #[serde(skip_serializing)]
    response_status: Option<Response>,
    #[serde(default, skip_serializing)]
    attendees: Vec<Attendee>,
}

#[derive(Clone, Deserialize)]
struct Organizer {
    email: Option<String>,
    #[serde(rename = "emailAddress")]
    email_address: Option<Address>,
}

#[derive(Clone, Deserialize)]
struct Address {
    address: Option<String>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Reply {
    #[default]
    Unknown,
    Pending,
    Tentative,
    Accepted,
    Organizer,
    Declined,
}

#[derive(Clone, Deserialize)]
struct Response {
    response: String,
}
#[derive(Clone, Deserialize)]
struct Attendee {
    #[serde(rename = "self", default)]
    own: bool,
    #[serde(rename = "responseStatus")]
    answer: Option<String>,
}

impl ExternalEvent {
    fn cancelled(&self) -> bool {
        self.removed.is_some()
            || self.status.as_deref() == Some("cancelled")
            || self.is_cancelled == Some(true)
    }
    fn normalize(&mut self) {
        // 客户端计算匹配证据。持久化不包含邀请原文、组织者地址和参与者清单。
        self.invitation = self.invitation_key();
        let answer = self
            .response_status
            .as_ref()
            .map(|r| r.response.as_str())
            .or_else(|| self.attendees.iter().find(|a| a.own)?.answer.as_deref());
        self.reply = match answer {
            Some("declined") => Reply::Declined,
            Some("accepted") => Reply::Accepted,
            Some("organizer") => Reply::Organizer,
            Some("tentative" | "tentativelyAccepted") => Reply::Tentative,
            Some("needsAction" | "notResponded") => Reply::Pending,
            _ => Reply::Unknown,
        };
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Page {
    items: Option<Vec<ExternalEvent>>,
    value: Option<Vec<ExternalEvent>>,
    next_page_token: Option<String>,
    next_sync_token: Option<String>,
    #[serde(rename = "@odata.nextLink")]
    next: Option<String>,
    #[serde(rename = "@odata.deltaLink")]
    delta: Option<String>,
}

/// 同一个端点在中断重试、翻月和不同账户之间可能完全相同。
#[derive(Clone, PartialEq, Eq)]
pub struct PageRequest {
    ticket: uuid::Uuid,
    url: Url,
}

impl PageRequest {
    fn new(url: Url) -> Self {
        Self {
            ticket: uuid::Uuid::now_v7(),
            url,
        }
    }
    pub fn url(&self) -> &Url {
        &self.url
    }
}

// 从首个请求计算核验龄期，慢分页的末页不能给早已过期的首页续期。
struct Round {
    started: DateTime<Utc>,
    changes: BTreeMap<String, ExternalEvent>,
    seen: BTreeSet<String>,
    next: Option<PageRequest>,
}

/// 单个连接串行刷新。调用方只允许向 request 返回的端点发起 GET，禁用 HTTP 重定向。
#[derive(Serialize, Deserialize)]
pub struct Mirror {
    feed: Feed,
    generation: u64,
    cursor: Option<String>,
    events: BTreeMap<String, ExternalEvent>,
    blocked: BTreeSet<String>,
    #[serde(skip)]
    round: Option<Round>,
    #[serde(skip)]
    verified_at: Option<DateTime<Utc>>,
}

impl Mirror {
    pub fn new(feed: Feed, generation: u64) -> Self {
        Self {
            feed,
            generation,
            cursor: None,
            events: BTreeMap::new(),
            blocked: BTreeSet::new(),
            round: None,
            verified_at: None,
        }
    }
    pub fn events(&self) -> impl Iterator<Item = &ExternalEvent> {
        self.events.values()
    }
    /// 仅表示快照时效，不授予执行权限。手动刷新可供浏览，后台关闭时禁止用于预约。
    pub fn needs_verification(&self, id: &str, now: DateTime<Utc>, background: bool) -> bool {
        !background
            || self.round.is_some()
            || self.verified_at.is_none_or(|verified| {
                !(TimeDelta::zero()..TimeDelta::minutes(2)).contains(&(now - verified))
            })
            || self.blocked.contains(id)
            || !self.events.contains_key(id)
    }
    pub fn invalidate(&mut self, generation: u64) {
        self.generation = generation;
        self.cursor = None;
        self.round = None;
        self.verified_at = None;
        self.events.clear();
        self.blocked.clear();
    }
    pub fn abort(&mut self) {
        self.round = None;
        self.verified_at = None;
    }
    pub fn request(
        &mut self,
        generation: u64,
        strict_local: bool,
    ) -> Result<PageRequest, SyncError> {
        if generation != self.generation {
            return Err(SyncError::Disconnected);
        }
        if strict_local {
            self.abort();
            return Err(SyncError::Unavailable);
        }
        if let Some(round) = &self.round {
            return round.next.clone().ok_or(SyncError::InvalidPage);
        }
        let url = match &self.cursor {
            Some(token) => self.feed.continuation(token, false)?,
            None => self.feed.initial()?,
        };
        let page = PageRequest::new(url);
        self.round = Some(Round {
            next: Some(page.clone()),
            started: Utc::now(),
            changes: BTreeMap::new(),
            seen: BTreeSet::new(),
        });
        Ok(page)
    }

    /// true 表示整轮成功提交。任何失败只丢弃暂存页；明确取消或拒绝立即阻断。
    pub fn receive(
        &mut self,
        generation: u64,
        strict_local: bool,
        requested: &PageRequest,
        status: u16,
        body: &[u8],
    ) -> Result<bool, SyncError> {
        if self.generation != generation {
            return Err(SyncError::Disconnected);
        }
        if strict_local {
            self.abort();
            return Err(SyncError::Unavailable);
        }
        if self.round.as_ref().and_then(|r| r.next.as_ref()) != Some(requested) {
            return Err(SyncError::InvalidPage);
        }
        self.verified_at = None;
        let mut round = self.round.take().ok_or(SyncError::InvalidPage)?;
        match status {
            200 => {}
            410 => {
                self.cursor = None;
                self.events.clear();
                self.blocked.clear();
                return Err(SyncError::Rebuild);
            }
            429 => return Err(SyncError::RateLimited),
            401 | 403 => return Err(SyncError::Disconnected),
            _ => return Err(SyncError::Unavailable),
        }
        if body.len() > 16 * 1024 * 1024
            || round.seen.len() >= 1000
            || !round.seen.insert(requested.url().to_string())
        {
            return Err(SyncError::InvalidPage);
        }
        let page: Page = serde_json::from_slice(body).map_err(|_| SyncError::InvalidPage)?;
        let (events, next, cursor) = match &self.feed {
            Feed::Google { .. } => (page.items, page.next_page_token, page.next_sync_token),
            Feed::Outlook { .. } => (page.value, page.next, page.delta),
        };
        for mut event in events.ok_or(SyncError::InvalidPage)? {
            if event.id.is_empty() || round.changes.len() >= 100_000 {
                return Err(SyncError::InvalidPage);
            }
            event.normalize();
            if event.cancelled() || event.reply == Reply::Declined {
                self.blocked.insert(event.id.clone());
            }
            round.changes.insert(event.id.clone(), event);
        }
        if let Some(token) = next {
            if cursor.is_some() {
                return Err(SyncError::InvalidPage);
            }
            let mut url = self.feed.continuation(&token, true)?;
            if let (Feed::Google { .. }, Some(sync)) = (&self.feed, &self.cursor) {
                url.query_pairs_mut().append_pair("syncToken", sync);
            }
            if round.seen.contains(url.as_str()) {
                return Err(SyncError::InvalidPage);
            }
            round.next = Some(PageRequest::new(url));
            self.round = Some(round);
            return Ok(false);
        }
        match (&self.feed, &cursor) {
            (
                Feed::Outlook {
                    calendar: Some(_), ..
                },
                None,
            ) => {}
            (
                Feed::Outlook {
                    calendar: Some(_), ..
                },
                Some(_),
            )
            | (_, None) => return Err(SyncError::InvalidPage),
            (_, Some(token)) => {
                self.feed.continuation(token, false)?;
            }
        }
        if self.cursor.is_none() {
            self.events.clear();
            self.blocked.clear();
        }
        // 单次改期可能换事件 ID。只在整轮成功后替换同一系列、同一原始时刻的旧实例。
        let touched: BTreeSet<_> = round
            .changes
            .values()
            .filter_map(ExternalEvent::instance)
            .collect();
        if !touched.is_empty() {
            self.events.retain(|id, event| {
                if event.instance().is_some_and(|key| touched.contains(&key)) {
                    self.blocked.remove(id);
                    return false;
                }
                true
            });
        }
        for (id, event) in round.changes {
            if event.cancelled() {
                self.events.remove(&id);
                self.blocked.remove(&id);
            } else {
                if event.reply == Reply::Declined {
                    self.blocked.insert(id.clone());
                } else {
                    self.blocked.remove(&id);
                }
                self.events.insert(id, event);
            }
        }
        self.cursor = cursor;
        self.verified_at = Some(round.started);
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};
    fn google() -> Mirror {
        Mirror::new(
            Feed::Google {
                calendar: "calendar@example.test".into(),
            },
            1,
        )
    }
    fn outlook(secondary: bool) -> Mirror {
        Mirror::new(
            Feed::Outlook {
                calendar: secondary.then(|| "team".into()),
                start: "2026-12-01T00:00:00Z".parse().unwrap(),
                end: "2027-01-01T00:00:00Z".parse().unwrap(),
            },
            1,
        )
    }
    fn send(m: &mut Mirror, page: Value) -> Result<bool, SyncError> {
        let url = m.request(1, false)?;
        m.receive(1, false, &url, 200, &serde_json::to_vec(&page).unwrap())
    }
    fn ids(m: &Mirror) -> Vec<&str> {
        m.events().map(|e| e.id.as_str()).collect()
    }
    #[test]
    fn google_commits_only_on_the_final_page_and_retains_the_sync_parameter() {
        let mut m = google();
        assert!(!send(
            &mut m,
            json!({"items":[{"id":"old"}],"nextPageToken":"page 2"})
        )
        .unwrap());
        assert!(ids(&m).is_empty());
        assert!(send(
            &mut m,
            json!({"items":[{"id":"keep"}],"nextSyncToken":"sync+1"})
        )
        .unwrap());
        assert_eq!(ids(&m), ["keep", "old"]);
        assert!(!send(
            &mut m,
            json!({"items":[{"id":"old","status":"cancelled"}],"nextPageToken":"next"})
        )
        .unwrap());
        assert!(m.needs_verification("old", Utc::now(), true));
        let url = m.request(1, false).unwrap();
        let params = url.url().query_pairs().collect::<BTreeMap<_, _>>();
        assert_eq!(params["showDeleted"], "true");
        assert_eq!(params["pageToken"], "next");
        assert_eq!(params["syncToken"], "sync+1");
        assert!(!params.contains_key("timeMin") && !params.contains_key("timeMax"));
        assert!(send(&mut m,json!({"items":[{"id":"new","attendees":[{"self":true,"responseStatus":"declined"}]}],"nextSyncToken":"sync2"})).unwrap());
        assert_eq!(ids(&m), ["keep", "new"]);
        assert!(m.needs_verification("new", Utc::now(), true));
        assert!(!m.needs_verification("keep", Utc::now(), true));
    }

    #[test]
    fn interrupted_or_rate_limited_pages_do_not_replace_previous_events() {
        let mut m = google();
        send(
            &mut m,
            json!({"items":[{"id":"base"}],"nextSyncToken":"stable"}),
        )
        .unwrap();
        for (status, error) in [
            (429, SyncError::RateLimited),
            (503, SyncError::Unavailable),
            (403, SyncError::Disconnected),
        ] {
            send(
                &mut m,
                json!({"items":[{"id":"partial"}],"nextPageToken":"more"}),
            )
            .unwrap();
            let url = m.request(1, false).unwrap();
            assert_eq!(m.receive(1, false, &url, status, b""), Err(error));
            assert_eq!(ids(&m), ["base"]);
            assert!(m.needs_verification("base", Utc::now(), true));
            assert!(m
                .request(1, false)
                .unwrap()
                .url()
                .as_str()
                .contains("syncToken=stable"));
        }
        let url = m.request(1, false).unwrap();
        assert_eq!(m.receive(1, false, &url, 410, b""), Err(SyncError::Rebuild));
        assert!(ids(&m).is_empty());
        assert!(!m
            .request(1, false)
            .unwrap()
            .url()
            .as_str()
            .contains("syncToken"));
    }

    #[test]
    fn graph_delta_tracks_moved_instances_and_removals() {
        let mut m = outlook(false);
        let endpoint = "https://graph.microsoft.com/v1.0/me/calendarView/delta";
        let page = format!("{endpoint}?$skiptoken=x");
        let delta = format!("{endpoint}?$deltatoken=y");
        assert!(!send(&mut m,json!({"value":[{"id":"a","seriesMasterId":"series","originalStart":"2026-12-12T11:00:00Z","subject":"Review"}],"@odata.nextLink":page})).unwrap());
        assert_eq!(m.request(1, false).unwrap().url().as_str(), page);
        assert!(send(
            &mut m,
            json!({"value":[{"id":"b"}],"@odata.deltaLink":delta})
        )
        .unwrap());
        assert_eq!(m.request(1, false).unwrap().url().as_str(), delta);
        send(&mut m,json!({"value":[{"id":"a","seriesMasterId":"series","originalStart":"2026-12-12T11:00:00Z","start":{"dateTime":"2026-12-13T11:00:00","timeZone":"UTC"}},{"id":"b","@removed":{"reason":"deleted"}}],"@odata.deltaLink":format!("{endpoint}?$deltatoken=z")})).unwrap();
        assert_eq!(ids(&m), ["a"]);
        let entry = m.events().next().unwrap();
        assert_eq!(entry.recurring_event_id.as_deref(), Some("series"));
        assert_eq!(
            entry.original_start.as_deref(),
            Some("2026-12-12T11:00:00Z")
        );
        assert_eq!(
            entry.start.as_ref().unwrap().time_zone.as_deref(),
            Some("UTC")
        );
    }

    #[test]
    fn paging_age_clock_rollback_and_manual_sync_cannot_authorize_background_work() {
        for mut mirror in [google(), outlook(true), outlook(false)] {
            let first = mirror.request(1, false).unwrap();
            let start = mirror.round.as_ref().unwrap().started;
            let data = match &mirror.feed {
                Feed::Google { .. } => json!({"items":[{"id":"one"}],"nextSyncToken":"sync"}),
                Feed::Outlook { calendar: None, .. } => json!({
                    "value":[{"id":"one"}],
                    "@odata.deltaLink":"https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=x"
                }),
                Feed::Outlook { .. } => json!({"value":[{"id":"one"}]}),
            };
            assert!(mirror
                .receive(1, false, &first, 200, &serde_json::to_vec(&data).unwrap())
                .unwrap());
            assert!(!mirror.needs_verification("one", start + TimeDelta::seconds(119), true));
            assert!(mirror.needs_verification("one", start + TimeDelta::minutes(2), true));
            assert!(mirror.needs_verification("one", start - TimeDelta::seconds(1), true));
            assert!(mirror.needs_verification("one", start, false));
            mirror.request(1, false).unwrap();
            assert!(mirror.needs_verification("one", start, true));
            assert_eq!(ids(&mirror), ["one"]);
        }
    }

    #[test]
    fn late_final_page_does_not_renew_a_stale_first_page() {
        let mut mirror = google();
        assert!(!send(
            &mut mirror,
            json!({
                "items":[{"id":"first"}], "nextPageToken":"page2"
            })
        )
        .unwrap());
        let old = Utc::now() - TimeDelta::minutes(3);
        mirror.round.as_mut().unwrap().started = old;
        assert!(send(
            &mut mirror,
            json!({
                "items":[{"id":"last"}], "nextSyncToken":"committed"
            })
        )
        .unwrap());
        assert_eq!(ids(&mirror), ["first", "last"]);
        for id in ["first", "last"] {
            assert!(mirror.needs_verification(id, Utc::now(), true));
        }
    }

    #[test]
    fn graph_secondary_uses_an_independent_complete_window() {
        let mut m = outlook(true);
        assert_eq!(
            m.request(1, false).unwrap().url().path(),
            "/v1.0/me/calendars/team/calendarView"
        );
        send(
            &mut m,
            json!({"value":[{"id":"same","responseStatus":{"response":"declined"}}]}),
        )
        .unwrap();
        assert!(m.needs_verification("same", Utc::now(), true));
        let mut other = outlook(true);
        send(
            &mut other,
            json!({"value":[{"id":"same","subject":"Other"}]}),
        )
        .unwrap();
        send(&mut m, json!({"value":[]})).unwrap();
        assert!(ids(&m).is_empty());
        assert_eq!(ids(&other), ["same"]);
    }

    #[test]
    fn browsing_a_new_month_cannot_refresh_or_reset_the_booking_window() {
        let mut booking = outlook(false);
        let delta = "https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=dec";
        send(
            &mut booking,
            json!({"value":[{"id":"planned"}],"@odata.deltaLink":delta}),
        )
        .unwrap();
        let verified = booking.verified_at;
        let mut browse = Mirror::new(
            Feed::Outlook {
                calendar: None,
                start: "2027-01-01T00:00:00Z".parse().unwrap(),
                end: "2027-02-01T00:00:00Z".parse().unwrap(),
            },
            1,
        );
        let january = browse.request(1, false).unwrap();
        assert!(january.url().as_str().contains("2027-01-01"));
        assert_eq!(
            browse.receive(1, false, &january, 410, b""),
            Err(SyncError::Rebuild)
        );
        assert_eq!(ids(&booking), ["planned"]);
        assert_eq!(booking.verified_at, verified);
        assert!(!booking.needs_verification("planned", Utc::now(), true));
        let request = booking.request(1, false).unwrap();
        assert_eq!(request.url().as_str(), delta);
        assert_eq!(
            booking.receive(1, false, &january, 200, b"{}"),
            Err(SyncError::InvalidPage)
        );
        assert!(booking.needs_verification("planned", Utc::now(), true));
        assert_eq!(booking.request(1, false).unwrap().url(), request.url());
    }

    #[test]
    fn an_interrupted_decline_blocks_the_instance_until_an_explicit_update() {
        let mut m = google();
        send(
            &mut m,
            json!({"items":[{"id":"mine"},{"id":"other"}],"nextSyncToken":"one"}),
        )
        .unwrap();
        send(&mut m, json!({"items":[{"id":"mine","attendees":[{"self":true,"responseStatus":"declined"}]}],"nextPageToken":"more"})).unwrap();
        let pending = m.request(1, false).unwrap();
        assert_eq!(
            m.receive(1, true, &pending, 200, b"{}"),
            Err(SyncError::Unavailable)
        );
        send(&mut m,json!({"items":[{"id":"other","attendees":[{"self":false,"responseStatus":"declined"}]}],"nextSyncToken":"two"})).unwrap();
        assert!(m.needs_verification("mine", Utc::now(), true));
        assert!(!m.needs_verification("other", Utc::now(), true));
        send(&mut m,json!({"items":[{"id":"mine","attendees":[{"self":true,"responseStatus":"accepted"}]}],"nextSyncToken":"three"})).unwrap();
        assert!(!m.needs_verification("mine", Utc::now(), true));
    }

    #[test]
    fn graph_paging_links_stay_on_the_same_read_only_resource() {
        for bad in [
            "https://example.test/v1.0/me/calendarView/delta?t=x",
            "https://graph.microsoft.com/v1.0/me/messages?t=x",
            "http://graph.microsoft.com/v1.0/me/calendarView/delta?t=x",
            "https://graph.microsoft.com:8443/v1.0/me/calendarView/delta?t=x",
        ] {
            for field in ["@odata.nextLink", "@odata.deltaLink"] {
                assert_eq!(
                    send(&mut outlook(false), json!({"value":[],(field):bad})),
                    Err(SyncError::InvalidPage)
                );
            }
        }
        let mut m = google();
        for expected in [Ok(false), Err(SyncError::InvalidPage)] {
            assert_eq!(
                send(&mut m, json!({"items":[],"nextPageToken":"loop"})),
                expected
            );
        }
    }

    #[test]
    fn same_endpoint_retries_and_distinct_accounts_reject_old_responses() {
        for mut mirror in [google(), outlook(false), outlook(true)] {
            let old = mirror.request(1, false).unwrap();
            mirror.abort();
            let current = mirror.request(1, false).unwrap();
            assert_eq!(old.url(), current.url());
            assert_eq!(
                mirror.receive(1, false, &old, 410, b""),
                Err(SyncError::InvalidPage)
            );
            assert!(mirror.request(1, false).unwrap() == current);
        }
        let mut first = google();
        let mut second = google();
        let request = first.request(1, false).unwrap();
        let other = second.request(1, false).unwrap();
        assert_eq!(request.url(), other.url());
        assert_eq!(
            second.receive(
                1,
                false,
                &request,
                200,
                br#"{"items":[{"id":"foreign"}],"nextSyncToken":"token"}"#
            ),
            Err(SyncError::InvalidPage)
        );
        assert!(ids(&second).is_empty());
        assert!(send(
            &mut second,
            json!({"items":[{"id":"own"}],"nextSyncToken":"ok"})
        )
        .unwrap());
        assert_eq!(ids(&second), ["own"]);
    }

    #[test]
    fn late_delivery_is_discarded_on_disconnect_or_strict_local() {
        for mut m in [google(), outlook(false), outlook(true)] {
            assert!(m.request(1, true).is_err());
            let first = m.request(1, false).unwrap();
            assert_eq!(
                m.receive(1, true, &first, 200, b"{}"),
                Err(SyncError::Unavailable)
            );
            let url = m.request(1, false).unwrap();
            m.invalidate(2);
            assert_eq!(
                m.receive(1, false, &url, 200, b"{}"),
                Err(SyncError::Disconnected)
            );
            assert!(matches!(m.request(1, false), Err(SyncError::Disconnected)));
            assert!(ids(&m).is_empty());
        }
    }
}
