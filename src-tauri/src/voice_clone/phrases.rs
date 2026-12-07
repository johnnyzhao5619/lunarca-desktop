//! 常用句（PRD-22-064，TDD-18 §6.8）：按账户存在本机，至多 [`MAX_PHRASES`] 条，每条上限同草稿正文。
//!
//! 和 [`super::account_state`] 同目录、分文件：那份只有操作 ID 与布尔标记，常用句是用户正文。第一次
//! 读取时预置一条披露句（PRD-22-053，可改可删），之后文件在就不再预置——删光了也不补回来。

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::preview_mode::MAX_SENTENCE_CHARS;

/// 文件名（只在这里写一处）。
pub const PHRASES_FILE: &str = "voice-clone-phrases.json";

/// 每个账户至多存几条。
pub const MAX_PHRASES: usize = 30;

/// 一条常用句。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, specta::Type)]
#[serde(deny_unknown_fields)]
pub struct Phrase {
    /// 本机生成的标识（排序、修改、删除、填入都按它）。
    pub id: String,
    /// 正文。
    pub text: String,
}

/// 文件内容。
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PhrasesFile {
    phrases: Vec<Phrase>,
}

/// 改常用句被拒的原因。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PhraseError {
    /// 正文为空或超过上限。
    Invalid,
    /// 已存满。
    Full,
    /// 没有这一条（另一处已删）。
    Missing,
}

/// 某账户的常用句文件路径。
#[must_use]
pub fn phrases_path(account_dir: &Path) -> PathBuf {
    account_dir.join(PHRASES_FILE)
}

/// 读；文件不在时以预置的披露句初始化并写下。坏文件按空列表（不阻塞使用，下次写入覆盖）。
///
/// # Errors
/// 初始化时写入失败。
pub fn load_or_init(account_dir: &Path, disclosure: &str) -> std::io::Result<Vec<Phrase>> {
    match std::fs::read(phrases_path(account_dir)) {
        Ok(bytes) => Ok(serde_json::from_slice::<PhrasesFile>(&bytes)
            .map(|file| file.phrases)
            .unwrap_or_default()),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let phrases = vec![Phrase {
                id: new_id(),
                text: disclosure.to_owned(),
            }];
            save(account_dir, &phrases)?;
            Ok(phrases)
        }
        Err(err) => Err(err),
    }
}

/// 写（先写临时文件再改名，崩溃不留半截）。
///
/// # Errors
/// 目录创建、写入或改名失败。
pub fn save(account_dir: &Path, phrases: &[Phrase]) -> std::io::Result<()> {
    std::fs::create_dir_all(account_dir)?;
    let path = phrases_path(account_dir);
    let tmp = path.with_extension("json.tmp");
    let file = PhrasesFile {
        phrases: phrases.to_vec(),
    };
    let bytes = serde_json::to_vec_pretty(&file).map_err(std::io::Error::other)?;
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(tmp, path)
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn checked(text: &str) -> Result<String, PhraseError> {
    let text = text.trim();
    if text.is_empty() || text.chars().count() > MAX_SENTENCE_CHARS {
        return Err(PhraseError::Invalid);
    }
    Ok(text.to_owned())
}

/// 加在末尾。
///
/// # Errors
/// 正文不合要求或已满。
pub fn add(phrases: &mut Vec<Phrase>, text: &str) -> Result<(), PhraseError> {
    let text = checked(text)?;
    if phrases.len() >= MAX_PHRASES {
        return Err(PhraseError::Full);
    }
    phrases.push(Phrase { id: new_id(), text });
    Ok(())
}

/// 改一条的正文。
///
/// # Errors
/// 正文不合要求或没有这一条。
pub fn update(phrases: &mut [Phrase], id: &str, text: &str) -> Result<(), PhraseError> {
    let text = checked(text)?;
    let phrase = phrases
        .iter_mut()
        .find(|p| p.id == id)
        .ok_or(PhraseError::Missing)?;
    phrase.text = text;
    Ok(())
}

/// 删一条（没有就当已删）。
pub fn remove(phrases: &mut Vec<Phrase>, id: &str) {
    phrases.retain(|p| p.id != id);
}

/// 把一条挪到 `to`（越界即放到末尾）。
///
/// # Errors
/// 没有这一条。
pub fn move_to(phrases: &mut Vec<Phrase>, id: &str, to: usize) -> Result<(), PhraseError> {
    let from = phrases
        .iter()
        .position(|p| p.id == id)
        .ok_or(PhraseError::Missing)?;
    let phrase = phrases.remove(from);
    phrases.insert(to.min(phrases.len()), phrase);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISCLOSURE: &str = "Quick note: some of what you hear is my synthesized voice.";

    fn texts(phrases: &[Phrase]) -> Vec<&str> {
        phrases.iter().map(|p| p.text.as_str()).collect()
    }

    #[test]
    fn the_first_read_seeds_the_disclosure_once_and_accounts_stay_apart() {
        let root = tempfile::tempdir().unwrap();
        let a = root.path().join("accounts").join("a");
        let b = root.path().join("accounts").join("b");
        let mut phrases = load_or_init(&a, DISCLOSURE).unwrap();
        assert_eq!(texts(&phrases), [DISCLOSURE]);
        add(&mut phrases, "Sorry, could you repeat that?").unwrap();
        save(&a, &phrases).unwrap();
        assert_eq!(load_or_init(&a, "other").unwrap(), phrases);
        assert_eq!(texts(&load_or_init(&b, DISCLOSURE).unwrap()), [DISCLOSURE]);

        // 删光了也不补回预置句。
        let first = phrases[0].id.clone();
        remove(&mut phrases, &first);
        let second = phrases[0].id.clone();
        remove(&mut phrases, &second);
        save(&a, &phrases).unwrap();
        assert!(load_or_init(&a, DISCLOSURE).unwrap().is_empty());
    }

    #[test]
    fn text_is_trimmed_bounded_and_the_list_holds_at_most_thirty() {
        let mut phrases = Vec::new();
        assert_eq!(add(&mut phrases, "   "), Err(PhraseError::Invalid));
        assert_eq!(
            add(&mut phrases, &"a".repeat(MAX_SENTENCE_CHARS + 1)),
            Err(PhraseError::Invalid)
        );
        add(&mut phrases, &"字".repeat(MAX_SENTENCE_CHARS)).unwrap();
        add(&mut phrases, "  Thanks!  ").unwrap();
        assert_eq!(phrases[1].text, "Thanks!");
        for i in phrases.len()..MAX_PHRASES {
            add(&mut phrases, &format!("line {i}")).unwrap();
        }
        assert_eq!(add(&mut phrases, "one more"), Err(PhraseError::Full));
        let id = phrases[1].id.clone();
        assert_eq!(update(&mut phrases, &id, ""), Err(PhraseError::Invalid));
        update(&mut phrases, &id, "Thank you!").unwrap();
        assert_eq!(phrases[1].text, "Thank you!");
        assert_eq!(update(&mut phrases, "gone", "x"), Err(PhraseError::Missing));
    }

    #[test]
    fn moving_reorders_and_clamps_past_the_end() {
        let mut phrases = Vec::new();
        for text in ["a", "b", "c"] {
            add(&mut phrases, text).unwrap();
        }
        let c = phrases[2].id.clone();
        move_to(&mut phrases, &c, 0).unwrap();
        assert_eq!(texts(&phrases), ["c", "a", "b"]);
        move_to(&mut phrases, &c, 99).unwrap();
        assert_eq!(texts(&phrases), ["a", "b", "c"]);
        assert_eq!(move_to(&mut phrases, "gone", 0), Err(PhraseError::Missing));
    }

    #[test]
    fn a_damaged_file_reads_as_empty_without_reseeding() {
        let root = tempfile::tempdir().unwrap();
        std::fs::write(phrases_path(root.path()), b"{not json").unwrap();
        assert!(load_or_init(root.path(), DISCLOSURE).unwrap().is_empty());
    }
}
