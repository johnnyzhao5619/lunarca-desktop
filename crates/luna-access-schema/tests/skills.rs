//! 工具登记处导出的技能前言合 Agent Skills 规范。技能文件本身随版本由官网托管下载，导出与比对门禁在
//! 商业仓（TDD-19 §7、ADR-182 ⑤）。

use luna_access_schema::mcp::FEATURES;

/// Agent Skills 规范：`name` 只含小写字母、数字与连字符（不以连字符开头或结尾、不连写），至多 64 字符；
/// `description` 非空、至多 1024 字符。
#[test]
fn skill_frontmatter_follows_the_agent_skills_spec() {
    for feature in FEATURES {
        let name = feature.skill_name;
        assert!(!name.is_empty() && name.len() <= 64, "{name}");
        assert!(
            name.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-'),
            "{name}"
        );
        assert!(
            !name.starts_with('-') && !name.ends_with('-') && !name.contains("--"),
            "{name}"
        );
        let description = feature.skill_description;
        assert!(!description.is_empty() && description.chars().count() <= 1024);
        // 前言是一行 YAML 标量：不能含换行，也不能出现会被 YAML 解释的 `: `。
        assert!(
            !description.contains('\n') && !description.contains(": "),
            "{description}"
        );
    }
}
