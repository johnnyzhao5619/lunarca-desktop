//! 各客户端的接法（TDD-19 §6）：按当前服务器的地址生成 MCP 地址、Cursor 与 VS Code 的安装链接、
//! Claude Code 与 Codex 的添加命令，以及网页助手的分步说明入口。
//!
//! 链接与命令的格式以各客户端当期文档为准，改动时同步夹具：
//! - Cursor：`cursor://anysphere.cursor-deeplink/mcp/install?name=<名字>&config=<base64(JSON)>`，
//!   JSON 与 `mcp.json` 的一项同形（远端为 `url` 与可选 `headers`）。
//! - VS Code：`vscode:mcp/install?<encodeURIComponent(JSON)>`，JSON 带 `name`、`type: "http"`、`url`
//!   与可选 `headers`。
//! - Claude Code：`claude mcp add --transport http --scope user <名字> <地址> [--header "Authorization: Bearer <密钥>"]`。
//! - Codex：`codex mcp add <名字> --url <地址> [--bearer-token-env-var <变量名>]`，密钥放在环境变量里。
//!
//! 不带密钥时各客户端走浏览器授权；带密钥的接法只在签发结果里出现一次（不进快照、日志与存储）。

use base64::Engine as _;
use serde::Serialize;

/// 在各客户端里登记的服务器名字。
pub const SERVER_NAME: &str = "lunarca";

/// Codex 读访问密钥的环境变量名。
pub const KEY_ENV_VAR: &str = "LUNARCA_ACCESS_KEY";

/// 官网上网页助手分步说明的页面（各助手一个锚点）。
const WEB_GUIDE_PAGE: &str = "https://lunarca.app/connect.html";

/// 自建助手的开发者文档与公开示例程序（官网同一页的锚点）。
const DEVELOPER_GUIDE_ANCHOR: &str = "custom";

/// 只能在网页里接的助手。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum WebAssistant {
    Chatgpt,
    Claude,
}

impl WebAssistant {
    const ALL: [Self; 2] = [Self::Chatgpt, Self::Claude];

    fn anchor(self) -> &'static str {
        match self {
            Self::Chatgpt => "chatgpt",
            Self::Claude => "claude",
        }
    }
}

/// 一个网页助手的分步说明入口。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct WebGuide {
    pub assistant: WebAssistant,
    pub url: String,
}

/// 一组接法。带密钥的一组只在签发结果里。
#[derive(Clone, PartialEq, Eq, Serialize, specta::Type)]
pub struct Hookup {
    pub mcp_url: String,
    pub cursor_link: String,
    pub vscode_link: String,
    pub claude_code_command: String,
    pub codex_command: String,
    /// Codex 要先把密钥放进这个环境变量；不带密钥时为 `None`（走浏览器授权）。
    pub codex_key_env_var: Option<String>,
    pub web_guides: Vec<WebGuide>,
    /// 自建助手的开发者文档与示例程序。
    pub developer_guide: String,
}

/// 链接与命令里可能带密钥，不进 `Debug`。
impl std::fmt::Debug for Hookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Hookup")
            .field("mcp_url", &self.mcp_url)
            .finish_non_exhaustive()
    }
}

/// `encodeURIComponent` 的同一规则：保留字母数字与 `-_.!~*'()`，其余按 UTF-8 逐字节 `%XX`。
fn encode_uri_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len() * 3);
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
            out.push(char::from(byte));
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

impl Hookup {
    /// 按服务器地址（API 根，MCP 入口挂在它下面）生成；`key` 是刚签发的访问密钥明文。
    #[must_use]
    pub fn generate(api_base: &str, key: Option<&str>) -> Self {
        let mcp_url = format!(
            "{}{}",
            api_base.trim_end_matches('/'),
            luna_access_schema::mcp::MCP_PATH
        );
        let authorization = key.map(|k| format!("Bearer {k}"));
        let headers = authorization
            .as_ref()
            .map(|value| serde_json::json!({ "Authorization": value }));

        let mut cursor = serde_json::json!({ "url": mcp_url });
        let mut vscode = serde_json::json!({ "name": SERVER_NAME, "type": "http", "url": mcp_url });
        if let Some(headers) = &headers {
            cursor["headers"] = headers.clone();
            vscode["headers"] = headers.clone();
        }
        let cursor_config = base64::engine::general_purpose::STANDARD.encode(cursor.to_string());
        let cursor_link = format!(
            "cursor://anysphere.cursor-deeplink/mcp/install?name={SERVER_NAME}&config={}",
            encode_uri_component(&cursor_config)
        );
        let vscode_link = format!(
            "vscode:mcp/install?{}",
            encode_uri_component(&vscode.to_string())
        );

        let mut claude_code_command =
            format!("claude mcp add --transport http --scope user {SERVER_NAME} {mcp_url}");
        if let Some(value) = &authorization {
            claude_code_command.push_str(&format!(" --header \"Authorization: {value}\""));
        }
        let mut codex_command = format!("codex mcp add {SERVER_NAME} --url {mcp_url}");
        let codex_key_env_var = key.map(|_| KEY_ENV_VAR.to_owned());
        if key.is_some() {
            codex_command.push_str(&format!(" --bearer-token-env-var {KEY_ENV_VAR}"));
        }

        Self {
            mcp_url,
            cursor_link,
            vscode_link,
            claude_code_command,
            codex_command,
            codex_key_env_var,
            web_guides: WebAssistant::ALL
                .into_iter()
                .map(|assistant| WebGuide {
                    assistant,
                    url: format!("{WEB_GUIDE_PAGE}#{}", assistant.anchor()),
                })
                .collect(),
            developer_guide: format!("{WEB_GUIDE_PAGE}#{DEVELOPER_GUIDE_ANCHOR}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "https://api.lunarca.app/";

    fn percent_decode(encoded: &str) -> String {
        let bytes = encoded.as_bytes();
        let mut out = Vec::new();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'%' {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap();
                out.push(u8::from_str_radix(hex, 16).unwrap());
                i += 3;
            } else {
                out.push(bytes[i]);
                i += 1;
            }
        }
        String::from_utf8(out).unwrap()
    }

    #[test]
    fn without_a_key_every_client_is_pointed_at_the_mcp_entry() {
        let h = Hookup::generate(BASE, None);
        assert_eq!(h.mcp_url, "https://api.lunarca.app/inference/v1/mcp");
        assert_eq!(
            h.claude_code_command,
            "claude mcp add --transport http --scope user lunarca https://api.lunarca.app/inference/v1/mcp"
        );
        assert_eq!(
            h.codex_command,
            "codex mcp add lunarca --url https://api.lunarca.app/inference/v1/mcp"
        );
        assert_eq!(h.codex_key_env_var, None);
        assert_eq!(
            h.vscode_link,
            "vscode:mcp/install?%7B%22name%22%3A%22lunarca%22%2C%22type%22%3A%22http%22%2C%22url%22%3A%22https%3A%2F%2Fapi.lunarca.app%2Finference%2Fv1%2Fmcp%22%7D"
        );
        let (prefix, config) = h.cursor_link.split_once("&config=").unwrap();
        assert_eq!(
            prefix,
            "cursor://anysphere.cursor-deeplink/mcp/install?name=lunarca"
        );
        let json = base64::engine::general_purpose::STANDARD
            .decode(percent_decode(config))
            .unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&json).unwrap(),
            serde_json::json!({ "url": "https://api.lunarca.app/inference/v1/mcp" })
        );
        assert_eq!(
            h.web_guides
                .iter()
                .map(|g| g.url.as_str())
                .collect::<Vec<_>>(),
            [
                "https://lunarca.app/connect.html#chatgpt",
                "https://lunarca.app/connect.html#claude"
            ]
        );
        assert_eq!(h.developer_guide, "https://lunarca.app/connect.html#custom");
    }

    #[test]
    fn with_a_key_the_links_carry_the_bearer_header_and_codex_reads_an_env_var() {
        let h = Hookup::generate(BASE, Some("lk_abc+/="));
        assert!(h
            .claude_code_command
            .ends_with(" --header \"Authorization: Bearer lk_abc+/=\""));
        assert_eq!(
            h.codex_command,
            "codex mcp add lunarca --url https://api.lunarca.app/inference/v1/mcp --bearer-token-env-var LUNARCA_ACCESS_KEY"
        );
        assert_eq!(h.codex_key_env_var.as_deref(), Some(KEY_ENV_VAR));
        let vscode: serde_json::Value = serde_json::from_str(&percent_decode(
            h.vscode_link.strip_prefix("vscode:mcp/install?").unwrap(),
        ))
        .unwrap();
        assert_eq!(vscode["headers"]["Authorization"], "Bearer lk_abc+/=");
        // 链接里不留会被当成分隔符或空格的原样字符。
        for link in [&h.cursor_link, &h.vscode_link] {
            let query = link.split_once('?').unwrap().1;
            assert!(!query.contains(' ') && !query.contains('+') && !query.contains('/'));
        }
        let config = h.cursor_link.split_once("&config=").unwrap().1;
        let json = base64::engine::general_purpose::STANDARD
            .decode(percent_decode(config))
            .unwrap();
        let cursor: serde_json::Value = serde_json::from_slice(&json).unwrap();
        assert_eq!(cursor["headers"]["Authorization"], "Bearer lk_abc+/=");
        assert!(!format!("{h:?}").contains("lk_abc"));
    }
}
