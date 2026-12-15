//! 日志里的笔记身份（TDD-12 脱敏）：笔记路径本身就可能是私人信息（文件名常就是标题），
//! 逐篇日志只记路径的不可逆短标识，足够把同一篇的几行日志串起来，又读不出是哪篇。

use sha2::Digest as _;

/// 路径的 SHA-256 前 8 位十六进制。
pub(crate) fn path_tag(rel: &str) -> String {
    let digest = sha2::Sha256::digest(rel.as_bytes());
    digest[..4].iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::path_tag;

    #[test]
    fn path_tag_is_short_stable_and_hides_the_name() {
        let tag = path_tag("项目/北极星项目.md");
        assert_eq!(tag.len(), 8);
        assert!(tag.chars().all(|c| c.is_ascii_hexdigit()));
        assert_eq!(tag, path_tag("项目/北极星项目.md"));
        assert_ne!(tag, path_tag("项目/供应商合同.md"));
        assert!(!tag.contains("北极星"));
    }

    /// 一条 `eprintln!(…)` 调用里插值了笔记路径就返回它（`path_tag(…)` 包住的不算）。
    fn leaks_path(call: &str) -> bool {
        let mut rest = call.to_owned();
        while let Some(start) = rest.find("path_tag(") {
            let end = rest[start..]
                .find(')')
                .map_or(rest.len(), |i| start + i + 1);
            rest.replace_range(start..end, "");
        }
        if rest.contains(".display()") {
            return true;
        }
        const NAMES: [&str; 6] = ["rel", "note_rel", "rel_path", "note_path", "path", "dest"];
        rest.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
            .any(|word| NAMES.contains(&word))
    }

    fn eprintln_calls(source: &str) -> Vec<String> {
        let body = source.split("#[cfg(test)]").next().unwrap_or(source);
        body.match_indices("eprintln!(")
            .map(|(at, _)| {
                let tail = &body[at..];
                tail[..tail.find(");").map_or(tail.len(), |i| i + 2)].to_owned()
            })
            .collect()
    }

    /// 源码守护：嵌入、检索、图谱与导出的日志不插值笔记路径，只能经 `path_tag`。
    #[test]
    fn embed_and_retrieval_logs_never_interpolate_note_paths() {
        let sources = [
            ("ipc/embed.rs", include_str!("ipc/embed.rs")),
            ("ipc/knowledge.rs", include_str!("ipc/knowledge.rs")),
            ("ipc/memory.rs", include_str!("ipc/memory.rs")),
            ("ipc/chat.rs", include_str!("ipc/chat.rs")),
            ("ipc/graph.rs", include_str!("ipc/graph.rs")),
            ("ipc/playback.rs", include_str!("ipc/playback.rs")),
        ];
        let mut checked = 0;
        for (name, source) in sources {
            for call in eprintln_calls(source) {
                assert!(!leaks_path(&call), "{name}: {call}");
                checked += 1;
            }
        }
        assert!(checked >= 5, "守护没读到日志调用：{checked}");
    }

    /// 反向夹具：守护自己得认得出泄漏，否则上面那条永远是绿的。
    #[test]
    fn the_guard_flags_a_leaking_call() {
        assert!(leaks_path(r#"eprintln!("[embed] {rel} 失败：{code}");"#));
        assert!(leaks_path(
            r#"eprintln!("[x] 跳过（{}）", dest.display());"#
        ));
        assert!(leaks_path(r#"eprintln!("[x] {}", rel);"#));
        assert!(!leaks_path(
            r#"eprintln!("[embed] {} 失败：{code}", path_tag(&rel));"#
        ));
        assert!(!leaks_path(r#"eprintln!("[embed] 失败：{code}");"#));
    }
}
