//! TDD-20 §2.2。只保存整轮提交的视图和游标，重开后必须重新核验。
use super::{ExternalEvent, Feed, Mirror, PageRequest, Reply, SyncError};
use crate::calendar::{Calendar, EventFields, Repeat, Series, DATE, WALL_TIME};
use chrono::{DateTime, NaiveDateTime, Utc};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

const DIRECTORY: &str = "calendar-sources";
const LIMIT: u64 = 32 * 1024 * 1024;

#[derive(Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum Purpose {
    Browse,
    Booking,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum CalendarProvider {
    Google,
    Outlook,
}

#[derive(Clone, Serialize, specta::Type)]
pub(crate) struct CalendarSource {
    feeds: Vec<CalendarFeed>,
    conflict: bool,
}

#[derive(Clone, Serialize, specta::Type)]
pub(crate) struct CalendarFeed {
    provider: CalendarProvider,
    synced_at: String,
    failed: bool,
}

#[derive(Serialize, specta::Type)]
pub(crate) struct CalendarSubscription {
    key: String,
    primary: bool,
    visible: bool,
    feed: CalendarFeed,
}

#[derive(Serialize, specta::Type)]
pub(crate) struct CalendarConnection {
    key: String,
    provider: CalendarProvider,
    calendars: Vec<CalendarSubscription>,
}

#[derive(Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub(crate) enum SourceAction {
    Show,
    Hide,
    Disconnect,
}

#[derive(Serialize, Deserialize)]
struct Connection {
    generation: u64,
    revoked: bool,
    hidden: BTreeSet<String>,
}

struct Candidate {
    id: String,
    invitation: Option<String>,
    reply: Reply,
    fields: EventFields,
    timing: Option<(DateTime<Utc>, DateTime<Utc>)>,
    feed: CalendarFeed,
    blocked: bool,
}

#[derive(Serialize, Deserialize)]
struct Saved<M = Mirror> {
    source: String,
    purpose: Purpose,
    synced_at: DateTime<Utc>,
    #[serde(default)]
    failed: bool,
    mirror: M,
}

pub struct Cache(PathBuf);

fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

impl Cache {
    pub fn new(profile: &Path, owner: Option<&str>, vault: &Path) -> Result<Self, SyncError> {
        let key = serde_json::to_vec(&(owner, vault)).map_err(|_| SyncError::Unavailable)?;
        Ok(Self(profile.join(DIRECTORY).join(digest(&key))))
    }

    fn key(
        &self,
        account: &str,
        feed: &Feed,
        purpose: Purpose,
    ) -> Result<(String, PathBuf), SyncError> {
        if account.trim().is_empty() {
            return Err(SyncError::Disconnected);
        }
        let provider = match feed {
            Feed::Google { .. } => "google",
            Feed::Outlook { .. } => "outlook",
        };
        let source =
            digest(&serde_json::to_vec(&(provider, account)).map_err(|_| SyncError::Unavailable)?);
        let key =
            serde_json::to_vec(&(&source, feed, purpose)).map_err(|_| SyncError::Unavailable)?;
        Ok((source, self.0.join(format!("{}.json", digest(&key)))))
    }

    fn connection(&self, source: &str) -> Result<Option<Connection>, SyncError> {
        if source.len() != 64 || !source.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(SyncError::InvalidPage);
        }
        match std::fs::read(self.0.join(format!("{source}.epoch"))) {
            Ok(bytes) => serde_json::from_slice(&bytes)
                .map(Some)
                .map_err(|_| SyncError::InvalidPage),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(SyncError::Unavailable),
        }
    }

    fn store_connection(&self, source: &str, state: &Connection) -> Result<(), SyncError> {
        let data = serde_json::to_vec(state).map_err(|_| SyncError::InvalidPage)?;
        luna_vault::atomic::write_atomic(&self.0.join(format!("{source}.epoch")), &data)
            .map_err(|_| SyncError::Unavailable)
    }

    fn active(&self, source: &str, generation: u64) -> Result<Option<Connection>, SyncError> {
        Ok(self
            .connection(source)?
            .filter(|c| !c.revoked && c.generation == generation))
    }

    /// 每个连接按用途和查询窗口独立续传。调用方按来源串行处理连接与回包。
    pub fn open(
        &self,
        account: &str,
        purpose: Purpose,
        generation: u64,
        feed: Feed,
    ) -> Result<CachedMirror<'_>, SyncError> {
        let (source, _) = self.key(account, &feed, purpose)?;
        let current = self.connection(&source)?;
        if current
            .as_ref()
            .is_some_and(|c| c.generation > generation || (c.revoked && c.generation == generation))
        {
            return Err(SyncError::Disconnected);
        }
        if current.as_ref().is_none_or(|c| c.generation != generation) {
            self.revoke(&source)?;
            std::fs::create_dir_all(&self.0).map_err(|_| SyncError::Unavailable)?;
            self.store_connection(
                &source,
                &Connection {
                    generation,
                    revoked: false,
                    hidden: BTreeSet::new(),
                },
            )?;
        }
        let mirror = self.restore(account, purpose, generation, feed)?;
        Ok(CachedMirror {
            cache: self,
            source,
            account: account.to_owned(),
            purpose,
            mirror,
        })
    }

    fn save(
        &self,
        account: &str,
        purpose: Purpose,
        generation: u64,
        mirror: &Mirror,
    ) -> Result<(), SyncError> {
        if generation != mirror.generation {
            return Err(SyncError::Disconnected);
        }
        let verified = mirror
            .verified_at
            .filter(|_| mirror.round.is_none())
            .ok_or(SyncError::InvalidPage)?;
        let (source, path) = self.key(account, &mirror.feed, purpose)?;
        let bytes = serde_json::to_vec(&Saved {
            source,
            purpose,
            synced_at: verified,
            failed: false,
            mirror,
        })
        .map_err(|_| SyncError::InvalidPage)?;
        if bytes.len() as u64 > LIMIT {
            return Err(SyncError::InvalidPage);
        }
        std::fs::create_dir_all(&self.0).map_err(|_| SyncError::Unavailable)?;
        luna_vault::atomic::write_atomic(&path, &bytes).map_err(|_| SyncError::Unavailable)
    }

    fn mark_failed(
        &self,
        account: &str,
        purpose: Purpose,
        mirror: &Mirror,
    ) -> Result<(), SyncError> {
        let (source, path) = self.key(account, &mirror.feed, purpose)?;
        if let Some(mut saved) = Self::read(&path) {
            if !saved.failed
                && saved.source == source
                && saved.purpose == purpose
                && saved.mirror.generation == mirror.generation
                && saved.mirror.feed == mirror.feed
            {
                saved.failed = true;
                let data = serde_json::to_vec(&saved).map_err(|_| SyncError::InvalidPage)?;
                luna_vault::atomic::write_atomic(&path, &data)
                    .map_err(|_| SyncError::Unavailable)?;
            }
        }
        Ok(())
    }

    fn read(path: &Path) -> Option<Saved> {
        let meta = path.symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() > LIMIT {
            return None;
        }
        let saved: Saved = serde_json::from_slice(&std::fs::read(path).ok()?).ok()?;
        let m = &saved.mirror;
        m.feed.initial().ok()?;
        if let Some(cursor) = &m.cursor {
            m.feed.continuation(cursor, false).ok()?;
        }
        Some(saved)
    }

    fn restore(
        &self,
        account: &str,
        purpose: Purpose,
        generation: u64,
        feed: Feed,
    ) -> Result<Mirror, SyncError> {
        let (source, path) = self.key(account, &feed, purpose)?;
        Ok(match Self::read(&path) {
            Some(s)
                if s.source == source
                    && s.purpose == purpose
                    && s.mirror.feed == feed
                    && s.mirror.generation == generation =>
            {
                s.mirror
            }
            _ => Mirror::new(feed, generation),
        })
    }

    /// 游标失效时仅移除受影响窗口。断开时移除此连接的所有窗口。
    fn forget(&self, account: &str, purpose: Purpose, feed: &Feed) -> Result<(), SyncError> {
        let (_, path) = self.key(account, feed, purpose)?;
        match std::fs::remove_file(path) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(_) => Err(SyncError::Unavailable),
        }
    }

    pub fn disconnect(&self, account: &str, feed: &Feed) -> Result<(), SyncError> {
        let (source, _) = self.key(account, feed, Purpose::Browse)?;
        self.revoke(&source)
    }

    fn revoke(&self, source: &str) -> Result<(), SyncError> {
        // 先持久化撤销，迟到回包及旧世代重开均不能复活已断开的来源。
        if let Some(mut state) = self.connection(source)? {
            state.revoked = true;
            state.hidden.clear();
            self.store_connection(source, &state)?;
        }
        for path in self.paths()? {
            if Self::read(&path).is_some_and(|s| s.source == source) {
                std::fs::remove_file(path).map_err(|_| SyncError::Unavailable)?;
            }
        }
        Ok(())
    }

    fn paths(&self) -> Result<Vec<PathBuf>, SyncError> {
        match std::fs::read_dir(&self.0) {
            Ok(files) => files
                .map(|e| e.map(|f| f.path()).map_err(|_| SyncError::Unavailable))
                .filter(|item| {
                    item.as_ref()
                        .map_or(true, |p| p.extension().is_some_and(|s| s == "json"))
                })
                .collect(),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
            Err(_) => Err(SyncError::Unavailable),
        }
    }

    // 操作标识仅在当前账户、库与连接世代有效。前端拿不到文件名和供应商账户。
    fn keys<'a>(&self, saved: &'a Saved) -> (String, String, CalendarProvider, Option<&'a String>) {
        let (provider, calendar) = match &saved.mirror.feed {
            Feed::Google { calendar } => (CalendarProvider::Google, Some(calendar)),
            Feed::Outlook { calendar, .. } => (CalendarProvider::Outlook, calendar.as_ref()),
        };
        let key = digest(
            &serde_json::to_vec(&(&self.0, &saved.source, saved.mirror.generation))
                .expect("cache scope"),
        );
        let sub = digest(&serde_json::to_vec(&(&key, calendar)).expect("calendar key"));
        (key, sub, provider, calendar)
    }

    pub(in crate::calendar) fn manage(
        &self,
        key: &str,
        action: SourceAction,
    ) -> Result<(), SyncError> {
        for path in self.paths()? {
            let Some(saved) = Self::read(&path).filter(|s| s.purpose == Purpose::Browse) else {
                continue;
            };
            let (account, sub, _, _) = self.keys(&saved);
            let Some(mut state) = self.active(&saved.source, saved.mirror.generation)? else {
                continue;
            };
            match action {
                SourceAction::Disconnect if key == account => return self.revoke(&saved.source),
                SourceAction::Show if key == sub => {
                    state.hidden.remove(key);
                }
                SourceAction::Hide if key == sub => {
                    state.hidden.insert(sub);
                }
                _ => continue,
            }
            return self.store_connection(&saved.source, &state);
        }
        Err(SyncError::Disconnected)
    }

    pub(in crate::calendar) fn project(&self, calendar: &mut Calendar) -> Vec<CalendarConnection> {
        let mut snapshots: Vec<_> = self
            .paths()
            .unwrap_or_default()
            .into_iter()
            .filter_map(|path| Self::read(&path))
            .filter(|s| s.purpose == Purpose::Browse)
            .collect();
        snapshots.sort_by_key(|s| s.synced_at);
        let mut latest = BTreeMap::new();
        let mut connections = BTreeMap::new();
        for s in snapshots {
            let Some(state) = self.active(&s.source, s.mirror.generation).ok().flatten() else {
                continue;
            };
            let (account, sub, provider, calendar_id) = self.keys(&s);
            let connection =
                connections
                    .entry(account.clone())
                    .or_insert_with(|| CalendarConnection {
                        key: account,
                        provider,
                        calendars: Vec::new(),
                    });
            let visible = !state.hidden.contains(&sub);
            let feed = CalendarFeed {
                provider,
                synced_at: s.synced_at.to_rfc3339(),
                failed: s.failed,
            };
            let primary = calendar_id.is_none_or(|id| id == "primary");
            connection.calendars.retain(|c| c.key != sub);
            connection.calendars.push(CalendarSubscription {
                key: sub,
                primary,
                visible,
                feed: feed.clone(),
            });
            if !visible {
                continue;
            }
            for event in s.mirror.events() {
                let Some(fields) = event.fields() else {
                    continue;
                };
                let id = event.key(&s.source, calendar_id);
                latest.insert(
                    id.clone(),
                    Candidate {
                        id,
                        invitation: event.invitation.clone(),
                        reply: event.reply,
                        timing: event.timing(),
                        fields,
                        blocked: s.mirror.blocked.contains(&event.id) || event.cancelled(),
                        feed: feed.clone(),
                    },
                );
            }
        }
        // 仅在浏览投影合并。独立保存每个来源的游标、答复与执行限制。
        let mut groups: BTreeMap<String, Vec<Candidate>> = BTreeMap::new();
        for row in latest.into_values() {
            groups
                .entry(row.invitation.clone().unwrap_or_else(|| row.id.clone()))
                .or_default()
                .push(row);
        }
        for (key, mut rows) in groups {
            let first = &rows[0];
            let conflict = rows.iter().skip(1).any(|r| {
                r.reply != first.reply
                    || r.blocked != first.blocked
                    || r.timing != first.timing
                    || r.fields.all_day != first.fields.all_day
                    || r.fields.start != first.fields.start
                    || r.fields.end != first.fields.end
            });
            rows.retain(|r| !r.blocked);
            if conflict || rows.len() <= 1 {
                for row in rows {
                    Self::insert(calendar, row.id, row.fields, vec![row.feed], conflict);
                }
            } else {
                rows.sort_by_key(|r| r.feed.provider);
                let fields = rows[0].fields.clone();
                let feeds = rows.into_iter().map(|r| r.feed).collect();
                Self::insert(calendar, format!("invitation-{key}"), fields, feeds, false);
            }
        }
        let mut sources: Vec<_> = connections.into_values().collect();
        sources.sort_by_key(|c| c.provider);
        for c in &mut sources {
            c.calendars
                .sort_by(|a, b| b.primary.cmp(&a.primary).then(a.key.cmp(&b.key)));
        }
        sources
    }

    fn insert(
        calendar: &mut Calendar,
        id: String,
        fields: EventFields,
        feeds: Vec<CalendarFeed>,
        conflict: bool,
    ) {
        calendar
            .sources
            .insert(id.clone(), CalendarSource { feeds, conflict });
        calendar.events.insert(
            id,
            Series {
                fields,
                settings: Some(Default::default()),
                exceptions: Default::default(),
            },
        );
    }
}

/// 与在内存中翻页共用 Mirror，提交失败时退回最近的完整快照。
pub struct CachedMirror<'a> {
    cache: &'a Cache,
    source: String,
    account: String,
    purpose: Purpose,
    mirror: Mirror,
}

impl CachedMirror<'_> {
    fn check(&self, generation: u64) -> Result<(), SyncError> {
        if self.mirror.generation == generation
            && self.cache.active(&self.source, generation)?.is_some()
        {
            Ok(())
        } else {
            Err(SyncError::Disconnected)
        }
    }

    pub fn request(
        &mut self,
        generation: u64,
        strict_local: bool,
    ) -> Result<PageRequest, SyncError> {
        self.check(generation)?;
        self.mirror.request(generation, strict_local)
    }

    pub fn receive(
        &mut self,
        generation: u64,
        strict_local: bool,
        requested: &PageRequest,
        status: u16,
        body: &[u8],
    ) -> Result<bool, SyncError> {
        self.check(generation)?;
        let current = !strict_local
            && self.mirror.round.as_ref().and_then(|r| r.next.as_ref()) == Some(requested);
        let result = self
            .mirror
            .receive(generation, strict_local, requested, status, body);
        match result {
            Ok(true) => {
                if let Err(e) =
                    self.cache
                        .save(&self.account, self.purpose, generation, &self.mirror)
                {
                    self.mirror = self.cache.restore(
                        &self.account,
                        self.purpose,
                        generation,
                        self.mirror.feed.clone(),
                    )?;
                    return Err(e);
                }
            }
            Err(SyncError::Rebuild) => {
                self.cache
                    .forget(&self.account, self.purpose, &self.mirror.feed)?
            }
            Err(SyncError::Disconnected) if self.mirror.generation == generation => {
                self.cache.disconnect(&self.account, &self.mirror.feed)?;
                self.mirror.invalidate(generation.wrapping_add(1));
            }
            Err(_) if current => {
                self.cache
                    .mark_failed(&self.account, self.purpose, &self.mirror)?
            }
            _ => {}
        }
        result
    }

    pub fn snapshot(&self) -> &Mirror {
        &self.mirror
    }
}

pub(crate) fn uninstall(profile: &Path) -> Result<(), String> {
    match std::fs::remove_dir_all(profile.join(DIRECTORY)) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err(crate::calendar::STORAGE.to_owned()),
    }
}

fn instant(value: &str, zone: Option<&str>) -> Option<DateTime<Utc>> {
    if let Ok(d) = value.parse::<DateTime<Utc>>() {
        return Some(d);
    }
    let local = value.parse::<NaiveDateTime>().ok()?;
    let tz = zone?.parse::<chrono_tz::Tz>().ok()?;
    local
        .and_local_timezone(tz)
        .single()
        .map(|d| d.with_timezone(&Utc))
}

impl ExternalEvent {
    pub(super) fn invitation_key(&self) -> Option<String> {
        let uid = self.uid.as_deref()?.trim();
        let org = self.organizer.as_ref()?;
        let email = org
            .email
            .as_deref()
            .or_else(|| org.email_address.as_ref()?.address.as_deref())?
            .trim()
            .to_ascii_lowercase();
        let (user, host) = email.split_once('@')?;
        if uid.is_empty()
            || user.is_empty()
            || host.is_empty()
            || host.contains('@')
            || email.contains(char::is_whitespace)
        {
            return None;
        }
        let original = if self.recurring_event_id.is_some() {
            let (series, start) = self.instance()?;
            if series.trim().is_empty() || start.is_empty() {
                return None;
            }
            Some(start)
        } else {
            if self.original_start.is_some() || self.original_start_time.is_some() {
                return None;
            }
            None
        };
        Some(digest(&serde_json::to_vec(&(uid, email, original)).ok()?))
    }

    fn timing(&self) -> Option<(DateTime<Utc>, DateTime<Utc>)> {
        let parse = |t: &super::EventTime| instant(t.date_time.as_deref()?, t.time_zone.as_deref());
        if self
            .is_all_day
            .unwrap_or(self.start.as_ref()?.date.is_some())
        {
            return None;
        }
        Some((parse(self.start.as_ref()?)?, parse(self.end.as_ref()?)?))
    }

    pub(super) fn instance(&self) -> Option<(&str, String)> {
        let series = self.recurring_event_id.as_deref()?;
        let original = self
            .original_start
            .as_deref()
            .or_else(|| self.original_start_time.as_ref()?.date_time.as_deref())
            .and_then(|s| {
                instant(
                    s,
                    self.original_start_time
                        .as_ref()
                        .and_then(|o| o.time_zone.as_deref()),
                )
            })
            .map(|d| d.to_rfc3339())
            .or_else(|| self.original_start_time.as_ref()?.date.clone());
        Some((series, original?))
    }

    fn key(&self, source: &str, calendar_id: Option<&String>) -> String {
        let key = self
            .instance()
            .map_or((self.id.as_str(), None), |(series, start)| {
                (series, Some(start))
            });
        let bytes = serde_json::to_vec(&(source, calendar_id, key)).expect("string keys");
        format!("external-{}", digest(&bytes))
    }

    fn fields(&self) -> Option<EventFields> {
        let a = self.start.as_ref()?;
        let b = self.end.as_ref()?;
        let all_day = self.is_all_day.unwrap_or(a.date.is_some());
        let wall = |t: &super::EventTime| -> Option<String> {
            if all_day {
                let raw = t.date.as_deref().or(t.date_time.as_deref())?.get(..10)?;
                return Some(
                    chrono::NaiveDate::parse_from_str(raw, DATE)
                        .ok()?
                        .format(DATE)
                        .to_string(),
                );
            }
            Some(
                instant(t.date_time.as_deref()?, t.time_zone.as_deref())?
                    .format(WALL_TIME)
                    .to_string(),
            )
        };
        let fields = EventFields {
            title: self.summary.clone().unwrap_or_default(),
            start: wall(a)?,
            end: wall(b)?,
            all_day,
            zone: "UTC".into(),
            repeat: Repeat::Never,
            meeting_url: String::new(),
            reminder_minutes: None,
            location: String::new(),
            notes: String::new(),
        };
        let (start, end) = crate::calendar::bounds(&fields)?;
        (start < end).then_some(fields)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn google() -> Feed {
        Feed::Google {
            calendar: "primary".into(),
        }
    }

    fn outlook() -> Feed {
        Feed::Outlook {
            calendar: None,
            start: "2026-12-01T00:00:00Z".parse().unwrap(),
            end: "2027-01-01T00:00:00Z".parse().unwrap(),
        }
    }

    fn send(m: &mut CachedMirror<'_>, page: Value) -> Result<bool, SyncError> {
        let req = m.request(1, false)?;
        m.receive(1, false, &req, 200, &serde_json::to_vec(&page).unwrap())
    }

    fn entries(cache: &Cache) -> Vec<crate::calendar::Occurrence> {
        let mut c = Calendar::default();
        cache.project(&mut c);
        c.entries_for("2026-12-14".parse().unwrap(), chrono_tz::America::Toronto)
    }

    fn initial() -> Value {
        json!({"items":[{"id":"one","summary":"Review","start":{"dateTime":"2026-12-15T01:00:00Z"},"end":{"dateTime":"2026-12-15T02:00:00Z"},"attendees":[{"email":"omit@example.test"}],"description":"omit-private-body"}],"nextSyncToken":"base"})
    }

    fn invitation() -> (Value, Value) {
        let mut google = initial()["items"][0].clone();
        google["iCalUID"] = json!("private-uid");
        google["organizer"] = json!({"email":"HOST@example.test"});
        google["attendees"] = json!([{"self":true,"responseStatus":"accepted"}]);
        let outlook = json!({"id":"graph","subject":"Review","iCalUId":"private-uid",
            "organizer":{"emailAddress":{"address":"host@example.test"}},
            "start":{"dateTime":"2026-12-14T20:00:00-05:00"},"end":{"dateTime":"2026-12-14T21:00:00-05:00"},
            "responseStatus":{"response":"accepted"}});
        (google, outlook)
    }

    fn graph(event: Value) -> Value {
        json!({"value":[event],"@odata.deltaLink":"https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=stable"})
    }

    #[test]
    fn matching_invitations_share_only_the_view_and_preserve_independent_replies() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path(), None, dir.path()).unwrap();
        let mut g = cache.open("a", Purpose::Browse, 1, google()).unwrap();
        let mut o = cache.open("b", Purpose::Browse, 1, outlook()).unwrap();
        let (a, mut b) = invitation();
        send(&mut g, json!({"items":[a],"nextSyncToken":"t"})).unwrap();
        send(&mut o, graph(b.clone())).unwrap();
        let rows = entries(&cache);
        assert_eq!(rows.len(), 1);
        let source = rows[0].source.as_ref().unwrap();
        assert_eq!(source.feeds.len(), 2);
        assert!(!source.conflict && !rows[0].can_record && rows[0].automation.is_none());
        for path in cache.paths().unwrap() {
            let data = std::fs::read_to_string(path).unwrap();
            assert!(!data.contains("private-uid") && !data.contains("example.test"));
        }
        b["responseStatus"]["response"] = json!("tentativelyAccepted");
        send(&mut o, graph(b.clone())).unwrap();
        assert_eq!(entries(&cache).len(), 2);
        assert!(entries(&cache)
            .iter()
            .all(|r| r.source.as_ref().unwrap().conflict));
        b["responseStatus"]["response"] = json!("declined");
        send(&mut o, graph(b)).unwrap();
        let rows = entries(&cache);
        assert_eq!(rows.len(), 1);
        assert!(rows[0].source.as_ref().unwrap().conflict);
        assert!(o.snapshot().needs_verification("graph", Utc::now(), true));
        cache.disconnect("b", &outlook()).unwrap();
        assert!(!entries(&cache)[0].source.as_ref().unwrap().conflict);
    }

    #[test]
    fn original_instance_and_organizer_are_required_and_rescheduling_is_a_conflict() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path(), None, dir.path()).unwrap();
        let mut g = cache.open("a", Purpose::Browse, 1, google()).unwrap();
        let mut o = cache.open("b", Purpose::Browse, 1, outlook()).unwrap();
        let (mut a, mut b) = invitation();
        a["recurringEventId"] = json!("series");
        a["originalStartTime"] = json!({"dateTime":"2026-12-14T19:00:00-05:00"});
        send(&mut g, json!({"items":[a],"nextSyncToken":"t"})).unwrap();
        b["seriesMasterId"] = json!("other");
        for original in [Value::Null, json!("2026-12-08T00:00:00Z")] {
            b["originalStart"] = original;
            send(&mut o, graph(b.clone())).unwrap();
            assert_eq!(entries(&cache).len(), 2);
        }
        b["originalStart"] = json!("2026-12-15T00:00:00Z");
        send(&mut o, graph(b.clone())).unwrap();
        assert_eq!(entries(&cache).len(), 1);
        b["start"]["dateTime"] = json!("2026-12-15T01:00:05Z");
        send(&mut o, graph(b.clone())).unwrap();
        assert_eq!(entries(&cache).len(), 2);
        assert!(entries(&cache)
            .iter()
            .all(|r| r.source.as_ref().unwrap().conflict));
        b["organizer"] = json!({"emailAddress":{"address":"other@example.test"}});
        b["start"]["dateTime"] = json!("2026-12-15T01:00:00Z");
        send(&mut o, graph(b)).unwrap();
        assert_eq!(entries(&cache).len(), 2);
        assert!(entries(&cache)
            .iter()
            .all(|r| !r.source.as_ref().unwrap().conflict));
    }

    #[test]
    fn refresh_failure_survives_restart_and_only_a_complete_retry_clears_it() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path(), None, dir.path()).unwrap();
        let mut g = cache.open("a", Purpose::Browse, 1, google()).unwrap();
        send(&mut g, initial()).unwrap();
        let feed = || entries(&cache).remove(0).source.unwrap().feeds.remove(0);
        let synced = feed().synced_at;
        let old = g.request(1, false).unwrap();
        assert_eq!(
            g.receive(1, false, &old, 429, b""),
            Err(SyncError::RateLimited)
        );
        let mut g = cache.open("a", Purpose::Browse, 1, google()).unwrap();
        assert!(feed().failed);
        assert_eq!(feed().synced_at, synced);
        assert!(!send(&mut g, json!({"items":[],"nextPageToken":"more"})).unwrap());
        assert!(feed().failed);
        send(&mut g, json!({"items":[],"nextSyncToken":"updated"})).unwrap();
        assert!(!feed().failed);
        assert_eq!(
            g.receive(1, false, &old, 503, b""),
            Err(SyncError::InvalidPage)
        );
        assert!(!feed().failed);
    }

    #[test]
    fn both_sources_reopen_with_cursors_and_project_as_read_only_in_local_time() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cache = Cache::new(root, Some("owner"), root).unwrap();
        let mut g = cache.open("account", Purpose::Browse, 1, google()).unwrap();
        assert!(send(&mut g, initial()).unwrap());
        assert!(!send(
            &mut g,
            json!({"items":[{"id":"one","status":"cancelled"}],"nextPageToken":"partial"})
        )
        .unwrap());
        let mut o = cache
            .open("account", Purpose::Browse, 1, outlook())
            .unwrap();
        let delta = "https://graph.microsoft.com/v1.0/me/calendarView/delta?$deltatoken=stable";
        assert!(send(&mut o,json!({"value":[{"id":"one","subject":"All day","isAllDay":true,"start":{"dateTime":"2026-12-14T00:00:00.0000000","timeZone":"UTC"},"end":{"dateTime":"2026-12-15T00:00:00.0000000","timeZone":"UTC"}}],"@odata.deltaLink":delta})).unwrap());
        let reopened = Cache::new(root, Some("owner"), root).unwrap();
        let rows = entries(&reopened);
        assert_eq!(rows.len(), 2);
        assert!(rows[0].fields.all_day);
        assert_eq!(rows[1].fields.title, "Review");
        assert!(rows
            .iter()
            .all(|e| e.source.is_some() && !e.can_record && e.automation.is_none()));
        for path in reopened.paths().unwrap() {
            let data = std::fs::read_to_string(path).unwrap();
            assert!(!data.contains("omit") && !data.contains("partial"));
        }
        let mut g = reopened
            .open("account", Purpose::Browse, 1, google())
            .unwrap();
        assert!(g.snapshot().needs_verification("one", Utc::now(), true));
        assert!(g
            .request(1, false)
            .unwrap()
            .url()
            .as_str()
            .contains("syncToken=base"));
        let mut o = reopened
            .open("account", Purpose::Browse, 1, outlook())
            .unwrap();
        assert_eq!(o.request(1, false).unwrap().url().as_str(), delta);
        assert!(entries(&Cache::new(root, Some("other"), root).unwrap()).is_empty());
        assert!(entries(&Cache::new(root, Some("owner"), &root.join("other")).unwrap()).is_empty());
        send(
            &mut g,
            json!({"items":[{"id":"one","status":"cancelled"}],"nextSyncToken":"new"}),
        )
        .unwrap();
        assert_eq!(entries(&reopened).len(), 1);
        uninstall(root).unwrap();
        assert!(entries(&cache).is_empty());
    }

    #[test]
    fn disconnect_strict_local_and_expiry_never_publish_stale_pages() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path(), None, dir.path()).unwrap();
        let mut m = cache.open("a", Purpose::Browse, 1, google()).unwrap();
        let mut booking = cache.open("a", Purpose::Booking, 1, google()).unwrap();
        send(&mut booking, initial()).unwrap();
        assert!(entries(&cache).is_empty());
        send(&mut m, initial()).unwrap();
        let req = m.request(1, false).unwrap();
        assert_eq!(
            m.receive(1, true, &req, 200, b"{}"),
            Err(SyncError::Unavailable)
        );
        assert_eq!(entries(&cache).len(), 1);
        let req = m.request(1, false).unwrap();
        assert_eq!(m.receive(1, false, &req, 410, b""), Err(SyncError::Rebuild));
        assert!(entries(&cache).is_empty());
        assert_eq!(cache.paths().unwrap().len(), 1);
        let stale = booking.request(1, false).unwrap();
        cache.disconnect("a", &google()).unwrap();
        assert_eq!(
            booking.receive(1, false, &stale, 200, b"{}"),
            Err(SyncError::Disconnected)
        );
        assert!(cache.paths().unwrap().is_empty());
        let mut current = cache.open("a", Purpose::Browse, 2, google()).unwrap();
        assert!(matches!(m.request(1, false), Err(SyncError::Disconnected)));
        let req = current.request(2, false).unwrap();
        assert_eq!(
            current.receive(2, false, &req, 401, b""),
            Err(SyncError::Disconnected)
        );
        assert!(matches!(
            current.request(2, false),
            Err(SyncError::Disconnected)
        ));
    }

    #[test]
    fn visibility_survives_refresh_and_disconnect_rejects_stale_actions_and_replies() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let cache = Cache::new(root, None, root).unwrap();
        let mut g = cache.open("account", Purpose::Browse, 1, google()).unwrap();
        send(&mut g, initial()).unwrap();
        let secondary = Feed::Google {
            calendar: "side".into(),
        };
        let mut side = cache
            .open("account", Purpose::Browse, 1, secondary)
            .unwrap();
        send(&mut side, initial()).unwrap();
        let connection = cache.project(&mut Calendar::default()).remove(0);
        assert_eq!(connection.calendars.len(), 2);
        let primary = &connection.calendars[0];
        assert!(primary.primary && primary.visible);
        cache.manage(&primary.key, SourceAction::Hide).unwrap();
        send(&mut g, initial()).unwrap();
        let reopened = Cache::new(root, None, root).unwrap();
        assert_eq!(entries(&reopened).len(), 1);
        assert!(!reopened.project(&mut Calendar::default())[0].calendars[0].visible);
        reopened.manage(&primary.key, SourceAction::Show).unwrap();
        assert_eq!(entries(&reopened).len(), 2);
        let stale = side.request(1, false).unwrap();
        reopened
            .manage(&connection.key, SourceAction::Disconnect)
            .unwrap();
        assert!(entries(&cache).is_empty());
        assert!(matches!(
            cache.open("account", Purpose::Browse, 1, google()),
            Err(SyncError::Disconnected)
        ));
        let mut new = cache.open("account", Purpose::Browse, 2, google()).unwrap();
        let req = new.request(2, false).unwrap();
        new.receive(
            2,
            false,
            &req,
            200,
            &serde_json::to_vec(&initial()).unwrap(),
        )
        .unwrap();
        assert_eq!(
            side.receive(1, false, &stale, 200, b"{}"),
            Err(SyncError::Disconnected)
        );
        assert_eq!(
            cache.manage(&connection.key, SourceAction::Disconnect),
            Err(SyncError::Disconnected)
        );
        assert_eq!(entries(&cache).len(), 1);
    }

    #[test]
    fn older_connection_and_failed_storage_cannot_replace_the_active_view() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Cache::new(dir.path(), None, dir.path()).unwrap();
        let mut old = cache.open("a", Purpose::Browse, 1, google()).unwrap();
        send(&mut old, initial()).unwrap();
        let pending = old.request(1, false).unwrap();
        let mut new = cache.open("a", Purpose::Browse, 2, google()).unwrap();
        assert_eq!(
            old.receive(1, false, &pending, 200, b"{}"),
            Err(SyncError::Disconnected)
        );
        assert!(entries(&cache).is_empty());
        let (_, path) = cache.key("a", &google(), Purpose::Browse).unwrap();
        std::fs::create_dir(&path).unwrap();
        let req = new.request(2, false).unwrap();
        assert_eq!(
            new.receive(
                2,
                false,
                &req,
                200,
                &serde_json::to_vec(&initial()).unwrap()
            ),
            Err(SyncError::Unavailable)
        );
        assert!(new.snapshot().events().next().is_none());
        assert!(!new
            .request(2, false)
            .unwrap()
            .url()
            .as_str()
            .contains("syncToken"));
    }

    #[test]
    fn moved_recurring_occurrence_keeps_identity_after_restart() {
        let dir = tempfile::tempdir().unwrap();
        let c = Cache::new(dir.path(), None, dir.path()).unwrap();
        let mut m = c.open("a", Purpose::Browse, 1, google()).unwrap();
        let mut page = initial();
        page["items"][0]["recurringEventId"] = json!("series");
        page["items"][0]["originalStartTime"] = json!({"dateTime":"2026-12-15T01:00:00Z"});
        send(&mut m, page.clone()).unwrap();
        let id = entries(&c)[0].id.clone();
        page["items"][0]["id"] = json!("changed-id");
        page["items"][0]["start"]["dateTime"] = json!("2026-12-15T01:15:00Z");
        page["items"][0]["originalStartTime"] = json!({"dateTime":"2026-12-14T20:00:00-05:00"});
        page["nextSyncToken"] = json!("next");
        let mut m = c.open("a", Purpose::Browse, 1, google()).unwrap();
        send(&mut m, page).unwrap();
        assert_eq!(m.snapshot().events().count(), 1);
        let rows = entries(&c);
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].id, id);
        assert_eq!(rows[0].fields.start, "2026-12-15T01:15");
    }
}
