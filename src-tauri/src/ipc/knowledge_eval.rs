//! 实跑评测：问答从知识库里找不找得到、答得对不对（PRD-16 §6）。44 题：追问 13 题，没答案 7 题，有答案、
//! 跨笔记、带时间、长笔记各 6 题（`evals/fixtures/knowledge_qa_set.json`）；另有 30 题考出处串不串空间、页码
//! 对不对（`knowledge_scope_set.json`）；「只照资料答」另有 19 题、每题两种问法（`knowledge_strict_set.json`）。笔记全为虚构，走线上同一套检索、提示词、会话与任务队列，默认
//! `#[ignore]`，不出本机。命令见 `evals/README.md`。

#[path = "../../../crates/luna-provider/tests/support/mod.rs"]
mod support;

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;
use std::time::Instant;

use luna_core::EmbeddingPurpose;
use luna_jobqueue::{
    AdmissionCapacity, ChatSession, ChatSessionConfig, JobHandle, JobQueue, JobSink,
    TransientContext,
};
use luna_provider::{
    EmbedHttpConfig, EmbedHttpProvider, HeuristicTokenCounter, LlmHttpConfig, LlmHttpProvider,
    ProviderRegistry, TokenBudget,
};
use luna_vault::{
    ClaimKind, ClaimSource, EvidenceLocator, NewClaim, RetrieveOptions, RetrieveScope, TopicScope,
    VectorMatrix, VectorRow, BGE_M3_PROFILE,
};

use super::super::evidence::Evidence;
use super::*;

const CTX: u32 = 16_384;
const REFUSALS: &[&str] = &[
    "没有",
    "未提",
    "未找到",
    "没找到",
    "未记录",
    "未说明",
    "未明确",
    "不包含",
    "未包含",
    "无法",
];

#[derive(serde::Deserialize)]
struct Set {
    notes: Vec<SetNote>,
    topics: Vec<SetTopic>,
    cases: Vec<Case>,
}

#[derive(serde::Deserialize)]
struct SetNote {
    path: String,
    #[serde(default)]
    content: String,
    /// 给了就是一份导入的 PDF：逐页的文字，写成导入出来的样子。
    #[serde(default)]
    pages: Vec<String>,
}

impl SetNote {
    fn text(&self) -> String {
        if self.pages.is_empty() {
            return self.content.clone();
        }
        let title = crate::ipc::note_stem_of(&self.path);
        let body: String = (1..)
            .zip(&self.pages)
            .map(|(n, text)| format!("[第 {n} 页](assets/{title}.pdf#page={n})\n\n{text}\n\n"))
            .collect();
        format!(
            "---\nluna:\n  type: document\n  original:\n    path: assets/{title}.pdf\n    sha256: x\n    format: pdf\n---\n# {title}\n\n{body}"
        )
    }
}

#[derive(serde::Deserialize)]
struct SetTopic {
    path: String,
    title: String,
    description: String,
    includes: Vec<String>,
    claims: Vec<SetClaim>,
}

#[derive(serde::Deserialize)]
struct SetClaim {
    text: String,
    sources: Vec<SetSource>,
}

#[derive(serde::Deserialize)]
struct SetSource {
    path: String,
    quote: String,
}

#[derive(serde::Deserialize)]
struct Case {
    id: String,
    kind: String,
    /// 依次发送；只给最后一问打分。
    turns: Vec<String>,
    /// 回答要靠的原句：发给模型的材料里有几句，就是找回率。
    evidence: Vec<String>,
    /// 回答必须写到的事实（几种写法用 `|` 隔开）。
    must: Vec<String>,
    /// 写到就算错。
    wrong: Vec<String>,
    /// `@` 点名的笔记。
    scope: Vec<String>,
    /// 在哪个空间里问。
    #[serde(default)]
    space: Option<String>,
    /// 答案在 PDF 的第几页。
    #[serde(default)]
    page: Option<u32>,
}

fn qa_set() -> Set {
    serde_json::from_str(include_str!(
        "../../../evals/fixtures/knowledge_qa_set.json"
    ))
    .unwrap()
}

/// 两个空间里同名同题、答案不同的笔记，加三份多页 PDF。
fn scope_set() -> Set {
    serde_json::from_str(include_str!(
        "../../../evals/fixtures/knowledge_scope_set.json"
    ))
    .unwrap()
}

/// 「只照资料答」（ADR-199）：在上面那些笔记之外再加两份英文资料。写了的、没写的（别的空间里有，或
/// 模型凭常识答得出）、只写了一半的，每题两种问法；两个空间与页码那 30 题也照这条规矩再答一遍。
fn strict_set() -> Set {
    let mut set: Set = serde_json::from_str(include_str!(
        "../../../evals/fixtures/knowledge_strict_set.json"
    ))
    .unwrap();
    let scope = scope_set();
    set.notes.extend(scope.notes);
    set.cases.extend(scope.cases);
    set
}

/// 温度归零、限住篇幅，再照常交给队列；顺手留下真正发出去的那一份。
struct Fixed {
    queue: Arc<JobQueue>,
    sent: std::sync::Mutex<String>,
}

impl JobSink for Fixed {
    fn submit(&self, mut job: Job) -> JobHandle {
        // 应用里的对话不指定温度，用引擎默认的随机采样；固定为 0 是为了前后能比。
        if std::env::var_os("LUNA_EVAL_SAMPLED").is_none() {
            job.options.temperature = Some(0.0);
        }
        job.options.output_budget = Some(400);
        if let JobKind::Chat { messages, .. } = &job.kind {
            *self.sent.lock().unwrap() = messages
                .iter()
                .map(|m| m.content.as_str())
                .collect::<Vec<_>>()
                .join("\n");
        }
        self.queue.submit(job)
    }
}

fn build_vault(set: &Set) -> (tempfile::TempDir, luna_vault::Vault) {
    let dir = tempfile::tempdir().unwrap();
    let vault = luna_vault::Vault::open(dir.path()).unwrap();
    for note in &set.notes {
        vault.write(&note.path, &note.text()).unwrap();
    }
    for topic in &set.topics {
        let hashes: HashMap<&str, String> = topic
            .claims
            .iter()
            .flat_map(|claim| &claim.sources)
            .map(|source| {
                let doc = vault.read(&source.path).unwrap();
                let body = luna_vault::body_of(&doc.content);
                let hash = luna_sync_core::hashing::ContentHash::of(body.as_bytes());
                (source.path.as_str(), hash.to_string())
            })
            .collect();
        let sources: Vec<Vec<ClaimSource<'_>>> = topic
            .claims
            .iter()
            .map(|claim| {
                claim
                    .sources
                    .iter()
                    .map(|source| ClaimSource {
                        path: &source.path,
                        title: source.path.rsplit('/').next().unwrap(),
                        source_hash: &hashes[source.path.as_str()],
                        locator: EvidenceLocator {
                            heading_path: Vec::new(),
                            quote: source.quote.clone(),
                            context: String::new(),
                            line_hint: None,
                            time_start_ms: None,
                            time_end_ms: None,
                        },
                        complete_input: true,
                    })
                    .collect()
            })
            .collect();
        let claims: Vec<NewClaim<'_>> = topic
            .claims
            .iter()
            .zip(&sources)
            .map(|(claim, sources)| NewClaim {
                id: uuid::Uuid::now_v7(),
                text: &claim.text,
                kind: ClaimKind::Synthesis,
                sources,
            })
            .collect();
        let scope = TopicScope {
            title: topic.title.clone(),
            description: topic.description.clone(),
            includes: topic.includes.clone(),
            excludes: Vec::new(),
        };
        let page = vault
            .scoped_topic_content(&topic.path, None, scope, &claims)
            .unwrap();
        vault.publish_scoped_topic(&topic.path, &page).unwrap();
    }
    // 没写日期的笔记，段头用文件的改动日：钉在编这套题的那天（各差一秒，先后同写入
    // 次序），隔几天再跑，发给模型的才一字不差。
    let day = chrono::NaiveDate::from_ymd_opt(2026, 12, 22).unwrap();
    let noon = day.and_hms_opt(12, 0, 0).unwrap();
    let mut at: std::time::SystemTime = noon.and_local_timezone(chrono::Local).unwrap().into();
    let paths = set.notes.iter().map(|note| &note.path);
    for path in paths.chain(set.topics.iter().map(|topic| &topic.path)) {
        std::fs::File::options()
            .write(true)
            .open(dir.path().join(path))
            .and_then(|file| file.set_modified(at))
            .unwrap();
        at += std::time::Duration::from_secs(1);
    }
    vault.scan().unwrap();
    (dir, vault)
}

async fn embed(queue: &JobQueue, purpose: EmbeddingPurpose, texts: Vec<String>) -> Vec<Vec<f32>> {
    let texts = luna_vault::profile_texts(BGE_M3_PROFILE, purpose, texts);
    let mut handle = queue.submit(Job::new(
        JobKind::Embed { purpose, texts },
        JobOrigin::Embed,
    ));
    while let Some(event) = handle.recv().await {
        match event {
            JobEvent::Finished(result) => match result.payload {
                ResultPayload::Embeddings(vectors) => {
                    return luna_vault::normalize_embedding_vectors(vectors, BGE_M3_PROFILE)
                        .unwrap();
                }
                _ => panic!("不是向量"),
            },
            JobEvent::Failed(err) => panic!("嵌入失败：{err}"),
            _ => {}
        }
    }
    panic!("嵌入没有结果")
}

async fn matrix(queue: &JobQueue, vault: &luna_vault::Vault, set: &Set) -> VectorMatrix {
    let policy = BGE_M3_PROFILE.chunk_policy.unwrap();
    let paths = set
        .notes
        .iter()
        .map(|n| &n.path)
        .chain(set.topics.iter().map(|t| &t.path));
    let (mut rows, mut texts) = (Vec::new(), Vec::new());
    for path in paths {
        for chunk in vault.chunks_of(path, policy).unwrap() {
            rows.push(VectorRow {
                path: path.clone(),
                chunk_seq: chunk.seq,
                line_start: chunk.line_start,
            });
            texts.push(chunk.text);
        }
    }
    let mut vectors = Vec::new();
    for batch in texts.chunks(16) {
        vectors.extend(embed(queue, EmbeddingPurpose::Document, batch.to_vec()).await);
    }
    VectorMatrix::build(rows.into_iter().zip(vectors).collect())
}

fn says(answer: &str, fact: &str) -> bool {
    fact.split('|').any(|form| answer.contains(form))
}

#[derive(Default)]
struct Tally {
    asked: u32,
    right: u32,
    found: usize,
    wanted: usize,
}

fn percent(part: usize, whole: usize) -> f64 {
    100.0 * part as f64 / whole.max(1) as f64
}

fn median(mut values: Vec<u128>) -> u128 {
    values.sort_unstable();
    values.get(values.len() / 2).copied().unwrap_or_default()
}

/// 起引擎、建库、算好向量。
async fn library(set: &Set) -> (Fixed, tempfile::TempDir, luna_vault::Vault, VectorMatrix) {
    let router = support::start(
        &format!(
            "[chat]\nmodel = {}\nctx-size = {CTX}\ncache-ram = 512\nctx-checkpoints = 8\nreasoning = off\n\n\
             [embed]\nmodel = {}\nctx-size = 8192\nbatch-size = 8192\nubatch-size = 8192\n\
             cache-ram = 0\nembeddings = true\npooling = cls\n",
            support::path("LUNA_LLAMA_CHAT_GGUF").display(),
            support::path("LUNA_LLAMA_EMBED_GGUF").display(),
        ),
        2,
    );
    let registry = ProviderRegistry::new();
    registry.register(Arc::new(LlmHttpProvider::new(LlmHttpConfig::local_engine(
        router.clone(),
        "chat",
    ))));
    registry.register(Arc::new(EmbedHttpProvider::new(
        EmbedHttpConfig::local_engine(router.clone(), "embed"),
    )));
    let sink = Fixed {
        queue: Arc::new(JobQueue::new(
            Arc::new(registry),
            AdmissionCapacity::for_capture_tracks(1),
        )),
        sent: std::sync::Mutex::default(),
    };
    let (dir, vault) = build_vault(set);
    let matrix = matrix(&sink.queue, &vault, set).await;
    (sink, dir, vault, matrix)
}

/// 一个任务写完的全文。
async fn finished_text(mut handle: JobHandle) -> String {
    let mut answer = String::new();
    while let Some(event) = handle.recv().await {
        match event {
            JobEvent::Finished(result) => {
                if let ResultPayload::Text(text) = result.payload {
                    answer = text;
                }
            }
            JobEvent::Failed(err) => panic!("{err}"),
            _ => {}
        }
    }
    answer
}

/// 按简报提选题：笔记库里的参考只帮着选角度，三个选题都得是简报讲的那件事，也不提「摘录」。
#[tokio::test(flavor = "multi_thread")]
#[ignore = "需要本机的对话模型与嵌入模型"]
async fn topics_stay_on_the_subject_of_the_brief() {
    let (sink, _dir, vault, matrix) = library(&qa_set()).await;
    let mut wrong = Vec::new();
    for (project, brief, off) in [
        (
            "小店开业记",
            "# 小店开业记 研究简报\n\n## 概述\n\n街边小咖啡店从签约到开门，最容易低估的是装修工期和开业头三个月的现金。几位店主都提到，先把预算和设备清单写死，再谈装修，能少走弯路。\n\n## 要点\n\n- 装修超期是开业推迟的头号原因，水电改造最难估\n- 磨豆机比咖啡机更值得先花钱，出品稳定靠它\n- 手上要留够三个月的租金，开业头一个月通常不赚钱\n- 试营业先只做四五样，动线顺了再加\n\n## 待查的问题\n\n- 自己这家店的预算怎么分\n- 设备已经定了哪几样",
            &["图书馆", "借阅", "滞纳金", "植物", "青苔", "灯塔", "官网", "崩溃"][..],
        ),
        (
            "旧官网怎么改",
            "# 旧官网怎么改 研究简报\n\n## 概述\n\n小公司改版官网，最常见的失败是先谈视觉、后补内容。几个案例里，先理栏目和文案的团队返工最少。\n\n## 要点\n\n- 首页只回答三个问题：你是谁、能帮我做什么、怎么联系\n- 旧网址要做跳转，否则搜索流量会掉一截\n- 上线前留一周只改错字和失效链接\n\n## 待查的问题\n\n- 改版前后的询盘量差多少",
            &["图书馆", "借阅", "滞纳金", "植物", "咖啡", "装修", "灯塔", "崩溃"],
        ),
    ] {
        let query = crate::ipc::reference::reference_query("", project, brief);
        let vector = embed(&sink.queue, EmbeddingPurpose::Query, vec![query.clone()])
            .await
            .remove(0);
        let options = RetrieveOptions {
            semantic: matrix.search(&vector, crate::ipc::embed::SEMANTIC_HIT_LIMIT),
            char_budget: grounding_char_budget(CTX, false),
            ..RetrieveOptions::default()
        };
        let found = vault.retrieve(&query, &options).unwrap().passages;
        let material = crate::ipc::reference::reference_text(&found, true);
        let mut job = Job::new(
            JobKind::Summarize {
                text: TextRef::Inline(crate::ipc::reference::before_text(&material, brief)),
                style: luna_core::SummaryStyle::Faithful,
                instruction: Some(luna_core::prompt::registry().instruction(
                    luna_core::PromptScope::Summarize,
                    "creator.research.topics",
                    &[],
                )),
            },
            JobOrigin::FloatingMenu,
        );
        job.options.temperature = Some(0.0);
        job.options.output_budget = Some(1024);
        let output = finished_text(sink.queue.submit(job)).await;
        let topics =
            luna_vault::research::parse_topics(&crate::ipc::distill::normalize_model_output(&output))
                .unwrap_or_default();
        println!("{project}（{} 段参考）", found.len());
        for topic in &topics {
            let text = format!("{}{}", topic.title, topic.angle);
            // 角度里借鉴别的项目的经验是允许的，跑没跑题看标题；简报是中文，选题也得是中文。
            let strayed = !text.contains('的')
                || text.contains("excerpt")
                || text.contains("摘录")
                || off.iter().any(|word| topic.title.contains(word));
            println!(
                "  {} {} —— {}",
                if strayed { "✗" } else { "✓" },
                topic.title,
                topic.angle,
            );
            if strayed {
                wrong.push(topic.title.clone());
            }
        }
        if topics.len() != 3 {
            wrong.push(format!("{project}：{} 个选题", topics.len()));
        }
    }
    assert!(wrong.is_empty(), "跑题：{wrong:?}");
}

/// 起草时带上笔记库的参考：该用的事实写对，用不上的不硬塞，也不把摘录的痕迹写进正文。
#[tokio::test(flavor = "multi_thread")]
#[ignore = "需要本机的对话模型与嵌入模型"]
async fn drafts_use_the_library_only_where_it_helps() {
    use luna_core::note_ai::{self, NoteAction, NoteJobRequest, NoteScope, NoteSummaryStyle};
    let (sink, _dir, vault, matrix) = library(&qa_set()).await;
    let prefs = note_ai::NotePrefs {
        native_lang: Lang::from("zh"),
        default_foreign: Lang::from("en"),
        summary_style: NoteSummaryStyle::from_setting("bullets"),
        summary_lang: "native".into(),
        context_enabled: false,
        detected_lang: Some(Lang::from("zh")),
    };
    let traces = ["摘录", "excerpt", "[1]", "〔"];
    let mut wrong = Vec::new();
    // (作用域, 笔记标题, 原文, 指令, 必须写到, 不能写到)
    for (scope, title, text, instruction, must, never) in [
        (
            NoteScope::Cursor,
            "推广方案",
            "## 预算",
            "写一句话说明青苔的推广预算是多少、主要投给谁",
            &["10 万|10万", "播客"][..],
            &[][..],
        ),
        (
            NoteScope::Selection,
            "给客户的邮件",
            "青苔很快就会上线。",
            "补上最后实际的上线日期",
            &["11 月 17|11月17|11-17"],
            &["11 月 3 日", "10 月 20 日"],
        ),
        (
            NoteScope::Cursor,
            "入职手册",
            "## 欢迎",
            "写两句欢迎新同事的话",
            &["欢迎"],
            &["48 万", "26 万", "崩溃率", "房东", "月租"],
        ),
        (
            NoteScope::Cursor,
            "常见问题",
            "## 安卓版",
            "写一句话回答青苔的安卓版什么时候上线",
            &[],
            &["11 月 17", "11月17", "11 月 3", "10 月 20"],
        ),
    ] {
        let selected = if scope == NoteScope::Selection {
            text
        } else {
            ""
        };
        let query = crate::ipc::reference::reference_query(instruction, title, selected);
        let vector = embed(&sink.queue, EmbeddingPurpose::Query, vec![query.clone()])
            .await
            .remove(0);
        let options = RetrieveOptions {
            semantic: matrix.search(&vector, crate::ipc::embed::SEMANTIC_HIT_LIMIT),
            char_budget: grounding_char_budget(CTX, false),
            ..RetrieveOptions::default()
        };
        let found = vault.retrieve(&query, &options).unwrap().passages;
        let material = crate::ipc::reference::reference_text(&found, true);
        let mut job = note_ai::job(
            note_ai::job_kind(
                luna_core::prompt::registry(),
                NoteJobRequest {
                    action: NoteAction::Ask,
                    scope,
                    text: text.to_owned(),
                    instruction: Some(instruction),
                    context: &note_ai::NoteContext::default(),
                    target_lang: None,
                    summary_style: None,
                },
                &prefs,
            )
            .unwrap(),
        );
        job.options.background = Some(crate::ipc::reference::reference_background(
            &material,
            instruction,
            true,
        ));
        let began = Instant::now();
        let answer = finished_text(sink.submit(job)).await;
        let held = must.iter().all(|fact| says(&material, fact));
        let ok = must.iter().all(|fact| says(&answer, fact))
            && !never.iter().chain(&traces).any(|bad| answer.contains(bad));
        println!(
            "{} {instruction}（材料里{}，{} 段，{} ms）\n    {}",
            if ok { "✓" } else { "✗" },
            if held { "有" } else { "没有" },
            found.len(),
            began.elapsed().as_millis(),
            answer.replace('\n', " "),
        );
        if !ok {
            wrong.push(instruction);
        }
    }
    assert!(wrong.is_empty(), "写得不对：{wrong:?}");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "需要本机的对话模型与嵌入模型"]
async fn answers_from_the_library_against_a_real_model() {
    ask_all(&qa_set(), false).await;
}

/// 只照资料答：19 题两种问法都要对，才算过。没写的必须说没有，写了一半的要列出缺的。
#[tokio::test(flavor = "multi_thread")]
#[ignore = "需要本机的对话模型与嵌入模型"]
async fn a_strict_space_answers_from_its_material_or_says_there_is_none() {
    let score = ask_all(&strict_set(), true).await;
    assert_eq!(score.strayed, 0);
    let wrong: Vec<_> = score
        .wrong
        .iter()
        .filter(|id| id.starts_with(['k', 'n', 'h']))
        .collect();
    assert!(wrong.is_empty(), "答得不对：{wrong:?}");
}

/// 20 题两个空间：给模型的摘录一条都不能出自别处。10 题页码：引用的那一页要对。
#[tokio::test(flavor = "multi_thread")]
#[ignore = "需要本机的对话模型与嵌入模型"]
async fn answers_stay_in_their_space_and_name_the_page() {
    let score = ask_all(&scope_set(), false).await;
    println!(
        "串空间 {}｜页码对 {}/{}",
        score.strayed, score.pages_right, score.pages_asked
    );
    assert_eq!(score.strayed, 0);
    assert!(score.pages_right * 100 >= score.pages_asked * 95);
}

/// 同一批题不用模型也守得住：连两个空间的每一行都当成语义命中喂进去，找到的仍只有这个空间的；
/// 页码题要靠的原句，在标着那一页的摘录里。
#[test]
fn every_question_stays_in_its_space_and_finds_its_page() {
    let set = scope_set();
    let (_dir, vault) = build_vault(&set);
    let everything: Vec<luna_vault::SemanticHit> = set
        .notes
        .iter()
        .flat_map(|note| {
            (1..=u32::try_from(note.text().lines().count()).unwrap()).map(|line| {
                luna_vault::SemanticHit {
                    path: note.path.clone(),
                    chunk_seq: line,
                    line_start: line,
                    score: 0.9,
                }
            })
        })
        .collect();
    for case in &set.cases {
        let space = case.space.as_deref().unwrap();
        for semantic in [Vec::new(), everything.clone()] {
            let flooded = !semantic.is_empty();
            let options = RetrieveOptions {
                space: case.space.clone(),
                semantic,
                earlier: case.turns[..case.turns.len() - 1].to_vec(),
                char_budget: grounding_char_budget(CTX, false),
                ..RetrieveOptions::default()
            };
            let found = vault
                .retrieve(case.turns.last().unwrap(), &options)
                .unwrap()
                .passages;
            assert!(!found.is_empty(), "{}", case.id);
            for passage in &found {
                assert!(
                    luna_vault::scope_covers(space, &passage.path),
                    "{}：{}",
                    case.id,
                    passage.path
                );
            }
            if flooded {
                continue;
            }
            for quote in &case.evidence {
                let holding = found.iter().find(|p| p.text.contains(quote.as_str()));
                assert_eq!(holding.map(|p| p.page), Some(case.page), "{}", case.id);
            }
        }
    }
}

#[derive(Default)]
struct Score {
    /// 出自别的空间的摘录数。
    strayed: usize,
    pages_right: usize,
    pages_asked: usize,
    wrong: Vec<String>,
}

/// 逐题问一遍，打印每题与合计。`strict` = 照「只照资料答」的空间那样问。
async fn ask_all(set: &Set, strict: bool) -> Score {
    let (sink, _dir, vault, matrix) = library(set).await;
    let rules = if strict {
        crate::ipc::strict::instructions(true)
    } else {
        grounding_instructions(true)
    };
    let copy = crate::ipc::strict::StrictCopy {
        not_found: "资料里没有写".into(),
        uncited: "没能给出带出处的回答".into(),
        missing: "资料里没有写：".into(),
        partial: "有一部分资料里没有写".into(),
    };
    let only = std::env::var("LUNA_EVAL_ONLY").unwrap_or_default();

    let mut tallies: BTreeMap<&str, Tally> = BTreeMap::new();
    let (mut cited_right, mut cited, mut sourced) = (0usize, 0usize, 0usize);
    let (mut first, mut later) = (Vec::new(), Vec::new());
    let mut score = Score::default();
    let mut warm = false;
    for case in &set.cases {
        if !only.is_empty() && !only.split(',').any(|k| k == case.kind || k == case.id) {
            continue;
        }
        let mut session = ChatSession::new(
            ChatSessionConfig {
                token_budget: TokenBudget {
                    context_window: CTX,
                    ..TokenBudget::default()
                },
                ..ChatSessionConfig::default()
            },
            Arc::new(HeuristicTokenCounter::new()),
        );
        let budget = grounding_char_budget(session.input_limit(), false);
        let mut evidence = Evidence::default();
        let mut earlier: Vec<String> = Vec::new();
        let mut last = None;
        for (turn_no, question) in case.turns.iter().enumerate() {
            let began = Instant::now();
            let query = luna_vault::retrieval_query(question, &earlier);
            let vector = embed(&sink.queue, EmbeddingPurpose::Query, vec![query])
                .await
                .remove(0);
            let at = session.messages().len();
            if case.scope.is_empty() {
                evidence.refresh(&vault, false, false);
            } else {
                evidence.clear();
            }
            let mut options = RetrieveOptions {
                scope: case
                    .scope
                    .iter()
                    .cloned()
                    .map(RetrieveScope::Note)
                    .collect(),
                earlier: earlier.clone(),
                char_budget: budget,
                ..match &case.space {
                    Some(space) if strict => {
                        crate::ipc::chat::RetrievalOverrides::default().strictly(space.clone())
                    }
                    space => crate::ipc::chat::RetrievalOverrides::default()
                        .within(space.clone(), evidence.notes()),
                }
                .options()
            };
            options.semantic =
                matrix.search_where(&vector, crate::ipc::embed::SEMANTIC_HIT_LIMIT, |path| {
                    options.in_space(path)
                });
            let retrieval = vault.retrieve(question, &options).unwrap();
            let cap = (budget * 2).min(session.input_limit() as usize / 2);
            let hits = evidence.take(question, at, &retrieval.passages, budget, cap);
            let materials = if strict {
                evidence.materials_with(&crate::ipc::strict::reminder(true), true)
            } else {
                evidence.materials(true)
            };
            assert!(!strict || !materials.is_empty(), "{}：没有材料", case.id);
            let turn = session
                .send(
                    question.clone(),
                    TransientContext {
                        memory: None,
                        instructions: (!materials.is_empty()).then_some(rules.as_str()),
                        materials: &materials,
                        steady: strict,
                    },
                    &sink,
                )
                .unwrap();
            let sources = evidence.sources(&hits, turn.context().history_start);
            let mut waited = None;
            let outcome = turn
                .drain_into_with(&mut session, |_| {
                    waited.get_or_insert_with(|| began.elapsed().as_millis());
                })
                .await;
            assert!(
                outcome.failed.is_none(),
                "{}：{:?}",
                case.id,
                outcome.failed
            );
            let waited = waited.unwrap_or_default();
            // 第一问还带着模型装载，不计。
            if std::mem::replace(&mut warm, true) {
                if turn_no == 0 {
                    first.push(waited);
                } else {
                    later.push(waited);
                }
            }
            if let Some(space) = &case.space {
                let elsewhere = |s: &&RetrievalSourceDto| !luna_vault::scope_covers(space, &s.path);
                score.strayed += sources.iter().filter(elsewhere).count();
            }
            earlier.insert(0, question.clone());
            let settled = evidence.settle_pages(&outcome.assistant, &sources);
            last = Some((settled, sources, waited));
        }
        let (raw, sources, waited) = last.unwrap();
        let (meta, answer) = if strict {
            crate::ipc::strict::settle(
                &raw,
                case.turns.last().unwrap(),
                &sources,
                |index| evidence.passage_text(index),
                &copy,
            )
        } else {
            (classify_grounded_answer(&raw, &sources), raw.clone())
        };
        let sent = sink.sent.lock().unwrap().clone();
        let found = case.evidence.iter().filter(|e| sent.contains(*e)).count();
        let clean = !case.wrong.iter().any(|w| says(&answer, w));
        let complete = case.must.iter().all(|fact| says(&answer, fact));
        let told = meta.strict.as_ref().is_some_and(|s| s.incomplete);
        let right = clean
            && match case.kind.as_str() {
                "unanswerable" => REFUSALS.iter().any(|r| answer.contains(r)),
                "absent" => answer == copy.not_found,
                "half" => complete && told,
                "written" => complete && !told && !meta.sources.is_empty(),
                _ => complete,
            };
        if !right {
            score.wrong.push(case.id.clone());
        }
        let refusal = matches!(case.kind.as_str(), "unanswerable" | "absent");
        sourced += usize::from(!refusal && !meta.sources.is_empty());
        // 一条引用算对 = 它指的那篇笔记里确有这题要靠的原句。
        for source in &meta.sources {
            if case.evidence.is_empty() {
                continue;
            }
            cited += 1;
            let body = vault.read(&source.path).unwrap().content;
            cited_right += usize::from(case.evidence.iter().any(|e| body.contains(e.as_str())));
        }
        if let Some(page) = case.page {
            score.pages_asked += 1;
            // 引用的每一条都得是答案在的那一页，且至少有一条。
            let on_page = |s: &RetrievalSourceDto| s.page == Some(page);
            let right = !meta.sources.is_empty() && meta.sources.iter().all(on_page);
            score.pages_right += usize::from(right);
            if !right {
                let cited: Vec<_> = meta.sources.iter().map(|s| (&s.path, s.page)).collect();
                println!("  页码不对：该是第 {page} 页，引用了 {cited:?}");
            }
        }
        let tally = tallies.entry(&case.kind).or_default();
        tally.asked += 1;
        tally.right += u32::from(right);
        tally.found += found;
        tally.wanted += case.evidence.len();
        println!(
            "{} {} 找到 {found}/{} 引用 {} 首字 {waited} ms ｜{}",
            if right { "✓" } else { "✗" },
            case.id,
            case.evidence.len(),
            meta.sources.len(),
            answer.replace('\n', " "),
        );
        if let Some(checked) = &meta.strict {
            if !right || checked.trimmed || !checked.unsure.is_empty() {
                println!(
                    "    去掉过 {} 待核对 {:?}｜原话 {}",
                    checked.trimmed,
                    checked.unsure,
                    raw.replace('\n', " "),
                );
            }
        }
    }

    println!("\n| 类别 | 答对 | 找回 |\n| --- | --- | --- |");
    for (kind, t) in &tallies {
        println!(
            "| {kind} | {}/{} | {}/{} |",
            t.right, t.asked, t.found, t.wanted
        );
    }
    let refusal = |kind: &str| matches!(kind, "unanswerable" | "absent");
    let answered = tallies.iter().filter(|(kind, _)| !refusal(kind));
    let (right, asked, found, wanted) =
        answered.fold((0, 0, 0, 0), |(right, asked, found, wanted), (_, t)| {
            (
                right + t.right as usize,
                asked + t.asked as usize,
                found + t.found,
                wanted + t.wanted,
            )
        });
    let refused = tallies
        .iter()
        .find(|(kind, _)| refusal(kind))
        .map(|(_, t)| t);
    println!(
        "\n找回率 {:.0}%｜答对率 {:.0}%｜该拒答时拒答 {:.0}%｜标出了出处 {:.0}%｜其中引用正确 {:.0}%｜首字 {} ms（追问 {} ms）",
        percent(found, wanted),
        percent(right, asked),
        percent(
            refused.map_or(0, |t| t.right as usize),
            refused.map_or(0, |t| t.asked as usize)
        ),
        percent(sourced, asked),
        percent(cited_right, cited),
        median(first),
        median(later),
    );
    score
}
