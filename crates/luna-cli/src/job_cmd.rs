//! `luna translate | summarize | transcribe | batch`（PRD-08-001 / 004）：把一件活交给与应用同一条
//! `JobQueue`，结果走 stdout 或文件，过程说明走 stderr（`--quiet` 不说）。
//!
//! 全在本机、本进程里跑：对话模型起随包推理引擎，转写模型直接载入。应用开着时两边各载一份
//! （TDD-09 §4 的回退路径）。模型缺省跟应用里选的走（[`crate::device`]），选的那个这里用不了
//! 才退回本机缺省，并在 stderr 说一句。

use crate::{
    default_whisper_backend, export_format, export_options, local_router, ContentArg,
    ExportFormatArg, HanArg, EXIT_EMPTY, EXIT_UNREADABLE, EXIT_USAGE,
};
use clap::{Args, ValueEnum};
use luna_core::{
    AudioRef, CancelToken, Instruction, Job, JobEvent, JobKind, JobOrigin, JobResult, Lang,
    PartialPayload, Priority, PromptScope, ResultPayload, SummaryStyle, TextRef,
};
use luna_engine::{WhisperConfig, WhisperProvider};
use luna_jobqueue::{AdmissionCapacity, JobQueue, JobSink};
use luna_provider::{LlmHttpConfig, LlmHttpProvider, ProviderRegistry};
use serde::Serialize;
use std::io::{IsTerminal as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

/// 对话模型从哪来。
#[derive(Args)]
pub(crate) struct ChatModel {
    /// 对话模型 GGUF 文件；缺省用应用里为这件事选的本机模型。
    #[arg(long)]
    gguf: Option<PathBuf>,
    /// 引擎资源根（其下 `llama/` 为引擎包；缺省工作树的 `src-tauri/resources`）。
    #[arg(long)]
    resources: Option<PathBuf>,
}

#[derive(Args)]
pub(crate) struct TranslateArgs {
    /// 待翻译文本；不给或给 `-` 就从标准输入读。
    text: Option<String>,
    /// 目标语言（BCP-47，如 zh / en / ja）。
    #[arg(long, default_value = "zh")]
    target: String,
    /// 以 JSON 输出整份结果（字段与应用里的结果模型同名）。
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    model: ChatModel,
}

#[derive(Args)]
pub(crate) struct SummarizeArgs {
    /// 文本文件或笔记；不给或给 `-` 就从标准输入读。
    file: Option<PathBuf>,
    /// 一段话，或几条要点。
    #[arg(long, value_enum, default_value_t = StyleArg::Brief)]
    style: StyleArg,
    /// 用哪种语言写（BCP-47，如 zh / en / ja）。
    #[arg(long, default_value = "zh")]
    lang: String,
    /// 以 JSON 输出整份结果（字段与应用里的结果模型同名）。
    #[arg(long)]
    json: bool,
    #[command(flatten)]
    model: ChatModel,
}

#[derive(Clone, Copy, ValueEnum)]
enum StyleArg {
    Brief,
    Bullets,
}

/// 转写用什么模型、按什么语言。
#[derive(Args)]
pub(crate) struct SpeechModel {
    /// whisper ggml 模型文件；缺省用应用里选的转写模型（没装就用随包的小模型）。
    #[arg(long)]
    model: Option<PathBuf>,
    /// 说的语言（如 zh / en / ja）；缺省自动检测。
    #[arg(long)]
    lang: Option<String>,
    /// 结果写到这个目录。
    #[arg(long)]
    out: Option<PathBuf>,
    /// 以 JSON 输出整份结果（字段与应用里的结果模型同名）。
    #[arg(long)]
    json: bool,
}

#[derive(Args)]
#[command(group = clap::ArgGroup::new("format"))]
pub(crate) struct TranscribeArgs {
    /// 音视频文件，也认通配（`"*.mp4"`）。
    #[arg(required = true)]
    files: Vec<String>,
    /// 输出 SRT 字幕。
    #[arg(long, group = "format")]
    srt: bool,
    /// 输出 WebVTT 字幕。
    #[arg(long, group = "format")]
    vtt: bool,
    /// 输出 LRC 歌词。
    #[arg(long, group = "format")]
    lrc: bool,
    /// 输出纯文本（缺省）。
    #[arg(long, group = "format")]
    txt: bool,
    #[command(flatten)]
    speech: SpeechModel,
}

#[derive(Args)]
pub(crate) struct BatchArgs {
    /// 音视频文件，也认通配（`"*.mp4"`）。
    #[arg(required = true)]
    files: Vec<String>,
    /// 写成哪种格式；没给 `--out` 就写在各自的源文件旁边。
    #[arg(long)]
    to: ExportFormatArg,
    /// 同时处理几个文件。
    #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u8).range(1..=8))]
    concurrency: u8,
    #[command(flatten)]
    speech: SpeechModel,
}

// ---- 文本 ----

/// 一段命令行文本远到不了，小窗也省得内存。
const TRANSLATE_CTX: u32 = 4096;
/// 一篇几千到上万字的稿子；更长的由引擎报超出上下文，不截断。
const SUMMARIZE_CTX: u32 = 16_384;

pub(crate) async fn translate(args: TranslateArgs) -> ExitCode {
    let text = match args.text.as_deref() {
        Some(text) if text != "-" => text.to_owned(),
        given => match read_stdin(given.is_none()) {
            Ok(text) => text,
            Err(code) => return code,
        },
    };
    let kind = JobKind::Translate {
        text: TextRef::Inline(text),
        source: None,
        target: Lang::from(args.target.as_str()),
        instruction: None,
        template: None,
    };
    run_text(kind, args.model, "realtime_llm", TRANSLATE_CTX, args.json).await
}

pub(crate) async fn summarize(args: SummarizeArgs) -> ExitCode {
    let text = match args.file.as_deref() {
        Some(path) if path != Path::new("-") => match std::fs::read_to_string(path) {
            // 笔记的 frontmatter 不是正文。
            Ok(text) => luna_vault::body_of(&text).to_owned(),
            Err(e) => {
                eprintln!("luna: 读不了 {}：{e}", path.display());
                return ExitCode::from(EXIT_UNREADABLE);
            }
        },
        given => match read_stdin(given.is_none()) {
            Ok(text) => text,
            Err(code) => return code,
        },
    };
    let (style, instruction) = summary_style(args.style, &Lang::from(args.lang.as_str()));
    let kind = JobKind::Summarize {
        text: TextRef::Inline(text),
        style,
        instruction: Some(instruction),
    };
    run_text(kind, args.model, "default_llm", SUMMARIZE_CTX, args.json).await
}

/// 与应用的总结同一份提示词。
fn summary_style(style: StyleArg, lang: &Lang) -> (SummaryStyle, Instruction) {
    let (style, key) = match style {
        StyleArg::Brief => (SummaryStyle::Paragraph, "summary.paragraph"),
        StyleArg::Bullets => (SummaryStyle::Bullets, "summary.bullets"),
    };
    let instruction = luna_core::prompt::registry().instruction(
        PromptScope::Editor,
        key,
        &[("lang", lang.display_name())],
    );
    (style, instruction)
}

/// 读标准输入。`omitted` = 用户没写 `-`：前面没接管道就是漏了参数，不干等键盘。
fn read_stdin(omitted: bool) -> Result<String, ExitCode> {
    let mut stdin = std::io::stdin();
    if omitted && stdin.is_terminal() {
        eprintln!("luna: 没有输入——给出文本或文件，或用管道传进来");
        return Err(ExitCode::from(EXIT_USAGE));
    }
    let mut text = String::new();
    stdin.read_to_string(&mut text).map_err(|e| {
        eprintln!("luna: 读不了标准输入：{e}");
        ExitCode::from(EXIT_UNREADABLE)
    })?;
    Ok(text)
}

/// 起一个路由器跑一件文本活；正文边生成边写 stdout，`json` 时最后写整份结果。`slot` = 没给
/// `--gguf` 时跟应用的哪个分配槽走。
async fn run_text(kind: JobKind, model: ChatModel, slot: &str, ctx: u32, json: bool) -> ExitCode {
    if let JobKind::Translate { text, .. } | JobKind::Summarize { text, .. } = &kind {
        let TextRef::Inline(text) = text;
        if text.trim().is_empty() {
            eprintln!("luna: 输入是空的");
            return ExitCode::from(EXIT_EMPTY);
        }
    }
    let (gguf, role) = match model.gguf {
        // 按思考模型对待：关思考对不思考的模板无副作用，反过来正文会是空的（P0-1）。
        Some(gguf) => (gguf, luna_engine::llama::ModelRole::Chat { thinking: true }),
        None => match crate::device::Device::load().engine_model(slot) {
            Some(choice) => {
                let (id, candidate) = choice.announce();
                note!("luna: 对话模型 {id}");
                (candidate.path, candidate.role.into())
            }
            None => {
                eprintln!("luna: 这台机器上没有装本机对话模型——`luna model download <id>`，或用 --gguf 指一个");
                return ExitCode::from(EXIT_UNREADABLE);
            }
        },
    };
    let resources = model
        .resources
        .unwrap_or_else(local_router::default_resources);
    let router = match local_router::LocalRouter::start(&resources, "chat", &gguf, role, ctx).await
    {
        Ok(router) => router,
        Err(e) => {
            eprintln!("luna: {e}");
            return ExitCode::from(EXIT_UNREADABLE);
        }
    };
    let registry = ProviderRegistry::new();
    registry.register(Arc::new(LlmHttpProvider::new(LlmHttpConfig::local_engine(
        router.source(),
        "chat",
    ))));
    let queue = JobQueue::new(Arc::new(registry), AdmissionCapacity::for_capture_tracks(2));
    let mut streamed = false;
    let outcome = run_job(&queue, Job::new(kind, JobOrigin::Cli), |token| {
        if !json {
            streamed = true;
            print!("{token}");
            let _ = std::io::stdout().flush();
        }
    })
    .await;
    router.stop().await;
    match outcome {
        Ok(result) => {
            if json {
                println!("{}", to_json(&result));
            } else {
                // 一次性产出的 Provider 没有流式 token，补打全文。
                if let (false, ResultPayload::Text(text)) = (streamed, &result.payload) {
                    print!("{text}");
                }
                println!();
            }
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("\nluna: 失败 [{}] {}", error.code, error.message);
            ExitCode::FAILURE
        }
    }
}

/// 交给队列并等到它落定。
pub(crate) async fn run_job(
    queue: &JobQueue,
    job: Job,
    mut on_token: impl FnMut(&str),
) -> Result<JobResult, Failed> {
    let mut handle = queue.submit(job);
    while let Some(event) = handle.recv().await {
        match event {
            JobEvent::Partial(PartialPayload::Token(token)) => on_token(&token),
            JobEvent::Finished(result) => return Ok(result),
            JobEvent::Failed(error) => return Err(Failed::new(error.code(), error.to_string())),
            JobEvent::Cancelled => break,
            _ => {}
        }
    }
    Err(Failed::new("CANCELLED", "任务没有跑完"))
}

// ---- 转写 ----

pub(crate) async fn transcribe(args: TranscribeArgs) -> ExitCode {
    let format = match (args.srt, args.vtt, args.lrc) {
        (true, _, _) => ExportFormatArg::Srt,
        (_, true, _) => ExportFormatArg::Vtt,
        (_, _, true) => ExportFormatArg::Lrc,
        _ => ExportFormatArg::Txt,
    };
    run_files(args.files, format, None, args.speech).await
}

pub(crate) async fn batch(args: BatchArgs) -> ExitCode {
    if args.to == ExportFormatArg::Md {
        eprintln!("luna: 转写没有 Markdown 格式——用 srt / vtt / ass / lrc / bcc / txt");
        return ExitCode::from(EXIT_USAGE);
    }
    run_files(args.files, args.to, Some(args.concurrency), args.speech).await
}

/// 一个文件的下场（`--json` 的一项）。
#[derive(Serialize)]
struct FileReport {
    file: PathBuf,
    /// 写出的文件；只写 stdout 时为 `null`。
    output: Option<PathBuf>,
    result: Option<JobResult>,
    error: Option<Failed>,
}

#[derive(Debug, Serialize)]
pub(crate) struct Failed {
    pub code: String,
    pub message: String,
}

impl Failed {
    fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}

/// `concurrency` 为 `None` = `luna transcribe`：逐个来，只有一个文件且没给 `--out` 时写 stdout。
async fn run_files(
    inputs: Vec<String>,
    format: ExportFormatArg,
    concurrency: Option<u8>,
    speech: SpeechModel,
) -> ExitCode {
    let files = match expand_inputs(&inputs) {
        Ok(files) => files,
        Err(message) => {
            eprintln!("luna: {message}");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    if let Some(dir) = &speech.out {
        if let Err(e) = std::fs::create_dir_all(dir) {
            eprintln!("luna: 建不了 {}：{e}", dir.display());
            return ExitCode::FAILURE;
        }
    }
    // `transcribe` 单个文件写 stdout、`--json` 只给 JSON；其余写在源文件旁边或 `--out` 里。
    let to_files =
        speech.out.is_some() || concurrency.is_some() || (files.len() > 1 && !speech.json);
    let model = match speech.model {
        Some(model) => model,
        None => crate::device::Device::load().asr_model().announce().1,
    };
    note!("luna: 转写模型 {}", model.display());
    let provider = match WhisperProvider::load(
        WhisperConfig::new(&model)
            .with_backend(default_whisper_backend())
            .with_default_lang(speech.lang.clone()),
    ) {
        Ok(provider) => provider,
        Err(e) => {
            eprintln!("luna: 载入转写模型失败（{}）：{e}", model.display());
            return ExitCode::from(EXIT_UNREADABLE);
        }
    };
    let registry = ProviderRegistry::new();
    registry.register(Arc::new(provider));
    let queue = Arc::new(JobQueue::new(
        Arc::new(registry),
        AdmissionCapacity::for_capture_tracks(1),
    ));
    let priority = match concurrency {
        Some(_) => Priority::Background,
        None => Priority::Normal,
    };
    let slots = Arc::new(tokio::sync::Semaphore::new(concurrency.unwrap_or(1).into()));

    let total = files.len();
    let mut tasks = Vec::with_capacity(total);
    for (index, file) in files.into_iter().enumerate() {
        let output = to_files.then(|| output_path(&file, speech.out.as_deref(), format));
        let (queue, slots, lang) = (Arc::clone(&queue), Arc::clone(&slots), speech.lang.clone());
        tasks.push(tokio::spawn(async move {
            let _slot = slots.acquire_owned().await;
            note!("luna: [{}/{total}] {}", index + 1, file.display());
            let outcome =
                transcribe_file(&queue, &file, output.as_deref(), format, lang, priority).await;
            match outcome {
                Ok((result, text)) => (file, output, Ok((result, text))),
                Err(error) => {
                    eprintln!(
                        "luna: {}：失败 [{}] {}",
                        file.display(),
                        error.code,
                        error.message
                    );
                    (file, None, Err(error))
                }
            }
        }));
    }

    let mut reports = Vec::with_capacity(total);
    for task in tasks {
        let (file, output, outcome) = match task.await {
            Ok(done) => done,
            Err(e) => {
                eprintln!("luna: 任务异常退出：{e}");
                return ExitCode::FAILURE;
            }
        };
        let (result, error) = match outcome {
            Ok((result, text)) => {
                if !to_files && !speech.json {
                    print!("{text}");
                }
                (Some(result), None)
            }
            Err(error) => (None, Some(error)),
        };
        reports.push(FileReport {
            file,
            output,
            result,
            error,
        });
    }
    if speech.json {
        println!("{}", to_json(&reports));
    }
    let failed = reports.iter().filter(|r| r.error.is_some()).count();
    if failed > 0 {
        if total > 1 {
            eprintln!("luna: {total} 个文件里有 {failed} 个没做成");
        }
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// 解码 → 转写 → 渲染 →（给了 `output` 就）写出。返回结果与渲染好的文本。
async fn transcribe_file(
    queue: &JobQueue,
    file: &Path,
    output: Option<&Path>,
    format: ExportFormatArg,
    lang: Option<String>,
    priority: Priority,
) -> Result<(JobResult, String), Failed> {
    // 先看一眼，免得转写完几十分钟才发现写不进去；真正不覆盖由写出时的 `create_new` 保证。
    if let Some(path) = output.filter(|path| path.exists()) {
        return Err(already_there(path));
    }
    let source = file.to_owned();
    let pcm = tokio::task::spawn_blocking(move || {
        luna_audio::decoder::decode_media_to_pcm(&source, &CancelToken::new())
    })
    .await
    .map_err(|e| Failed::new("DECODE_FAILED", e.to_string()))?
    .map_err(|e| Failed::new("DECODE_FAILED", e.to_string()))?;
    let mut job = Job::new(
        JobKind::Transcribe {
            audio: AudioRef::Pcm(pcm),
            lang_hint: lang.as_deref().map(Lang::from),
            initial_prompt: None,
        },
        JobOrigin::Cli,
    );
    job.priority = priority;
    let result = run_job(queue, job, |_| {}).await?;
    let ResultPayload::Segments(segments) = &result.payload else {
        return Err(Failed::new("UNEXPECTED_RESULT", "转写没有返回分段"));
    };
    let options = export_options(
        ContentArg::Source,
        format,
        0,
        false,
        None,
        None,
        true,
        HanArg::Keep,
    );
    let text = luna_export::ExportRegistry::with_builtin()
        .export(
            export_format(format),
            &luna_export::Exportable::Segments(segments.clone()),
            &options,
        )
        .map_err(|e| Failed::new("EXPORT_FAILED", e.to_string()))?;
    if let Some(path) = output {
        write_new(path, &text)?;
        note!("luna: 已写出 {}", path.display());
    }
    Ok((result, text))
}

/// 逐个展开：就是一个文件的原样用（文件名可以带 `[`），否则按通配展开（Windows 的终端不替人
/// 展开）。哪一项什么都没对上就整次不跑。
fn expand_inputs(inputs: &[String]) -> Result<Vec<PathBuf>, String> {
    let mut files = Vec::new();
    for input in inputs {
        if Path::new(input).is_file() {
            files.push(PathBuf::from(input));
            continue;
        }
        let before = files.len();
        let matches = glob::glob(input).map_err(|e| format!("通配写得不对（{input}）：{e}"))?;
        files.extend(matches.flatten().filter(|path| path.is_file()));
        if files.len() == before {
            return Err(format!("没有这个文件：{input}"));
        }
    }
    Ok(files)
}

/// 写在 `dir`（缺省源文件旁边），名字是源文件名换扩展名。
fn output_path(file: &Path, dir: Option<&Path>, format: ExportFormatArg) -> PathBuf {
    let named = file.with_extension(export_format(format).extension());
    match (dir, named.file_name()) {
        (Some(dir), Some(name)) => dir.join(name),
        _ => named,
    }
}

/// 只新建、不覆盖：同名文件可能是改好的字幕，也可能是这一批里重名的另一个文件刚写的。
fn write_new(path: &Path, text: &str) -> Result<(), Failed> {
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::AlreadyExists => already_there(path),
            _ => Failed::new("WRITE_FAILED", format!("{}：{e}", path.display())),
        })?;
    file.write_all(text.as_bytes())
        .map_err(|e| Failed::new("WRITE_FAILED", format!("{}：{e}", path.display())))
}

fn already_there(path: &Path) -> Failed {
    Failed::new(
        "OUTPUT_EXISTS",
        format!("{} 已经有了，没有覆盖", path.display()),
    )
}

fn to_json(value: &impl Serialize) -> String {
    serde_json::to_string_pretty(value).expect("结果模型可序列化")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wildcards_expand_and_a_miss_stops_the_whole_run() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["b.mp4", "a.mp4", "[1].mp4", "notes.txt"] {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let arg = |name: &str| dir.path().join(name).to_string_lossy().into_owned();
        let names = |inputs: &[String]| {
            expand_inputs(inputs).map(|files| {
                files
                    .iter()
                    .map(|f| f.file_name().unwrap().to_string_lossy().into_owned())
                    .collect::<Vec<_>>()
            })
        };
        assert_eq!(
            names(&[arg("*.mp4")]).unwrap(),
            ["[1].mp4", "a.mp4", "b.mp4"]
        );
        assert_eq!(names(&[arg("[1].mp4")]).unwrap(), ["[1].mp4"]);
        assert!(names(&[arg("a.mp4"), arg("*.mkv")]).is_err());
    }

    #[test]
    fn an_existing_subtitle_is_never_overwritten() {
        let dir = tempfile::tempdir().unwrap();
        let path = output_path(
            Path::new("/v/clip.v1.mp4"),
            Some(dir.path()),
            ExportFormatArg::Srt,
        );
        assert_eq!(path, dir.path().join("clip.v1.srt"));
        write_new(&path, "改好的").unwrap();
        assert_eq!(write_new(&path, "新的").unwrap_err().code, "OUTPUT_EXISTS");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "改好的");
    }

    #[test]
    fn each_summary_style_asks_for_its_own_shape_in_the_chosen_language() {
        let lang = Lang::from("ja");
        let (brief, brief_text) = summary_style(StyleArg::Brief, &lang);
        let (bullets, bullets_text) = summary_style(StyleArg::Bullets, &lang);
        assert_eq!(brief, SummaryStyle::Paragraph);
        assert_eq!(bullets, SummaryStyle::Bullets);
        assert_ne!(brief_text.as_str(), bullets_text.as_str());
        assert!(brief_text.as_str().contains(lang.display_name()));
    }

    /// 样本 → SRT 走完整条路（TDD-09 §6）。随包模型由 `scripts/` 取下来，没取的检出里跳过。
    #[tokio::test]
    async fn a_golden_sample_becomes_an_srt_file() {
        let resources = local_router::default_resources();
        let sample =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden-asr/en/1462-170142-0002.wav");
        let tiny = resources.join("models/ggml-tiny-q5_1.bin");
        if !tiny.is_file() {
            eprintln!("跳过：没有随包转写模型");
            return;
        }
        let out = tempfile::tempdir().unwrap();
        run_files(
            vec![sample.to_string_lossy().into_owned()],
            ExportFormatArg::Srt,
            Some(1),
            SpeechModel {
                // 显式给：缺省会去读这台机器上应用的设置。
                model: Some(tiny),
                lang: Some("en".into()),
                out: Some(out.path().to_owned()),
                json: false,
            },
        )
        .await;
        let srt = std::fs::read_to_string(out.path().join("1462-170142-0002.srt")).unwrap();
        assert!(srt.starts_with("1\n00:00:00,000 --> "), "{srt}");
        assert!(srt.contains("blushed"), "{srt}");
    }
}
