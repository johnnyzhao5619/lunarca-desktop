//! MCP 入口的协议常量与工具登记（TDD-19 §4）。
//!
//! 一个地址 [`MCP_PATH`]，不建会话，每个请求单独鉴权。各功能在 [`FEATURES`] 里登记自己的工具与
//! 一段英文使用说明；`tools/list` 只列凭据作用域内的工具（[`tools_for`]），`instructions` 由这些
//! 说明拼成（[`instructions_for`]）。工具只做增量变化：新增可选入参或新工具；破坏性改动要登记新的
//! Lunarca 协议版本（TDD-14 §3.4）。处理函数在服务端。

use std::collections::BTreeSet;

use serde_json::{json, Value};

use crate::scope::AccessScope;

/// MCP 入口的路径（推理面）；资源 URI 是公开推理地址加这段。
pub const MCP_PATH: &str = "/inference/v1/mcp";

/// 支持的 MCP 协议版本，新的在前；其余版本回 400。
pub const SUPPORTED_PROTOCOL_VERSIONS: [&str; 3] = ["2026-07-28", "2025-11-25", "2025-06-18"];

/// 要求请求带 [`HEADER_METHOD`]（`tools/call` 另带 [`HEADER_NAME`]）并实现 `server/discover` 的最早版本。
const ROUTING_HEADERS_SINCE: &str = "2026-07-28";

/// 协议版本请求头。
pub const HEADER_PROTOCOL_VERSION: &str = "MCP-Protocol-Version";
/// 方法名请求头（与正文 `method` 不符回 400）。
pub const HEADER_METHOD: &str = "Mcp-Method";
/// 工具名请求头（`tools/call`，与正文 `params.name` 不符回 400）。
pub const HEADER_NAME: &str = "Mcp-Name";

/// `tools/list` 结果的缓存期限（毫秒）；工具随凭据作用域而变，缓存范围是 `private`。
pub const TOOLS_LIST_TTL_MS: u64 = 300_000;

/// 是否支持该协议版本。
#[must_use]
pub fn is_supported_protocol_version(version: &str) -> bool {
    SUPPORTED_PROTOCOL_VERSIONS.contains(&version)
}

/// 该版本是否要求路由请求头（[`HEADER_METHOD`] / [`HEADER_NAME`]）与 `server/discover`；
/// 更早的版本走 `initialize`（照常应答但不建会话）。
#[must_use]
pub fn requires_routing_headers(version: &str) -> bool {
    // 版本号是 `YYYY-MM-DD`，字典序即时间序。
    is_supported_protocol_version(version) && version >= ROUTING_HEADERS_SINCE
}

/// 工具注解（MCP `ToolAnnotations`）。两项都显式给出，目录审核按它们判断工具会不会改东西。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ToolAnnotations {
    pub read_only: bool,
    pub destructive: bool,
}

impl ToolAnnotations {
    /// 只读。
    pub const READ_ONLY: Self = Self {
        read_only: true,
        destructive: false,
    };
    /// 会写入，但只追加、不改动或删除已有的东西。
    pub const ADDITIVE: Self = Self {
        read_only: false,
        destructive: false,
    };
}

/// 一个 MCP 工具的定义（处理函数不在这里）。
#[derive(Debug, Clone, Copy)]
pub struct ToolDefinition {
    /// 全入口唯一，`snake_case`。
    pub name: &'static str,
    /// 给人看的标题（英文）。
    pub title: &'static str,
    /// 给模型看的说明（英文）。
    pub description: &'static str,
    /// 调用它所需的作用域。
    pub scope: AccessScope,
    pub annotations: ToolAnnotations,
    pub input_schema: fn() -> Value,
    pub output_schema: fn() -> Value,
}

impl ToolDefinition {
    /// `tools/list` 里的一项。
    #[must_use]
    pub fn to_mcp_json(&self) -> Value {
        json!({
            "name": self.name,
            "title": self.title,
            "description": self.description,
            "inputSchema": (self.input_schema)(),
            "outputSchema": (self.output_schema)(),
            "annotations": {
                "title": self.title,
                "readOnlyHint": self.annotations.read_only,
                "destructiveHint": self.annotations.destructive,
            },
        })
    }
}

/// 一个功能在 MCP 入口的登记：同一作用域下的工具与一段使用说明。
#[derive(Debug, Clone, Copy)]
pub struct FeatureTools {
    pub scope: AccessScope,
    /// 技能名（Agent Skills `name`：小写字母、数字与连字符），也是技能目录名。
    pub skill_name: &'static str,
    /// 技能的触发说明（Agent Skills `description`，英文）：做什么、什么时候用。
    pub skill_description: &'static str,
    /// 给助手的使用说明（英文）。技能与官网片段由它导出（TDD-19 §7）。
    pub instructions: &'static str,
    pub tools: &'static [ToolDefinition],
}

impl FeatureTools {
    /// 这个功能的 `SKILL.md`：前言 + 使用说明 + 工具一览（TDD-19 §7）。公开开发仓里的技能文件
    /// 就是它的输出，门禁比对。
    #[must_use]
    pub fn skill_markdown(&self) -> String {
        let mut tools: Vec<_> = self.tools.iter().collect();
        tools.sort_by_key(|t| t.name);
        let list: String = tools
            .iter()
            .map(|t| format!("- `{}` ({}): {}\n", t.name, t.title, t.description))
            .collect();
        format!(
            "---\nname: {}\ndescription: {}\n---\n\n{}\n\n## Tools\n\n{list}",
            self.skill_name, self.skill_description, self.instructions
        )
    }
}

/// 全部功能的登记，按登记先后；`instructions` 按这个顺序拼接。
pub const FEATURES: &[FeatureTools] = &[
    #[cfg(feature = "voice-clone")]
    crate::twin::FEATURE,
];

/// 凭据作用域内的工具，按名字排序。为空即该凭据不能用 MCP 入口。
#[must_use]
pub fn tools_for(scopes: &BTreeSet<AccessScope>) -> Vec<&'static ToolDefinition> {
    let mut tools: Vec<_> = FEATURES
        .iter()
        .filter(|f| scopes.contains(&f.scope))
        .flat_map(|f| f.tools.iter())
        .collect();
    tools.sort_by_key(|t| t.name);
    tools
}

/// 按名字找工具（不看作用域；调用时另查）。
#[must_use]
pub fn find_tool(name: &str) -> Option<&'static ToolDefinition> {
    FEATURES
        .iter()
        .flat_map(|f| f.tools.iter())
        .find(|t| t.name == name)
}

/// 凭据作用域内各功能的使用说明，空行分隔；没有可用功能为 `None`。
#[must_use]
pub fn instructions_for(scopes: &BTreeSet<AccessScope>) -> Option<String> {
    let parts: Vec<_> = FEATURES
        .iter()
        .filter(|f| scopes.contains(&f.scope))
        .map(|f| f.instructions)
        .collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

/// `tools/list` 的结果（不分页：工具总数很小）。
#[must_use]
pub fn tools_list_result(scopes: &BTreeSet<AccessScope>) -> Value {
    json!({
        "tools": tools_for(scopes).iter().map(|t| t.to_mcp_json()).collect::<Vec<_>>(),
        "cacheScope": "private",
        "ttlMs": TOOLS_LIST_TTL_MS,
    })
}

/// `tools/call` 成功的结果：`structuredContent` 符合该工具的输出 Schema，文字内容是同一份 JSON。
#[must_use]
pub fn tool_result_ok(structured: Value) -> Value {
    json!({
        "content": [{ "type": "text", "text": structured.to_string() }],
        "structuredContent": structured,
        "isError": false,
    })
}

/// 业务拒绝的结果：`isError`，错误码只在文字内容里（`{"error": code}`），不带 `structuredContent`。
/// 输出 Schema 只描述成功结果，而客户端对带 `structuredContent` 的结果一律按它校验——带上错误形状
/// 会被当成格式错误、吞掉错误码。
#[must_use]
pub fn tool_result_refused(code: &str) -> Value {
    json!({
        "content": [{ "type": "text", "text": json!({ "error": code }).to_string() }],
        "isError": true,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// 按 JSON Schema 的一个子集（`type`、`anyOf`、`enum`、`required`、`properties`、`items`、长度与
    /// 数值界、`additionalProperties: false`）核对值；本 crate 的 Schema 只用到这些关键字。
    pub(crate) fn assert_conforms(schema: &Value, value: &Value) {
        if let Err(e) = check(schema, value, "$") {
            panic!("{e}");
        }
    }

    fn type_matches(ty: &str, value: &Value) -> bool {
        match ty {
            "object" => value.is_object(),
            "array" => value.is_array(),
            "string" => value.is_string(),
            "integer" => value.is_u64() || value.is_i64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "null" => value.is_null(),
            other => panic!("Schema 用了未核对的类型 {other}"),
        }
    }

    fn ensure(ok: bool, message: impl FnOnce() -> String) -> Result<(), String> {
        if ok {
            Ok(())
        } else {
            Err(message())
        }
    }

    fn check(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
        if let Some(branches) = schema.get("anyOf") {
            let branches = branches.as_array().expect("anyOf 须为数组");
            return ensure(
                branches.iter().any(|b| check(b, value, path).is_ok()),
                || format!("{path}: {value} 不符合 anyOf 的任一分支"),
            );
        }
        if let Some(ty) = schema.get("type") {
            let ty = ty
                .as_str()
                .unwrap_or_else(|| panic!("{path}: type 只写单个类型，可空用 anyOf"));
            ensure(type_matches(ty, value), || {
                format!("{path}: {value} 不是 {ty}")
            })?;
        }
        if value.is_null() {
            return Ok(());
        }
        if let Some(options) = schema.get("enum").and_then(Value::as_array) {
            ensure(options.contains(value), || {
                format!("{path}: {value} 不在 enum 里")
            })?;
        }
        if let Some(s) = value.as_str() {
            let len = s.chars().count() as u64;
            if let Some(min) = schema.get("minLength").and_then(Value::as_u64) {
                ensure(len >= min, || format!("{path}: 短于 minLength"))?;
            }
            if let Some(max) = schema.get("maxLength").and_then(Value::as_u64) {
                ensure(len <= max, || format!("{path}: 长于 maxLength"))?;
            }
        }
        if let Some(n) = value.as_i64() {
            if let Some(min) = schema.get("minimum").and_then(Value::as_i64) {
                ensure(n >= min, || format!("{path}: 小于 minimum"))?;
            }
            if let Some(max) = schema.get("maximum").and_then(Value::as_i64) {
                ensure(n <= max, || format!("{path}: 大于 maximum"))?;
            }
        }
        if let Some(items) = value.as_array() {
            if let Some(max) = schema.get("maxItems").and_then(Value::as_u64) {
                ensure(items.len() as u64 <= max, || {
                    format!("{path}: 多于 maxItems")
                })?;
            }
            if let Some(item_schema) = schema.get("items") {
                for (i, item) in items.iter().enumerate() {
                    check(item_schema, item, &format!("{path}[{i}]"))?;
                }
            }
        }
        if let Some(object) = value.as_object() {
            let properties = schema.get("properties").and_then(Value::as_object);
            for key in schema
                .get("required")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                let key = key.as_str().unwrap();
                ensure(object.contains_key(key), || {
                    format!("{path}: 缺必填字段 {key}")
                })?;
            }
            for (key, field) in object {
                match properties.and_then(|p| p.get(key)) {
                    Some(field_schema) => check(field_schema, field, &format!("{path}.{key}"))?,
                    None => ensure(
                        schema.get("additionalProperties") != Some(&Value::Bool(false)),
                        || format!("{path}: Schema 不允许的字段 {key}"),
                    )?,
                }
            }
        }
        Ok(())
    }

    fn all() -> BTreeSet<AccessScope> {
        AccessScope::ALL.into_iter().collect()
    }

    #[test]
    fn tool_names_are_unique_snake_case_and_listed_sorted() {
        let tools = tools_for(&all());
        let names: Vec<_> = tools.iter().map(|t| t.name).collect();
        let mut sorted = names.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(names, sorted, "按名字排序且不重名");
        for t in &tools {
            assert!(
                t.name
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
                "{} 不是 snake_case",
                t.name
            );
            assert!(!t.title.is_empty() && !t.description.is_empty());
            assert!(
                !(t.annotations.read_only && t.annotations.destructive),
                "{} 只读却标了破坏性",
                t.name
            );
            assert_eq!(find_tool(t.name).map(|f| f.name), Some(t.name));
        }
        for feature in FEATURES {
            assert!(feature.tools.iter().all(|t| t.scope == feature.scope));
        }
    }

    #[test]
    fn schemas_are_objects_with_known_required_fields() {
        for t in tools_for(&all()) {
            for schema in [(t.input_schema)(), (t.output_schema)()] {
                assert_eq!(
                    schema["type"], "object",
                    "{} 的 Schema 顶层须为 object",
                    t.name
                );
                let props = schema["properties"].as_object().unwrap();
                for key in schema
                    .get("required")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    assert!(
                        props.contains_key(key.as_str().unwrap()),
                        "{}: {key}",
                        t.name
                    );
                }
            }
        }
    }

    /// 走遍一份 Schema：每个 `type` 关键字只写单个类型。`properties` 底下的键是字段名，不是关键字。
    fn assert_single_types(schema: &Value, path: &str) {
        let Some(map) = schema.as_object() else {
            return;
        };
        if let Some(ty) = map.get("type") {
            assert!(
                ty.is_string(),
                "{path}.type 是数组：可空用 anyOf（可移植性）"
            );
        }
        for (key, child) in map {
            match (key.as_str(), child) {
                ("properties", Value::Object(fields)) => {
                    for (name, field) in fields {
                        assert_single_types(field, &format!("{path}.properties.{name}"));
                    }
                }
                (_, Value::Array(items)) => {
                    for (i, item) in items.iter().enumerate() {
                        assert_single_types(item, &format!("{path}.{key}[{i}]"));
                    }
                }
                (_, Value::Object(_)) => assert_single_types(child, &format!("{path}.{key}")),
                _ => {}
            }
        }
    }

    #[test]
    fn every_type_keyword_names_a_single_type() {
        for t in tools_for(&all()) {
            assert_single_types(&(t.input_schema)(), &format!("{}.inputSchema", t.name));
            assert_single_types(&(t.output_schema)(), &format!("{}.outputSchema", t.name));
        }
    }

    #[test]
    #[should_panic(expected = "可移植性")]
    fn the_walker_catches_a_type_array_under_a_field_named_type() {
        assert_single_types(
            &json!({ "type": "object", "properties": { "type": { "type": ["string", "null"] } } }),
            "$",
        );
    }

    #[test]
    #[should_panic(expected = "anyOf")]
    fn a_value_outside_every_any_of_branch_is_rejected() {
        assert_conforms(
            &json!({ "anyOf": [{ "type": "object" }, { "type": "null" }] }),
            &json!("x"),
        );
    }

    #[test]
    fn refusals_carry_the_code_in_text_and_no_structured_content() {
        let refused = tool_result_refused("twin_session_mismatch");
        assert_eq!(refused["isError"], true);
        assert!(refused.get("structuredContent").is_none());
        let text = refused["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            json!({ "error": "twin_session_mismatch" })
        );

        let ok = tool_result_ok(json!({ "desktop_connected": false, "session": null }));
        assert_eq!(ok["isError"], false);
        let text = ok["content"][0]["text"].as_str().unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(text).unwrap(),
            ok["structuredContent"]
        );
    }

    #[cfg(feature = "voice-clone")]
    #[test]
    fn listing_follows_scopes() {
        assert!(tools_for(&BTreeSet::from([AccessScope::Inference])).is_empty());
        assert!(instructions_for(&BTreeSet::from([AccessScope::Inference])).is_none());
        let twin = BTreeSet::from([AccessScope::TwinDrafts]);
        let names: Vec<_> = tools_for(&twin).iter().map(|t| t.name).collect();
        assert_eq!(
            names,
            [
                "next_question",
                "recent_receipts",
                "send_line",
                "twin_status"
            ]
        );
        assert_eq!(
            instructions_for(&twin).as_deref(),
            Some(crate::twin::INSTRUCTIONS)
        );
        let listed = tools_list_result(&twin);
        assert_eq!(listed["cacheScope"], "private");
        assert_eq!(listed["ttlMs"], TOOLS_LIST_TTL_MS);
        assert_eq!(listed["tools"][0]["annotations"]["readOnlyHint"], true);
        assert_eq!(listed["tools"][2]["annotations"]["destructiveHint"], false);
        assert_eq!(listed, tools_list_result(&twin), "同一作用域结果确定");
    }

    #[test]
    fn protocol_versions() {
        assert!(requires_routing_headers("2026-07-28"));
        assert!(!requires_routing_headers("2025-11-25"));
        assert!(!requires_routing_headers("2025-06-18"));
        assert!(!is_supported_protocol_version("2025-03-26"));
        assert!(!requires_routing_headers("2027-01-01"), "不支持的版本不算");
        let mut sorted = SUPPORTED_PROTOCOL_VERSIONS;
        sorted.sort_unstable_by(|a, b| b.cmp(a));
        assert_eq!(sorted, SUPPORTED_PROTOCOL_VERSIONS, "新的在前");
    }
}
