//! 「说过的话」：本机合成历史（试听与会议分身共用，PRD-22-042 / 043、TDD-18 §6.5）。
//!
//! 每合成一句就把实际播出的音频存在本机（播完的是整句；中途停下的只存已播出的部分，标为不完整）：
//! `<应用数据目录>/accounts/<账户键>/voice-clone-history/`，一句一个 `<id>.pcm`（24 kHz 单声道 16 位
//! 小端，与播放层同格式），外加一份 `index.json` 记时间、来源、声线、语速与正文。按账户隔离：换账户
//! 看不到上一个账户的记录；停用、卸载与收尾都不删它（与库文件同口径，见 TDD-18 §6.1）。不放进库里。
//!
//! 试听时正文、声线与语速都与某条完整播完的记录相同（不论来源），直接播这里存的那一句
//! （[`History::find`]），不联网、不计量。保留条数由设置 [`KEEP_KEY`] 决定（`0` = 全部保留），超出时
//! 从最旧的删起；也可逐条删除（[`History::delete`]）。
//!
//! 日志里不记正文与音频；出错只报错误种类。

use std::path::{Path, PathBuf};

use luna_core::SpeakSpeed;
use serde::{Deserialize, Serialize};

/// 一句从哪里来。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TakeSource {
    /// 试听。
    Preview,
    /// 会议分身里助手送来的稿。
    Assistant,
    /// 会议分身里自己输入的稿。
    Local,
}

/// 记录目录名（只在这里写一处）。
pub const HISTORY_DIR: &str = "voice-clone-history";

/// 索引文件名。
const INDEX_FILE: &str = "index.json";

/// 设置：保留最近多少条（`0` = 全部保留）。
pub const KEEP_KEY: &str = "voice_clone.history_keep";

/// 保留条数的上限（注册表声明的范围）。
pub const KEEP_MAX: u32 = 1000;

/// 一条合成记录。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct HistoryEntry {
    /// 记录 ID（也是音频文件名）。
    pub id: String,
    /// 合成完成的时刻（Unix 秒）。
    pub created_at: u32,
    /// 来源。
    pub source: TakeSource,
    /// Lunarca 声线 ID。
    pub voice_id: String,
    /// 声线显示名（声线日后删了也照样能认出是哪条）。
    pub voice_label: String,
    /// 语速（整数百分比）。
    pub speed_percent: u8,
    /// 正文。
    pub text: String,
    /// 时长（毫秒）。
    pub duration_ms: u32,
    /// 是否完整播完（`false` = 中途停下，只存了已播出的部分）。
    pub complete: bool,
}

impl HistoryEntry {
    /// 这条记录是不是这句话、这条声线、这个语速合成的（不论来源）。
    #[must_use]
    pub fn matches(&self, key: &TakeKey<'_>) -> bool {
        self.voice_id == key.voice_id
            && self.speed_percent == key.speed.percent()
            && self.text == key.text
    }
}

/// 「同一句」的判据：正文、声线、语速。
#[derive(Clone, Copy, Debug)]
pub struct TakeKey<'a> {
    /// 正文（原样比较）。
    pub text: &'a str,
    /// 声线 ID。
    pub voice_id: &'a str,
    /// 语速。
    pub speed: SpeakSpeed,
}

/// 新记录的内容（ID 与时刻由 [`History::add`] 给）。
#[derive(Clone, Debug)]
pub struct NewTake {
    /// 来源。
    pub source: TakeSource,
    /// 声线 ID。
    pub voice_id: String,
    /// 声线显示名。
    pub voice_label: String,
    /// 语速。
    pub speed: SpeakSpeed,
    /// 正文。
    pub text: String,
    /// 是否完整播完。
    pub complete: bool,
}

/// 保留条数：`None` = 全部保留。
#[must_use]
pub fn keep_from_setting(value: Option<i64>) -> Option<u32> {
    value
        .and_then(|v| u32::try_from(v).ok())
        .filter(|&v| v > 0)
        .map(|v| v.min(KEEP_MAX))
}

/// 某账户的记录目录。
#[must_use]
pub fn dir_for(data_dir: &Path, account_key: &str) -> PathBuf {
    data_dir
        .join("accounts")
        .join(account_key)
        .join(HISTORY_DIR)
}

/// 记录 ID 只许 UUID 的字符：从界面来的 ID 拼成路径前必须先过这一关。
fn safe_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_hexdigit() || c == '-')
}

/// 一个账户的合成记录（最旧的在前）。
#[derive(Debug)]
pub struct History {
    dir: PathBuf,
    entries: Vec<HistoryEntry>,
    /// 打开时索引读到了（或本来没有）：[`Self::sweep`] 才可清理。
    settled: bool,
}

impl History {
    /// 打开：读索引，丢掉音频文件已不在的条目。索引坏了按空（下次写入覆盖）。只读，不动盘上的文件
    /// （别的线程只读一条音频时也用它）。
    #[must_use]
    pub fn open(dir: PathBuf) -> Self {
        let (entries, settled): (Vec<HistoryEntry>, bool) =
            match std::fs::read(dir.join(INDEX_FILE)) {
                Ok(bytes) => (serde_json::from_slice(&bytes).unwrap_or_default(), true),
                Err(err) => (Vec::new(), err.kind() == std::io::ErrorKind::NotFound),
            };
        let entries = entries
            .into_iter()
            .filter(|e| safe_id(&e.id) && dir.join(audio_name(&e.id)).is_file())
            .collect();
        Self {
            dir,
            entries,
            settled,
        }
    }

    /// 删掉索引里没有的音频与临时文件：写音频后、写索引前崩溃，或索引坏了，留下的音频没有正文与
    /// 声线，界面上列不出来，也就删不掉。只由唯一的写入方（编排线程）在打开后调用；索引读不出来
    /// （权限等）时不动盘上的文件。
    pub fn sweep(&self) {
        if self.settled {
            remove_strays(&self.dir, &self.entries);
        }
    }

    /// 记录所在目录。
    #[must_use]
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// 全部记录（最旧的在前）。
    #[must_use]
    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    /// 同一句最近一条完整播完的记录（停下的那条只是半句，不能代替重新合成）。
    #[must_use]
    pub fn find(&self, key: &TakeKey<'_>) -> Option<&HistoryEntry> {
        self.entries
            .iter()
            .rev()
            .find(|e| e.complete && e.matches(key))
    }

    /// 某条记录。
    #[must_use]
    pub fn get(&self, id: &str) -> Option<&HistoryEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// 读一条记录的音频。
    ///
    /// # Errors
    /// 没有这条记录或读不出来。
    pub fn pcm(&self, id: &str) -> std::io::Result<Vec<i16>> {
        if !safe_id(id) || self.get(id).is_none() {
            return Err(std::io::ErrorKind::NotFound.into());
        }
        let bytes = std::fs::read(self.dir.join(audio_name(id)))?;
        Ok(bytes
            .chunks_exact(2)
            .map(|pair| i16::from_le_bytes([pair[0], pair[1]]))
            .collect())
    }

    /// 存一句：先写音频、再写索引（都是写临时文件再改名），然后按保留条数删最旧的。
    ///
    /// # Errors
    /// 写盘失败（已写的音频会删掉，不留孤儿）。
    pub fn add(
        &mut self,
        take: NewTake,
        pcm: &[i16],
        created_at: u32,
        keep: Option<u32>,
    ) -> std::io::Result<HistoryEntry> {
        std::fs::create_dir_all(&self.dir)?;
        let id = uuid::Uuid::now_v7().to_string();
        let audio = self.dir.join(audio_name(&id));
        let bytes: Vec<u8> = pcm.iter().flat_map(|s| s.to_le_bytes()).collect();
        write_atomic(&audio, &bytes)?;
        let samples = u64::try_from(pcm.len()).unwrap_or(u64::MAX);
        let entry = HistoryEntry {
            id,
            created_at,
            source: take.source,
            voice_id: take.voice_id,
            voice_label: take.voice_label,
            speed_percent: take.speed.percent(),
            text: take.text,
            complete: take.complete,
            duration_ms: u32::try_from(
                samples * 1000 / u64::from(luna_audio::SPEAK_PCM_SAMPLE_RATE),
            )
            .unwrap_or(u32::MAX),
        };
        self.entries.push(entry.clone());
        self.trim(keep);
        if let Err(err) = self.write_index() {
            self.entries.retain(|e| e.id != entry.id);
            let _ = std::fs::remove_file(&audio);
            return Err(err);
        }
        Ok(entry)
    }

    /// 删一条（连音频）。没有这条返回 `false`。
    ///
    /// # Errors
    /// 索引写不进去（这时内存里也不删，界面照旧列着）。
    pub fn delete(&mut self, id: &str) -> std::io::Result<bool> {
        let Some(at) = self.entries.iter().position(|e| e.id == id) else {
            return Ok(false);
        };
        let entry = self.entries.remove(at);
        if let Err(err) = self.write_index() {
            self.entries.insert(at, entry);
            return Err(err);
        }
        let _ = std::fs::remove_file(self.dir.join(audio_name(&entry.id)));
        Ok(true)
    }

    /// 按保留条数删最旧的；删了就重写索引。返回删了几条。
    ///
    /// # Errors
    /// 索引写不进去。
    pub fn prune(&mut self, keep: Option<u32>) -> std::io::Result<usize> {
        let removed = self.trim(keep);
        if removed > 0 {
            self.write_index()?;
        }
        Ok(removed)
    }

    fn trim(&mut self, keep: Option<u32>) -> usize {
        let Some(keep) = keep.and_then(|k| usize::try_from(k).ok()) else {
            return 0;
        };
        let excess = self.entries.len().saturating_sub(keep);
        for old in self.entries.drain(..excess) {
            let _ = std::fs::remove_file(self.dir.join(audio_name(&old.id)));
        }
        excess
    }

    fn write_index(&self) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(&self.entries).map_err(std::io::Error::other)?;
        write_atomic(&self.dir.join(INDEX_FILE), &bytes)
    }
}

fn audio_name(id: &str) -> String {
    format!("{id}.pcm")
}

/// 删掉目录里索引没列的音频与临时文件（只动 `.pcm` / `.tmp`，别的文件不碰）。
fn remove_strays(dir: &Path, entries: &[HistoryEntry]) {
    let Ok(listing) = std::fs::read_dir(dir) else {
        return;
    };
    for item in listing.flatten() {
        let name = item.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        let stray = name.ends_with(".tmp")
            || name
                .strip_suffix(".pcm")
                .is_some_and(|id| !entries.iter().any(|e| e.id == id));
        if stray {
            let _ = std::fs::remove_file(item.path());
        }
    }
}

fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    let tmp = PathBuf::from(tmp);
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn take(source: TakeSource, text: &str, speed: u8) -> NewTake {
        NewTake {
            source,
            voice_id: "v1".into(),
            voice_label: "Me".into(),
            speed: SpeakSpeed::from_percent(speed.into()).unwrap(),
            text: text.into(),
            complete: true,
        }
    }

    fn key(text: &str, speed: u8) -> TakeKey<'_> {
        TakeKey {
            text,
            voice_id: "v1",
            speed: SpeakSpeed::from_percent(speed.into()).unwrap(),
        }
    }

    #[test]
    fn a_take_round_trips_and_is_found_only_when_nothing_changed() {
        let root = tempfile::tempdir().unwrap();
        let dir = dir_for(root.path(), "acct");
        let mut history = History::open(dir.clone());
        let pcm: Vec<i16> = (0..24_000)
            .map(|i| i16::try_from(i % 300).unwrap())
            .collect();
        let entry = history
            .add(
                take(TakeSource::Preview, "Hello there.", 100),
                &pcm,
                1_700_000_000,
                None,
            )
            .unwrap();
        assert_eq!(entry.duration_ms, 1000);

        let reopened = History::open(dir);
        assert_eq!(reopened.entries(), std::slice::from_ref(&entry));
        assert_eq!(reopened.pcm(&entry.id).unwrap(), pcm);
        assert!(reopened.find(&key("Hello there.", 100)).is_some());
        // 任一项变了都不算同一句。
        assert!(
            reopened.find(&key("Hello there", 100)).is_none(),
            "改了正文"
        );
        assert!(
            reopened.find(&key("Hello there.", 90)).is_none(),
            "改了语速"
        );
        let other_voice = TakeKey {
            voice_id: "v2",
            ..key("Hello there.", 100)
        };
        assert!(reopened.find(&other_voice).is_none(), "换了声线");
    }

    #[test]
    fn the_oldest_takes_roll_off_once_over_the_limit_and_zero_keeps_everything() {
        let root = tempfile::tempdir().unwrap();
        let dir = dir_for(root.path(), "acct");
        let mut history = History::open(dir.clone());
        let ids: Vec<String> = (0..5)
            .map(|n| {
                history
                    .add(
                        take(TakeSource::Preview, &format!("line {n}"), 100),
                        &[1, 2],
                        n,
                        None,
                    )
                    .unwrap()
                    .id
            })
            .collect();
        assert_eq!(history.entries().len(), 5, "没设上限：全部保留");

        let kept = history
            .add(take(TakeSource::Preview, "line 5", 100), &[3], 5, Some(3))
            .unwrap();
        let texts: Vec<&str> = history.entries().iter().map(|e| e.text.as_str()).collect();
        assert_eq!(texts, ["line 3", "line 4", "line 5"]);
        for gone in &ids[..3] {
            assert!(
                !dir.join(audio_name(gone)).exists(),
                "删掉的记录连音频一起删"
            );
        }
        assert!(dir.join(audio_name(&kept.id)).exists());

        assert_eq!(history.prune(Some(1)).unwrap(), 2, "调小上限即刻滚动删除");
        assert_eq!(History::open(dir).entries().len(), 1);
    }

    #[test]
    fn the_setting_reads_zero_or_garbage_as_keep_everything() {
        assert_eq!(keep_from_setting(None), None);
        assert_eq!(keep_from_setting(Some(0)), None);
        assert_eq!(keep_from_setting(Some(-3)), None);
        assert_eq!(keep_from_setting(Some(20)), Some(20));
        assert_eq!(keep_from_setting(Some(5_000)), Some(KEEP_MAX));
    }

    #[test]
    fn ids_from_outside_never_reach_the_file_system_and_accounts_are_apart() {
        let root = tempfile::tempdir().unwrap();
        let mut mine = History::open(dir_for(root.path(), "a"));
        mine.add(take(TakeSource::Preview, "x", 100), &[1], 1, None)
            .unwrap();
        assert!(mine.pcm("../index").is_err());
        assert!(mine.pcm("not-listed-0000").is_err());
        assert!(History::open(dir_for(root.path(), "b"))
            .entries()
            .is_empty());
    }

    #[test]
    fn entries_whose_audio_is_gone_are_dropped_on_open() {
        let root = tempfile::tempdir().unwrap();
        let dir = dir_for(root.path(), "acct");
        let mut history = History::open(dir.clone());
        let entry = history
            .add(take(TakeSource::Preview, "x", 100), &[1], 1, None)
            .unwrap();
        std::fs::remove_file(dir.join(audio_name(&entry.id))).unwrap();
        assert!(History::open(dir).entries().is_empty());
    }

    #[test]
    fn a_stopped_take_is_listed_but_never_stands_in_for_the_sentence() {
        let root = tempfile::tempdir().unwrap();
        let mut history = History::open(dir_for(root.path(), "acct"));
        let half = history
            .add(
                NewTake {
                    complete: false,
                    ..take(TakeSource::Preview, "Half.", 100)
                },
                &[1, 2],
                1,
                None,
            )
            .unwrap();
        assert!(!half.complete);
        assert_eq!(history.entries().len(), 1, "停下的一句照样列出、可播");
        assert!(
            history.find(&key("Half.", 100)).is_none(),
            "半句不能代替重新合成"
        );
        let whole = history
            .add(take(TakeSource::Preview, "Half.", 100), &[1, 2, 3], 2, None)
            .unwrap();
        assert_eq!(
            history.find(&key("Half.", 100)).map(|e| &e.id),
            Some(&whole.id)
        );
    }

    #[test]
    fn one_take_can_be_deleted_with_its_audio() {
        let root = tempfile::tempdir().unwrap();
        let dir = dir_for(root.path(), "acct");
        let mut history = History::open(dir.clone());
        let gone = history
            .add(take(TakeSource::Preview, "a", 100), &[1], 1, None)
            .unwrap();
        let kept = history
            .add(take(TakeSource::Assistant, "b", 100), &[2], 2, None)
            .unwrap();
        assert!(history.delete(&gone.id).unwrap());
        assert!(!history.delete(&gone.id).unwrap(), "再删一次：没有这条");
        assert!(!history.delete("../index").unwrap(), "外来 ID 不碰文件系统");
        assert!(!dir.join(audio_name(&gone.id)).exists());
        assert_eq!(History::open(dir).entries(), std::slice::from_ref(&kept));
    }

    #[test]
    fn audio_the_index_does_not_list_is_swept_by_the_writer() {
        let root = tempfile::tempdir().unwrap();
        let dir = dir_for(root.path(), "acct");
        let mut history = History::open(dir.clone());
        let entry = history
            .add(take(TakeSource::Preview, "x", 100), &[1], 1, None)
            .unwrap();
        std::fs::write(dir.join("0190-stray.pcm"), [0u8; 4]).unwrap();
        std::fs::write(dir.join("index.json.tmp"), b"{").unwrap();
        std::fs::write(dir.join("notes.txt"), b"keep").unwrap();
        let reopened = History::open(dir.clone());
        assert!(dir.join("0190-stray.pcm").exists(), "只读打开不动盘");
        reopened.sweep();
        assert_eq!(reopened.entries(), std::slice::from_ref(&entry));
        assert!(dir.join(audio_name(&entry.id)).exists());
        assert!(!dir.join("0190-stray.pcm").exists());
        assert!(!dir.join("index.json.tmp").exists());
        assert!(dir.join("notes.txt").exists(), "别的文件不碰");
    }

    /// 会议分身说的一句（助手稿或自己输入）照样进记录，试听同一句、同一声线与语速时直接重播它。
    #[test]
    fn any_complete_take_of_the_same_sentence_replays_whatever_its_source() {
        let root = tempfile::tempdir().unwrap();
        let mut history = History::open(dir_for(root.path(), "acct"));
        let spoken = history
            .add(take(TakeSource::Local, "Same.", 100), &[1, 2], 1, None)
            .unwrap();
        assert_eq!(
            history.find(&key("Same.", 100)).map(|e| &e.id),
            Some(&spoken.id)
        );
        let reopened = History::open(dir_for(root.path(), "acct"));
        assert_eq!(reopened.entries()[0].source, TakeSource::Local);
    }
}
