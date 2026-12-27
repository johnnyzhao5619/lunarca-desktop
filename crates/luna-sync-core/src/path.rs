//! 路径名的比较口径（纯逻辑，无 IO）：NFC 规范化与「NFC + 小写」的名字比较键。
//! 本机库、同步引擎与网页版用的是这同一份（ADR-148 ⑥、ADR-177 ⑥）。

/// NFC 规范化。只用于**比较与显示**，从不用来改写路径：macOS 列目录给的是文件落盘时的形态
/// （可能是 NFD），按路径查找却不分两种形态；Linux / Windows 的文件系统则两种形态是两个
/// 名字。所以路径照原样存、照原样开，只在比较时两边都过一遍这里（ADR-148 ⑥）。
#[must_use]
pub fn nfc(text: &str) -> std::borrow::Cow<'_, str> {
    icu_normalizer::ComposingNormalizerBorrowed::new_nfc().normalize(text)
}

/// 名字比较键：NFC + 小写。链接解析（`luna_vault::graph::LinkIndex`）、改名重构的候选名与
/// `[[` 补全共用这一个口径——各写一份，就会出现「图谱里连得上、补全里搜不到」。
#[must_use]
pub fn name_key(text: &str) -> String {
    nfc(text).to_lowercase()
}

/// 同步范围里 `.luna/` 下要带上的东西（TDD-12 §10.2 数据范围）：库级设置与随库边车。
pub const LUNA_SYNCED_FILE: &str = ".luna/settings.toml";
pub const LUNA_SYNCED_DIR: &str = ".luna/sidecars";

/// 同步只碰同步范围内的路径：点开头的路径段一律不碰（`.trash/`、`.obsidian/`、临时文件），
/// `.luna/` 下只许库级设置与边车。
///
/// 放宽范围时，各设备要忘掉游标重新对账一次：此前跳过的云端条目已经在游标之前，不会再来。
#[must_use]
pub fn in_sync_scope(rel: &str) -> bool {
    // `settings.toml` 要单独判：此前与边车目录共用「截掉目录前缀再查点开头」，按边车目录的
    // 长度截它得到 `.toml`，于是扫描列进来的文件读时被判越界，整轮中止（2026-10-11 真机）。
    if rel == LUNA_SYNCED_FILE {
        return true;
    }
    if let Some(rest) = rel.strip_prefix(&format!("{LUNA_SYNCED_DIR}/")) {
        return !rest
            .split('/')
            .any(|part| part.is_empty() || part.starts_with('.'));
    }
    !rel.split('/')
        .any(|part| part.is_empty() || part.starts_with('.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn name_key_matches_nfd_and_nfc_spellings_case_insensitively() {
        let nfd = "Cafe\u{301} \u{1100}\u{1167}\u{11a8}"; // e + 组合重音、韩文字母分解形
        assert_eq!(name_key(nfd), name_key("CAFÉ 격"));
        assert_eq!(nfc("周报"), "周报", "汉字的 NFC 与原文相同，不分配");
        assert!(matches!(nfc("周报"), std::borrow::Cow::Borrowed(_)));
    }
}
