//! 实跑评测：停录后的二次翻译与自动打标签能不能交给本机模型（ADR-193 ④）。走线上同一份提示词、切句与解析，
//! 默认 `#[ignore]`，不出本机。换了推荐的本机模型就重跑一次，过线才把任务表里那一行改成本机。
//!
//! ```text
//! LUNA_EVAL_URL=http://127.0.0.1:11999 LUNA_EVAL_MODEL=<模型名> LUNA_EVAL_OUT=/tmp/background-eval.md \
//! cargo test -p luna-app --lib background_eval -- --ignored --nocapture
//! ```
//!
//! 过线标准——打标签：每篇都解析出标签、语言全对、没有一个明显不相干的标签，该复用的词复用到八成；
//! 二次翻译：每句都有译文、语言全对，数字与专名留住 95%，人工看意思错的不超过 5%。
//!
//! 2026-12-17（Apple Silicon M5，请求温度 0）只有二次翻译的 Qwen3.5 4B 过线：100 句里人工看错约 2 句，
//! 写进任务表默认值的二次翻译那一行（`TaskPlacement::local_models`），额度用完时由它接手。
//! Hy-MT3 1.8B 与 Qwen3.5 2B 错 6 句以上；打标签都没过线（那一行留空）。实时翻译
//! （`live_translation_against_a_real_model`）每句中位：Hy-MT3 0.25 秒、2B 0.38 秒、4B 1.4 秒，
//! 故实时与短翻译仍归 Hy-MT3。新模型评过线后由运营在控制台任务表里加上，不改客户端。

use std::fmt::Write as _;
use std::sync::Arc;

use luna_core::{LangContext, Segment, SegmentId, TargetLangMode};
use luna_jobqueue::{AdmissionCapacity, JobQueue, JobSink, TranslationConfig};
use luna_provider::{
    LinguaDetector, LlmHttpConfig, LlmHttpProvider, LocalEngineEndpoint, LocalEngineSource,
};

use super::*;
use luna_core::TaskCancel;

#[derive(serde::Deserialize)]
struct Fixture {
    vocabulary: std::collections::BTreeMap<String, Vec<String>>,
    notes: Vec<Note>,
    transcripts: Vec<Transcript>,
}

#[derive(serde::Deserialize)]
struct Note {
    language: String,
    title: String,
    body: String,
    /// 词表里该复用的。
    reuse: Vec<String>,
    /// 出现就算错的。
    wrong: Vec<String>,
}

#[derive(serde::Deserialize)]
struct Transcript {
    target: String,
    lines: Vec<Line>,
}

#[derive(serde::Deserialize)]
struct Line {
    text: String,
    /// 译文里必须留住的事实（几种写法用 `|` 隔开，不分大小写）。
    keep: Vec<String>,
}

struct Runtime(String);

impl LocalEngineSource for Runtime {
    fn endpoint(&self) -> Option<LocalEngineEndpoint> {
        Some(LocalEngineEndpoint {
            base_url: self.0.clone(),
            api_key: "eval".into(),
        })
    }
}

fn env(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("缺环境变量 {name}"))
}

fn queue() -> Arc<JobQueue> {
    let registry = luna_provider::ProviderRegistry::new();
    registry.register(Arc::new(LlmHttpProvider::new(LlmHttpConfig::local_engine(
        Arc::new(Runtime(env("LUNA_EVAL_URL"))),
        env("LUNA_EVAL_MODEL"),
    ))));
    Arc::new(JobQueue::new(
        Arc::new(registry),
        AdmissionCapacity::for_capture_tracks(1),
    ))
}

fn fixture() -> Fixture {
    serde_json::from_str(include_str!("fixtures/background-eval.json")).unwrap()
}

fn write_out(part: &str, report: &str) {
    let path = format!("{}.{part}.md", env("LUNA_EVAL_OUT"));
    std::fs::write(&path, report).unwrap();
    println!("{report}\n→ {path}");
}

#[tokio::test]
#[ignore = "需要本机的对话模型"]
async fn tagging_against_a_real_model() {
    let fixture = fixture();
    let queue = queue();
    let (mut report, mut wrong, mut reused, mut wanted) = (String::new(), Vec::new(), 0, 0);
    for note in &fixture.notes {
        let zh = note.language == "zh";
        let began = std::time::Instant::now();
        let mut handle = queue.submit(Job::new(
            JobKind::ExtractTags {
                text: TextRef::Inline(format!("Title: {}\n\n{}", note.title, note.body)),
                instruction: extract_tags_instruction(&fixture.vocabulary[&note.language], zh),
            },
            JobOrigin::GraphTags,
        ));
        let mut raw = String::new();
        while let Some(event) = handle.recv().await {
            match event {
                JobEvent::Finished(result) => {
                    if let ResultPayload::Text(text) = result.payload {
                        raw = text;
                    }
                }
                JobEvent::Failed(err) => panic!("{}：{}", note.title, err.code()),
                _ => {}
            }
        }
        let tags = parse_tag_list(&raw);
        let hit = note.reuse.iter().filter(|t| tags.contains(t)).count();
        (reused, wanted) = (reused + hit, wanted + note.reuse.len());
        if tags.is_empty()
            || tags.iter().any(|t| !luna_vault::tag_fits_language(t, zh))
            || tags.iter().any(|t| note.wrong.contains(t))
        {
            wrong.push(note.title.as_str());
        }
        let _ = writeln!(
            report,
            "- {}（{} ms）：{} ｜该复用 {}",
            note.title,
            began.elapsed().as_millis(),
            tags.join("、"),
            note.reuse.join("、")
        );
    }
    let _ = writeln!(report, "\n复用 {reused}/{wanted}；不合格：{wrong:?}");
    write_out("tags", &report);
    assert!(wrong.is_empty() && reused * 10 >= wanted * 8);
}

#[tokio::test]
#[ignore = "需要本机的翻译或对话模型"]
async fn second_pass_against_a_real_model() {
    let queue = queue();
    let sink: Arc<dyn JobSink + Send + Sync> = queue;
    let (mut report, mut bad) = (String::new(), Vec::new());
    let (mut kept, mut facts) = (0, 0);
    for transcript in fixture().transcripts {
        let zh = transcript.target == "zh";
        let mut segments: Vec<Segment> = transcript
            .lines
            .iter()
            .zip(0u64..)
            .map(|(line, n)| Segment {
                id: SegmentId::new(),
                start: std::time::Duration::from_secs(n * 5),
                end: std::time::Duration::from_secs(n * 5 + 4),
                text: line.text.clone(),
                translation: None,
                speaker: None,
                confidence: None,
                words: None,
            })
            .collect();
        let config = translation_config(&transcript.target);
        let began = std::time::Instant::now();
        let outcome = luna_jobqueue::translate_segments_batch(
            &sink,
            &config,
            &mut segments,
            &TaskCancel::default(),
            |_, _| {},
        )
        .await;
        let _ = writeln!(
            report,
            "## → {}：{outcome:?}，{} ms\n",
            transcript.target,
            began.elapsed().as_millis()
        );
        // 一个翻译单元可能含几段，译文按段摊回：事实在前后各一段里找。
        let texts: Vec<&str> = segments
            .iter()
            .map(|s| s.translation.as_deref().unwrap_or_default())
            .collect();
        for (i, line) in transcript.lines.iter().enumerate() {
            let near = texts[i.saturating_sub(1)..texts.len().min(i + 2)]
                .join(" ")
                .to_lowercase();
            let lost: Vec<&String> = line
                .keep
                .iter()
                .filter(|fact| {
                    !fact
                        .to_lowercase()
                        .split('|')
                        .any(|word| near.contains(word))
                })
                .collect();
            facts += line.keep.len();
            kept += line.keep.len() - lost.len();
            if texts[i].is_empty() || texts[i].chars().any(is_han) != zh {
                bad.push(i);
            }
            let _ = writeln!(report, "{}. {}\n   {} {lost:?}", i + 1, line.text, texts[i]);
        }
    }
    let _ = writeln!(report, "\n事实 {kept}/{facts}；没译或语言不对：{bad:?}");
    write_out("second-pass", &report);
    assert!(bad.is_empty() && kept * 100 >= facts * 95);
}

fn translation_config(target: &str) -> TranslationConfig {
    TranslationConfig::new(
        TargetLangMode::Fixed(luna_core::Lang::from(target)),
        LangContext {
            native: luna_core::Lang::from("zh"),
            default_foreign: luna_core::Lang::from("en"),
        },
        Arc::new(LinguaDetector::new()),
    )
}

/// 实时翻译：一句一句喂进录音时的同一条管线，记每句从说完到出译文的时间（模型已预热）。
#[tokio::test]
#[ignore = "需要本机的翻译或对话模型"]
async fn live_translation_against_a_real_model() {
    let queue = queue();
    let sink: Arc<dyn JobSink + Send + Sync> = queue;
    let (mut report, mut waits) = (String::new(), Vec::new());
    for transcript in fixture().transcripts {
        let mut pipeline = luna_jobqueue::RealtimeTranslationPipeline::spawn(
            sink.clone(),
            translation_config(&transcript.target),
        );
        let _ = writeln!(report, "## → {}\n", transcript.target);
        for (line, n) in transcript.lines.iter().zip(0u64..) {
            let began = std::time::Instant::now();
            pipeline.feed(vec![Segment {
                id: SegmentId::new(),
                start: std::time::Duration::from_secs(n * 5),
                end: std::time::Duration::from_secs(n * 5 + 4),
                text: line.text.clone(),
                translation: None,
                speaker: None,
                confidence: None,
                words: None,
            }]);
            let text = match pipeline.recv().await {
                Some(luna_jobqueue::TranslationEvent::Unit(unit)) => unit.translation,
                other => panic!("{other:?}"),
            };
            let ms = began.elapsed().as_millis();
            waits.push(ms);
            let _ = writeln!(report, "{}. {}\n   {text}（{ms} ms）", n + 1, line.text);
        }
    }
    waits.sort_unstable();
    let at = |q: usize| waits[(waits.len() - 1) * q / 100];
    let _ = writeln!(
        report,
        "\n每句等待 中位 {} ms，P90 {} ms，最长 {} ms",
        at(50),
        at(90),
        at(100)
    );
    write_out("live", &report);
}

fn is_han(c: char) -> bool {
    ('\u{4e00}'..='\u{9fff}').contains(&c)
}
