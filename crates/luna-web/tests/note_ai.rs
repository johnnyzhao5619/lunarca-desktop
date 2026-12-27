//! WASM 端读同一份笔记 AI 夹具（`luna-core/tests/fixtures/note-ai-v1.json`，TDD-17 §5.8），逐条核对请求体原文、
//! 建议落地与截断字数与原生端逐字节一致。在 Node 里跑：`cargo test -p luna-web --target wasm32-unknown-unknown`。
#![cfg(all(target_arch = "wasm32", target_os = "unknown"))]

use luna_web::note_ai::{note_ai_request, note_local_only};
use serde_json::Value;
use wasm_bindgen::JsCast as _;
use wasm_bindgen_test::wasm_bindgen_test;

const FIXTURE: &str = include_str!("../../luna-core/tests/fixtures/note-ai-v1.json");

fn message(err: wasm_bindgen::JsError) -> String {
    wasm_bindgen::JsValue::from(err)
        .dyn_into::<js_sys::Error>()
        .unwrap()
        .message()
        .into()
}

#[wasm_bindgen_test]
fn every_note_ai_case_matches_the_native_fixture() {
    let fixture: Value = serde_json::from_str(FIXTURE).expect("fixture");
    for case in fixture["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let result = note_ai_request(&case["input"].to_string());
        if let Some(code) = case.get("error").and_then(Value::as_str) {
            assert_eq!(
                result.map_err(message).err().as_deref(),
                Some(code),
                "{name}"
            );
            continue;
        }
        let output: Value =
            serde_json::from_str(&result.unwrap_or_else(|err| panic!("{name}: {}", message(err))))
                .unwrap();
        assert_eq!(
            output["body"].as_str(),
            case["expected"]["body"].as_str(),
            "{name}：请求体必须与原生端逐字节一致"
        );
        assert_eq!(output, case["expected"], "{name}");
    }
}

#[wasm_bindgen_test]
fn malformed_input_throws_a_stable_code() {
    assert_eq!(
        note_ai_request("{\"action\":\"dance\"}")
            .map_err(message)
            .err()
            .as_deref(),
        Some("invalid_input")
    );
}

#[wasm_bindgen_test]
fn a_note_marked_local_gets_no_cloud_ai() {
    assert!(note_local_only("---\nluna:\n  compute: local\n---\n正文\n"));
    assert!(!note_local_only(
        "---\nluna:\n  compute: cloud\n---\n正文\n"
    ));
    assert!(!note_local_only("正文 compute: local\n"));
}
