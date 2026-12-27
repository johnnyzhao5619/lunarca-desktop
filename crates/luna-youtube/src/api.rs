//! 只读接口：频道 → 上传列表 → 视频 → 观看时长。不调搜索（它每天只有 100 次，由全体用户合用）。

use std::collections::HashMap;

use chrono::{DateTime, Days, NaiveTime, TimeZone as _, Utc};
use chrono_tz::America::Los_Angeles;
use serde::de::DeserializeOwned;
use serde::Deserialize;

use crate::model::{YouTubeChannel, YouTubeVideo, YouTubeVisibility};
use crate::oauth::{log_unreachable, Access, Endpoints};

/// 「我的频道」列最近多少条；也是视频接口一次的上限。
const VIDEO_COUNT: &str = "50";
/// 按视频分行的观看时长报告一次最多给多少行。
const REPORT_ROWS: &str = "200";

/// 一次请求没成的原因。
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Fault {
    /// 短期令牌被拒：换一次新的再试。
    Unauthorized,
    Quota,
    /// 请求不被接受（400）：只有观看时长那一步在意它与别的失败的区别。
    Rejected,
    NotFound,
    Failed,
    /// 联网许可变了，或已经断开。
    Stopped,
}

pub(crate) struct Reader<'a> {
    pub(crate) http: &'a reqwest::Client,
    pub(crate) endpoints: &'a Endpoints,
    pub(crate) access: &'a Access,
    /// 每次请求前、收到回答后都问一次：还该不该继续（严格本地、应用启用、连接世代）。
    pub(crate) wanted: Box<dyn Fn() -> bool + Send + Sync + 'a>,
}

#[derive(Deserialize)]
struct List<T> {
    // 没有频道的账号连这个键都不给。
    #[serde(default = "Vec::new")]
    items: Vec<T>,
}

/// 频道接口给的一条；统计数字都是字符串。
#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ChannelItem {
    pub(crate) id: String,
    pub(crate) snippet: Titled,
    content_details: ChannelDetails,
    #[serde(default)]
    statistics: Counts,
}

#[derive(Clone, Deserialize)]
pub(crate) struct Titled {
    #[serde(default)]
    pub(crate) title: String,
}

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ChannelDetails {
    related_playlists: Playlists,
}

#[derive(Clone, Deserialize)]
struct Playlists {
    uploads: String,
}

#[derive(Clone, Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Counts {
    view_count: Option<String>,
    subscriber_count: Option<String>,
    hidden_subscriber_count: bool,
    video_count: Option<String>,
    like_count: Option<String>,
    comment_count: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistItem {
    content_details: PlaylistDetails,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlaylistDetails {
    video_id: String,
}

#[derive(Deserialize)]
struct VideoItem {
    id: String,
    snippet: VideoSnippet,
    status: VideoStatus,
    #[serde(default)]
    statistics: Counts,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VideoSnippet {
    title: String,
    published_at: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VideoStatus {
    privacy_status: YouTubeVisibility,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Report {
    column_headers: Vec<Column>,
    #[serde(default)]
    rows: Vec<Vec<serde_json::Value>>,
}

#[derive(Deserialize)]
struct Column {
    name: String,
}

#[derive(Deserialize)]
struct GoogleError {
    error: ErrorBody,
}

#[derive(Deserialize)]
struct ErrorBody {
    #[serde(default)]
    errors: Vec<ErrorItem>,
}

#[derive(Deserialize)]
struct ErrorItem {
    #[serde(default)]
    reason: String,
}

fn count(text: Option<&String>) -> Option<f64> {
    text.and_then(|t| t.parse().ok())
}

#[allow(clippy::cast_precision_loss)]
pub(crate) fn millis(at: DateTime<Utc>) -> f64 {
    at.timestamp_millis() as f64
}

impl Reader<'_> {
    async fn get<T: DeserializeOwned>(
        &self,
        step: &str,
        url: &str,
        query: &[(&str, &str)],
    ) -> Result<T, Fault> {
        if !(self.wanted)() {
            return Err(Fault::Stopped);
        }
        let request = self.http.get(url).query(query);
        let sent = request.bearer_auth(&self.access.token).send().await;
        let response = sent.map_err(|err| {
            log_unreachable(step, err);
            Fault::Failed
        })?;
        let status = response.status().as_u16();
        let parsed = match status {
            200 => response.json::<T>().await.map_err(|err| {
                log_unreachable(step, err);
                Fault::Failed
            }),
            401 => Err(Fault::Unauthorized),
            _ => {
                let reasons = response.json::<GoogleError>().await;
                let reasons = reasons.map(|e| e.error.errors).unwrap_or_default();
                let used_up = |item: &ErrorItem| {
                    matches!(item.reason.as_str(), "quotaExceeded" | "dailyLimitExceeded")
                };
                eprintln!("[youtube] {step} refused status={status}");
                Err(match status {
                    403 if reasons.iter().any(used_up) => Fault::Quota,
                    400 => Fault::Rejected,
                    404 => Fault::NotFound,
                    _ => Fault::Failed,
                })
            }
        };
        // 途中断开了：晚到的回答一律丢掉，连失败的原因也不当真。
        if (self.wanted)() {
            parsed
        } else {
            Err(Fault::Stopped)
        }
    }

    /// 这个授权名下的频道。
    pub(crate) async fn channels(&self) -> Result<Vec<ChannelItem>, Fault> {
        let list: List<ChannelItem> = self
            .get(
                "channels",
                &format!("{}/channels", self.endpoints.data),
                &[
                    ("part", "snippet,contentDetails,statistics"),
                    ("mine", "true"),
                    ("maxResults", "50"),
                ],
            )
            .await?;
        Ok(list.items)
    }

    /// 一个频道此刻的样子：数字与最近 50 条视频。
    pub(crate) async fn snapshot(&self, item: &ChannelItem) -> Result<YouTubeChannel, Fault> {
        let mut videos = self
            .videos(&item.content_details.related_playlists.uploads)
            .await?;
        if self.access.watch_time && !videos.is_empty() {
            match self.watch_time(&item.id, &videos).await {
                Ok(times) => {
                    for video in &mut videos {
                        if let Some((seconds, percent)) = times.get(&video.id) {
                            video.avg_view_seconds = *seconds;
                            video.avg_view_percent = *percent;
                        }
                    }
                }
                Err(Fault::Stopped) => return Err(Fault::Stopped),
                // 别的列照常；这两列留空，下次刷新再取。
                Err(_) => {}
            }
        }
        let numbers = &item.statistics;
        let subscribers = count(numbers.subscriber_count.as_ref());
        Ok(YouTubeChannel {
            fetched_ms: millis(Utc::now()),
            url: format!("https://www.youtube.com/channel/{}", item.id),
            id: item.id.clone(),
            title: item.snippet.title.clone(),
            subscribers: subscribers.filter(|_| !numbers.hidden_subscriber_count),
            views: count(numbers.view_count.as_ref()).unwrap_or_default(),
            video_count: count(numbers.video_count.as_ref()).unwrap_or_default(),
            watch_time: self.access.watch_time,
            videos,
        })
    }

    async fn videos(&self, uploads: &str) -> Result<Vec<YouTubeVideo>, Fault> {
        let listed: Result<List<PlaylistItem>, Fault> = self
            .get(
                "uploads",
                &format!("{}/playlistItems", self.endpoints.data),
                &[
                    ("part", "contentDetails"),
                    ("playlistId", uploads),
                    ("maxResults", VIDEO_COUNT),
                ],
            )
            .await;
        let ids: Vec<String> = match listed {
            Ok(list) => list
                .items
                .into_iter()
                .map(|i| i.content_details.video_id)
                .collect(),
            // 从没传过视频的频道，这张列表不存在。
            Err(Fault::NotFound) => Vec::new(),
            Err(other) => return Err(other),
        };
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let list: List<VideoItem> = self
            .get(
                "videos",
                &format!("{}/videos", self.endpoints.data),
                &[
                    ("part", "snippet,status,statistics"),
                    ("id", &ids.join(",")),
                    ("maxResults", VIDEO_COUNT),
                ],
            )
            .await?;
        let mut found: HashMap<String, VideoItem> =
            list.items.into_iter().map(|v| (v.id.clone(), v)).collect();
        // 次序照上传列表（最新在前）；删掉或处理中的视频只在列表里有，跳过。
        Ok(ids
            .iter()
            .filter_map(|id| found.remove(id))
            .map(|v| YouTubeVideo {
                url: format!("https://www.youtube.com/watch?v={}", v.id),
                id: v.id,
                title: v.snippet.title,
                visibility: v.status.privacy_status,
                published_ms: millis(v.snippet.published_at),
                views: count(v.statistics.view_count.as_ref()),
                likes: count(v.statistics.like_count.as_ref()),
                comments: count(v.statistics.comment_count.as_ref()),
                avg_view_seconds: None,
                avg_view_percent: None,
            })
            .collect())
    }

    /// 视频编号 → （平均观看秒数，平均看完百分比）。先按编号筛这些视频；YouTube 不接受就取
    /// 频道观看最多的 200 条再对上，对不上的留空。
    async fn watch_time(
        &self,
        channel: &str,
        videos: &[YouTubeVideo],
    ) -> Result<HashMap<String, (Option<f64>, Option<f64>)>, Fault> {
        #[allow(clippy::cast_possible_truncation)]
        let day = |ms: f64| {
            let at = Utc
                .timestamp_millis_opt(ms as i64)
                .earliest()
                .unwrap_or_default();
            // 报告按太平洋时间分日。
            at.with_timezone(&Los_Angeles).date_naive().to_string()
        };
        let first = videos
            .iter()
            .map(|v| v.published_ms)
            .fold(f64::INFINITY, f64::min);
        let (from, to) = (day(first), day(millis(Utc::now())));
        let ids = videos.iter().map(|v| v.id.as_str()).collect::<Vec<_>>();
        let (owner, only) = (
            format!("channel=={channel}"),
            format!("video=={}", ids.join(",")),
        );
        let mut query = vec![
            ("ids", owner.as_str()),
            ("startDate", &from),
            ("endDate", &to),
            ("metrics", "views,averageViewDuration,averageViewPercentage"),
            ("dimensions", "video"),
            ("sort", "-views"),
            ("maxResults", REPORT_ROWS),
            ("filters", &only),
        ];
        let mut report = self.get("reports", &self.endpoints.reports, &query).await;
        if matches!(report, Err(Fault::Rejected)) {
            query.pop();
            report = self.get("reports", &self.endpoints.reports, &query).await;
        }
        let report: Report = report?;
        let column = |name: &str| report.column_headers.iter().position(|c| c.name == name);
        let (id, seconds, percent) = (
            column("video").ok_or(Fault::Failed)?,
            column("averageViewDuration").ok_or(Fault::Failed)?,
            column("averageViewPercentage").ok_or(Fault::Failed)?,
        );
        let number = |row: &[serde_json::Value], at: usize| row.get(at)?.as_f64();
        Ok(report
            .rows
            .iter()
            .filter_map(|row| {
                let video = row.get(id)?.as_str()?.to_owned();
                Some((video, (number(row, seconds), number(row, percent))))
            })
            .collect())
    }
}

/// 额度恢复的时刻：下一个太平洋时间零点（夏令时照算）。
pub(crate) fn quota_resets(now: DateTime<Utc>) -> DateTime<Utc> {
    let tomorrow = now.with_timezone(&Los_Angeles).date_naive() + Days::new(1);
    Los_Angeles
        .from_local_datetime(&tomorrow.and_time(NaiveTime::MIN))
        .earliest()
        .map_or(now + Days::new(1), |at| at.with_timezone(&Utc))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_quota_comes_back_at_pacific_midnight() {
        let resets = |now: &str| quota_resets(now.parse().unwrap()).to_rfc3339();
        // 冬令时 UTC-8，夏令时 UTC-7；切换那天（2026-03-08）前后各算各的。
        assert_eq!(resets("2026-12-25T18:00:00Z"), "2026-12-26T08:00:00+00:00");
        assert_eq!(resets("2026-12-26T07:59:00Z"), "2026-12-26T08:00:00+00:00");
        assert_eq!(resets("2026-07-01T18:00:00Z"), "2026-07-02T07:00:00+00:00");
        assert_eq!(resets("2026-03-08T18:00:00Z"), "2026-03-09T07:00:00+00:00");
    }
}
