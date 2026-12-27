//! 笔记 AI 核心动作的请求体夹具（TDD-17 §5.8）：每条输入经 `note_ai::cloud_request` 得到的请求体原文、
//! 建议落地与截断字数，必须与夹具逐字节一致。`luna-web` 的 WASM 测试读同一份，两端因此发同样的字节。
//!
//! 提示词或请求体有意改动时重生成：`NOTE_AI_FIXTURE_BLESS=1 cargo test -p luna-core --test note_ai_fixture`，
//! 再逐条看 diff——夹具变了就是线上请求变了。

use luna_core::note_ai::{cloud_request, NoteAiInput};
use serde_json::Value;

const PATH: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/tests/fixtures/note-ai-v1.json"
);

#[test]
fn every_case_matches_the_fixture_byte_for_byte() {
    let mut fixture: Value = serde_json::from_str(&std::fs::read_to_string(PATH).unwrap()).unwrap();
    let bless = std::env::var_os("NOTE_AI_FIXTURE_BLESS").is_some();
    let cases = fixture["cases"].as_array_mut().unwrap();
    assert!(cases.len() >= 10, "夹具至少覆盖每个核心动作");
    for case in cases.iter_mut() {
        let name = case["name"].as_str().unwrap().to_owned();
        let input: NoteAiInput = serde_json::from_value(case["input"].clone()).unwrap();
        let result = cloud_request(luna_core::prompt::registry(), input);
        if let Some(code) = case.get("error").and_then(Value::as_str) {
            assert_eq!(result.map_err(|e| e.code()), Err(code), "{name}");
            continue;
        }
        let actual = serde_json::to_value(result.unwrap()).unwrap();
        if bless {
            case["expected"] = actual;
            continue;
        }
        assert_eq!(
            actual["body"].as_str(),
            case["expected"]["body"].as_str(),
            "{name}：请求体原文"
        );
        assert_eq!(actual, case["expected"], "{name}");
    }
    if bless {
        let text = serde_json::to_string_pretty(&fixture).unwrap() + "\n";
        std::fs::write(PATH, text).unwrap();
    }
}
