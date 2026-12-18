//! `luna model | provider`（PRD-08-002）：模型与 Provider 的查看、下载、设缺省、试跑。清单、磁盘
//! 布局、安装编排与「每件事用哪个模型」都是应用同一份（`luna-model-fetch` / `luna-model-catalog`），
//! 这里只管参数、输出与退出码（TDD-09 §3）。
//!
//! 只碰本机：服务端的 Provider 要账户会话，交给应用（PRD-23-009）；下载只走目录登记的来源，
//! 不走要连服务端才拿得到的镜像。目录只认随包的——应用验签缓存的在线目录归 `luna-cloud`，
//! 所以装着的版本与这里看到的不同时不覆盖（[`would_replace`]）。

use crate::device::{engine_build, Device};
use crate::job_cmd::{run_job, Failed};
use crate::{EXIT_APP_RUNNING, EXIT_UNREADABLE, EXIT_USAGE};
use clap::Subcommand;
use luna_core::{AudioRef, EmbeddingPurpose, Job, JobKind, JobOrigin, Lang, PcmBuffer, TextRef};
use luna_jobqueue::{AdmissionCapacity, JobQueue};
use luna_model_catalog::assignment::{self, SLOTS};
use luna_model_catalog::{ModelEntry, SourcePreference};
use luna_model_fetch::install::{
    install_luna_managed_model, DirectArtifactFetcher, ModelInstallProgress,
    ModelInstallProgressSink,
};
use luna_model_fetch::inventory::{inventory, ModelRecord};
use luna_provider::ProviderRegistry;
use serde::Serialize;
use std::path::Path;
use std::process::ExitCode;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Instant;

#[derive(Subcommand)]
pub(crate) enum ModelCommand {
    /// 列出模型：装没装、能不能用，以及每件事此刻用哪个。
    List {
        /// 以 JSON 输出（字段与应用里的模型条目、模型分配同名）。
        #[arg(long)]
        json: bool,
    },
    /// 下载目录里的一个模型（与应用同一条安装：断点续传、大小与 sha256 校验）。中途 Ctrl-C
    /// 留下断点，再跑一次接着下。应用开着时拒绝（退出码 6），关掉应用再下，或在应用里下载。
    Download {
        /// 模型 id（见 `luna model list`）。
        id: String,
    },
    /// 设某件事缺省用哪个模型（槽位名与应用相同：default_llm、realtime_llm、realtime_asr、
    /// batch_asr、default_embedding）。应用开着时拒绝（退出码 6），关掉应用再设。
    SetDefault {
        /// 槽位。
        slot: String,
        /// 已装好的模型 id。
        id: String,
    },
}

#[derive(Subcommand)]
pub(crate) enum ProviderCommand {
    /// 列出 Provider：本机的能不能跑、用哪个模型；服务端的只列出，不在命令行里用。
    List {
        /// 以 JSON 输出。
        #[arg(long)]
        json: bool,
    },
    /// 对一个本机 Provider 发一件最小的活，报是否跑通与耗时。
    Test {
        /// Provider id（见 `luna provider list`）。
        id: String,
        /// 以 JSON 输出。
        #[arg(long)]
        json: bool,
    },
}

pub(crate) async fn model(command: ModelCommand) -> ExitCode {
    // 清单读不出配置时说一句照常列；下载与设缺省各自拒绝。
    let device = if matches!(command, ModelCommand::List { .. }) {
        Device::load()
    } else {
        Device::load_quiet()
    };
    match command {
        ModelCommand::List { json } => list(&device, json),
        ModelCommand::Download { id } => download(&device, &id).await,
        ModelCommand::SetDefault { slot, id } => set_default(&device, &slot, &id),
    }
}

// ---- list ----

/// 与应用的模型条目（`ModelEntryDto`）同名的字段。
#[derive(Serialize)]
struct ModelRow<'a> {
    id: &'a str,
    name: &'a str,
    origin: &'a str,
    status: &'static str,
    effective_capabilities: &'a [String],
    license_label: &'a str,
    size_bytes: Option<f64>,
    partial_bytes: Option<f64>,
    assigned_slots: Vec<&'static str>,
}

/// 与应用的模型分配（`ModelAssignmentDto`）同名的字段。
#[derive(Serialize)]
struct AssignmentRow {
    slot: &'static str,
    setting_key: &'static str,
    configured_target: Option<String>,
    effective_target: Option<String>,
    source: &'static str,
}

#[derive(Serialize)]
struct ListOutput<'a> {
    models: Vec<ModelRow<'a>>,
    assignments: Vec<AssignmentRow>,
}

fn assignments(device: &Device) -> Vec<AssignmentRow> {
    let engine = device.engine_models();
    SLOTS
        .iter()
        .map(|(slot, key, _, _)| AssignmentRow {
            slot,
            setting_key: key,
            configured_target: assignment::configured(&|k| device.settings.get_str(k), slot),
            effective_target: device.effective_target(slot, &engine),
            source: device.source(slot),
        })
        .collect()
}

fn list(device: &Device, json: bool) -> ExitCode {
    let records = inventory(&device.models_root, engine_build());
    let assignments = assignments(device);
    let models = records
        .iter()
        .map(|record| ModelRow {
            id: &record.id,
            name: &record.name,
            origin: &record.origin,
            status: record.status(),
            effective_capabilities: &record.declared_capabilities,
            license_label: &record.license_label,
            size_bytes: record.size_bytes,
            partial_bytes: (!record.installed)
                .then(|| luna_model_fetch::layout::partial_bytes(&device.models_root, &record.id))
                .flatten()
                .map(|bytes| bytes as f64),
            // 与应用同义：解析到它、且此刻真能用（装着、能力对得上）才算分给了这个槽位。
            assigned_slots: SLOTS
                .iter()
                .zip(&assignments)
                .filter(|((slot, _, _, capability), row)| {
                    row.effective_target.as_deref() == Some(&record.id)
                        && assignable(&records, slot, capability, &record.id).is_ok()
                })
                .map(|(_, row)| row.slot)
                .collect(),
        })
        .collect::<Vec<_>>();
    if json {
        println!(
            "{}",
            serde_json::to_string(&ListOutput {
                models,
                assignments
            })
            .unwrap_or_default()
        );
        return ExitCode::SUCCESS;
    }
    for row in &models {
        let partial = row
            .partial_bytes
            .map(|bytes| format!("（已下 {} MB，可续传）", (bytes / 1e6).round()))
            .unwrap_or_default();
        println!("{:<36} {:<12} {}{partial}", row.id, row.status, row.name);
    }
    println!();
    for row in &assignments {
        let target = row.effective_target.as_deref().unwrap_or("（未定）");
        println!("{:<18} {target}（{}）", row.slot, row.source);
    }
    ExitCode::SUCCESS
}

// ---- download ----

async fn download(device: &Device, id: &str) -> ExitCode {
    // 读不出的配置里严格本地开没开、模型根在哪都不知道：不联网，也不往缺省的模型根里装。
    if let (Some(reason), Some(file)) = (&device.unreadable, &device.config_file) {
        eprintln!(
            "luna: {} 读不出（{reason}），不下载——严格本地与模型存储位置都在这份配置里",
            file.display()
        );
        return ExitCode::from(EXIT_UNREADABLE);
    }
    // 「同时只装一件」与「正在搬模型存储」都只在应用进程里知道，两边同下一个模型会写坏断点。
    // 只看不拿锁：下载要好几分钟，占着锁会让这期间启动的应用整场都不算「开着」。
    // shortcut: 下载途中才打开应用的不拦，坏文件由 sha256 校验挡下；要拦就给安装入口加文件锁。
    if device
        .config_dir()
        .is_some_and(luna_config::app_lock::is_held)
    {
        eprintln!("luna: 应用开着——关掉应用再下载，或在应用里下载");
        return ExitCode::from(EXIT_APP_RUNNING);
    }
    if device.settings.strict_local() {
        eprintln!("luna: 严格本地模式开着，不联网下载（在应用的隐私设置里关掉后再试）");
        return ExitCode::from(EXIT_USAGE);
    }
    let spec = if id == assignment::BUNDLED_WHISPER_ID {
        Some(luna_model_fetch::inventory::bundled_tiny_spec())
    } else {
        luna_model_catalog::downloadable(engine_build()).find(|entry| entry.id == id)
    };
    let Some(spec) = spec else {
        eprintln!("luna: 目录里没有能在这台机器上下载的 {id}（`luna model list` 看有哪些）");
        return ExitCode::from(EXIT_USAGE);
    };
    if let Some(message) = would_replace(&device.models_root, spec) {
        eprintln!("luna: {message}");
        return ExitCode::from(EXIT_USAGE);
    }
    let preference = SourcePreference::from_setting(
        &device
            .settings
            .get_str("models.download_source")
            .unwrap_or_default(),
    );
    match install(&device.models_root, spec, preference).await {
        Ok(()) => {
            note!("luna: {id} 已装好");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("\nluna: 下载失败：{error}");
            ExitCode::FAILURE
        }
    }
}

/// 装着的那份与命令行看到的目录条目不是同一版时不覆盖：命令行只读随包目录，应用可能已按
/// 在线目录更新过它，照装就是降级（而且可能正被引擎用着）。
fn would_replace(root: &Path, spec: &ModelEntry) -> Option<String> {
    let installed = luna_model_fetch::layout::installed_sha256(root, spec)?;
    (installed != spec.weights.sha256).then(|| {
        format!(
            "{} 装着的版本与命令行看到的目录不同（可能是应用按在线目录更新过），不覆盖——要更新请在应用里操作",
            spec.id
        )
    })
}

/// 与应用同一条安装编排；进度一行一行刷在 stderr 上。
async fn install(
    root: &Path,
    spec: &ModelEntry,
    preference: SourcePreference,
) -> Result<(), String> {
    install_luna_managed_model(
        root.to_path_buf(),
        spec,
        &StderrProgress::default(),
        &DirectArtifactFetcher,
        preference,
    )
    .await
}

/// 下载进度：百分比变了才刷新，`--quiet` 时不说。
#[derive(Default)]
struct StderrProgress {
    shown: AtomicU64,
}

impl ModelInstallProgressSink for StderrProgress {
    fn report(&self, progress: ModelInstallProgress) {
        match progress {
            ModelInstallProgress::Started { total_bytes } => {
                note!("luna: 下载 {:.0} MB", total_bytes as f64 / 1e6);
            }
            ModelInstallProgress::Downloading {
                received_bytes,
                total_bytes,
            } => {
                let percent = received_bytes.saturating_mul(100) / total_bytes.max(1);
                if self.shown.swap(percent + 1, Ordering::Relaxed) != percent + 1
                    && !crate::QUIET.load(Ordering::Relaxed)
                {
                    eprint!("\r{percent:>3}%");
                }
            }
            ModelInstallProgress::Extracting | ModelInstallProgress::Finalizing => {}
            ModelInstallProgress::Installed { .. } => note!(""),
        }
    }
}

// ---- set-default ----

fn set_default(device: &Device, slot: &str, id: &str) -> ExitCode {
    let Some((key, _, capability)) = assignment::slot_meta(slot) else {
        let names: Vec<_> = SLOTS.iter().map(|(slot, ..)| *slot).collect();
        eprintln!("luna: 没有 {slot} 这个槽位（可选：{}）", names.join("、"));
        return ExitCode::from(EXIT_USAGE);
    };
    let (Some(file), Some(dir)) = (device.config_file.as_deref(), device.config_dir()) else {
        eprintln!("luna: 定不下来应用的配置文件——用 --config 指一份");
        return ExitCode::from(EXIT_USAGE);
    };
    // 只改已有的配置，不在别处新建一份（连锁文件也不留）。
    if !file.is_file() {
        eprintln!(
            "luna: 没有 {}——先打开一次应用，或用 --config 指一份已有的配置",
            file.display()
        );
        return ExitCode::from(EXIT_UNREADABLE);
    }
    let refuse = || {
        eprintln!("luna: 应用开着——它会用自己内存里的设置覆盖这次修改；关掉应用再设，或在应用里改");
        ExitCode::from(EXIT_APP_RUNNING)
    };
    // 拿到锁之后应用再启动也拿不到，二者不会同时写这份文件。
    if luna_config::app_lock::is_held(dir) {
        return refuse();
    }
    let Some(_lock) = luna_config::app_lock::hold(dir) else {
        return refuse();
    };
    // 读不出的配置不覆盖（TDD-05 §7.3）：照写会把整份配置——连同严格本地——换成缺省值。
    let (mut settings, outcome) = luna_config::Settings::load_path(file);
    if let luna_config::LoadOutcome::Recovered(reason) = &outcome {
        eprintln!(
            "luna: {} 读不出（{reason}），不覆盖——在应用里修好或删掉后再设",
            file.display()
        );
        return ExitCode::from(EXIT_UNREADABLE);
    }
    // 模型根取自刚读到的这份配置（读不出时上面已经拒了）。
    let records = inventory(&device.models_root, engine_build());
    if let Err((code, message)) = assignable(&records, slot, capability, id) {
        eprintln!("luna: {message}");
        return ExitCode::from(code);
    }
    // 应用的 `config_values_reset` 通知同义：写回会把这几项的过期取值换成缺省，先说出来（只说键名）。
    if let luna_config::LoadOutcome::LoadedWithDropped(dropped) = &outcome {
        let keys: Vec<_> = dropped.iter().map(|item| item.key.as_str()).collect();
        eprintln!(
            "luna: 配置里 {} 项取值已过期，写回时恢复默认：{}",
            keys.len(),
            keys.join("、")
        );
    }
    settings.set(key, id);
    if let Err(e) = settings.save_path(file) {
        eprintln!("luna: 写不进 {}：{e}", file.display());
        return ExitCode::FAILURE;
    }
    note!("luna: {slot} 缺省用 {id}");
    ExitCode::SUCCESS
}

/// 与应用的分配就绪判定同一道：装着、声明了这个槽位要的能力、嵌入模型过了分块基准。
fn assignable(
    records: &[ModelRecord],
    slot: &str,
    capability: &str,
    id: &str,
) -> Result<(), (u8, String)> {
    let Some(record) = records.iter().find(|record| record.id == id) else {
        return Err((
            EXIT_USAGE,
            format!("没有 {id} 这个模型（`luna model list` 看有哪些）"),
        ));
    };
    if !matches!(record.status(), "installed" | "bundled") {
        return Err((
            EXIT_UNREADABLE,
            format!("{id} 还没装（`luna model download {id}`）"),
        ));
    }
    if !record.declared_capabilities.iter().any(|c| c == capability) {
        return Err((
            EXIT_USAGE,
            format!("{id} 做不了 {slot} 要的「{capability}」"),
        ));
    }
    if slot == "default_embedding" && !luna_vault::production_embedding_entry(id) {
        return Err((
            EXIT_USAGE,
            format!("{id} 还没有经过验证的分块基准，不能当默认嵌入模型"),
        ));
    }
    Ok(())
}

// ---- provider ----

/// 本机 Provider 与它们各自跟随的分配槽。
const LOCAL_PROVIDERS: [(&str, &str); 4] = [
    (luna_engine::WHISPER_PROVIDER_ID, "batch_asr"),
    (luna_provider::LOCAL_LLM_PROVIDER_ID, "default_llm"),
    (
        luna_provider::LOCAL_LLM_REALTIME_PROVIDER_ID,
        "realtime_llm",
    ),
    (luna_provider::LOCAL_EMBED_PROVIDER_ID, "default_embedding"),
];

/// 服务端 Provider：要账户会话，命令行不用（PRD-23-009）。
const SERVER_PROVIDERS: [&str; 3] = [
    luna_provider::asr_remote::REMOTE_ASR_PROVIDER_ID,
    luna_provider::CLOUD_LLM_PROVIDER_ID,
    luna_provider::CLOUD_EMBED_PROVIDER_ID,
];

#[derive(Serialize)]
struct ProviderRow {
    id: &'static str,
    location: &'static str,
    slot: Option<&'static str>,
    model: Option<String>,
    usable: bool,
}

pub(crate) async fn provider(command: ProviderCommand) -> ExitCode {
    let device = Device::load();
    match command {
        ProviderCommand::List { json } => provider_list(&device, json),
        ProviderCommand::Test { id, json } => provider_test(&device, &id, json).await,
    }
}

fn provider_list(device: &Device, json: bool) -> ExitCode {
    let rows = provider_rows(device);
    if json {
        println!("{}", serde_json::to_string(&rows).unwrap_or_default());
        return ExitCode::SUCCESS;
    }
    for row in &rows {
        let model = match (row.location, &row.model) {
            ("server", _) => "（服务端，交给应用）",
            (_, Some(model)) if row.usable => model,
            _ => "（没装能用的模型）",
        };
        println!("{:<22} {model}", row.id);
    }
    ExitCode::SUCCESS
}

fn provider_rows(device: &Device) -> Vec<ProviderRow> {
    let mut rows: Vec<ProviderRow> = LOCAL_PROVIDERS
        .iter()
        .map(|(id, slot)| {
            // 转写总有一个「该用谁」，但随包档两处都不在时它跑不起来。
            let (model, usable) = if *slot == "batch_asr" {
                let choice = device.asr_model();
                let usable = choice.model.is_file();
                (Some(choice.id), usable)
            } else {
                let model = device.engine_model(slot).map(|choice| choice.id);
                // 引擎包不在时 `test` 起不来，这里也不报能用。
                let usable = model.is_some()
                    && luna_engine::llama::runtime::locate(&device.resources).is_some();
                (model, usable)
            };
            ProviderRow {
                id,
                location: "local",
                slot: Some(slot),
                usable,
                model,
            }
        })
        .collect();
    rows.extend(SERVER_PROVIDERS.iter().map(|id| ProviderRow {
        id,
        location: "server",
        slot: None,
        model: None,
        usable: false,
    }));
    rows
}

#[derive(Serialize)]
struct TestOutput<'a> {
    provider: &'a str,
    model: &'a str,
    latency_ms: u128,
}

async fn provider_test(device: &Device, id: &str, json: bool) -> ExitCode {
    if SERVER_PROVIDERS.contains(&id) {
        eprintln!(
            "luna: {id} 在服务端——命令行只试本机 Provider；服务端的连接在应用里测（PRD-23-009）"
        );
        return ExitCode::from(EXIT_USAGE);
    }
    let Some((_, slot)) = LOCAL_PROVIDERS.iter().find(|(local, _)| *local == id) else {
        eprintln!("luna: 没有 {id} 这个 Provider（`luna provider list` 看有哪些）");
        return ExitCode::from(EXIT_USAGE);
    };
    let started = Instant::now();
    let outcome = if *slot == "batch_asr" {
        test_whisper(device).await
    } else {
        test_engine(device, slot).await
    };
    match outcome {
        Ok(model) => {
            let latency_ms = started.elapsed().as_millis();
            if json {
                let output = TestOutput {
                    provider: id,
                    model: &model,
                    latency_ms,
                };
                println!("{}", serde_json::to_string(&output).unwrap_or_default());
            } else {
                println!("ok {id} {model} {latency_ms} ms");
            }
            ExitCode::SUCCESS
        }
        Err(Probe::Missing(message)) => {
            eprintln!("luna: {message}");
            ExitCode::from(EXIT_UNREADABLE)
        }
        Err(Probe::Failed(failed)) => {
            eprintln!("luna: 失败 [{}] {}", failed.code, failed.message);
            ExitCode::FAILURE
        }
    }
}

enum Probe {
    /// 模型没装 / 载入不了（退出码 3）。
    Missing(String),
    /// 跑了，没跑通（退出码 1）。
    Failed(Failed),
}

/// 一秒静音交给转写：载入模型 + 跑通一次解码。
async fn test_whisper(device: &Device) -> Result<String, Probe> {
    let (id, weight) = device.asr_model().announce();
    let provider = luna_engine::WhisperProvider::load(
        luna_engine::WhisperConfig::new(&weight).with_backend(crate::default_whisper_backend()),
    )
    .map_err(|e| Probe::Missing(format!("载入转写模型失败（{}）：{e}", weight.display())))?;
    let registry = ProviderRegistry::new();
    registry.register(Arc::new(provider));
    let queue = JobQueue::new(Arc::new(registry), AdmissionCapacity::for_capture_tracks(1));
    let silence = PcmBuffer {
        sample_rate: 16_000,
        channels: 1,
        samples: vec![0.0; 16_000],
    };
    let job = Job::new(
        JobKind::Transcribe {
            audio: AudioRef::Pcm(silence),
            lang_hint: None,
            initial_prompt: None,
        },
        JobOrigin::Cli,
    );
    run_job(&queue, job, |_| {}).await.map_err(Probe::Failed)?;
    Ok(id)
}

/// 起随包引擎、发一件最小的活（一词翻译 / 一段嵌入）。
async fn test_engine(device: &Device, slot: &str) -> Result<String, Probe> {
    let (id, candidate) = device
        .engine_model(slot)
        .ok_or_else(|| Probe::Missing(format!("{slot} 没有装着的本机模型（`luna model list`）")))?
        .announce();
    let router = crate::local_router::LocalRouter::start(
        &crate::local_router::default_resources(),
        &id,
        &candidate.path,
        candidate.role.into(),
        4096,
    )
    .await
    .map_err(Probe::Missing)?;
    let registry = ProviderRegistry::new();
    let kind = if slot == "default_embedding" {
        registry.register(Arc::new(luna_provider::EmbedHttpProvider::new(
            luna_provider::EmbedHttpConfig::local_engine(router.source(), &id),
        )));
        JobKind::Embed {
            purpose: EmbeddingPurpose::Query,
            texts: vec!["hello".to_owned()],
        }
    } else {
        registry.register(Arc::new(luna_provider::LlmHttpProvider::new(
            luna_provider::LlmHttpConfig::local_engine(router.source(), &id),
        )));
        JobKind::Translate {
            text: TextRef::Inline("hello".to_owned()),
            source: None,
            target: Lang::from("zh"),
            instruction: None,
            template: None,
        }
    };
    let queue = JobQueue::new(Arc::new(registry), AdmissionCapacity::for_capture_tracks(1));
    let outcome = run_job(&queue, Job::new(kind, JobOrigin::Cli), |_| {}).await;
    router.stop().await;
    outcome.map_err(Probe::Failed)?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use sha2::{Digest, Sha256};
    use std::io::{Read as _, Write as _};

    /// 只服务一次的本地假镜像：返回它收到的请求头。
    fn serve_once(response: Vec<u8>) -> (String, std::thread::JoinHandle<String>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(5)))
                .unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 1024];
            while !request.windows(4).any(|w| w == b"\r\n\r\n") {
                let size = stream.read(&mut chunk).unwrap();
                if size == 0 {
                    break;
                }
                request.extend_from_slice(&chunk[..size]);
            }
            stream.write_all(&response).unwrap();
            String::from_utf8_lossy(&request).to_lowercase()
        });
        (format!("http://{address}/weights.bin"), handle)
    }

    fn response(status: &str, extra: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\n{extra}Connection: close\r\n\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    /// 一个只在本地假镜像上有的 whisper 条目（目录式安装，不验 GGUF 头）。
    fn entry(url: String, payload: &[u8]) -> ModelEntry {
        let mut entry = luna_model_catalog::lookup("whisper-small-q5_1-ggml")
            .unwrap()
            .clone();
        entry.id = "whisper-cli-test".to_owned();
        entry.weights.sources = vec![luna_model_catalog::Source::Url { url }];
        entry.weights.size_bytes = payload.len() as u64;
        entry.weights.sha256 = format!("{:x}", Sha256::digest(payload));
        entry
    }

    #[tokio::test]
    async fn an_interrupted_download_resumes_from_the_partial_file() {
        let payload = b"lunarca-cli-resume-payload".to_vec();
        let root = tempfile::tempdir().unwrap();
        // 上一次 Ctrl-C 留下的前 10 字节。
        let staging =
            luna_model_fetch::layout::install_staging_dir(root.path(), "whisper-cli-test");
        std::fs::create_dir_all(&staging).unwrap();
        std::fs::write(
            staging.join(luna_model_fetch::layout::INSTALL_PART_FILE),
            &payload[..10],
        )
        .unwrap();
        let total = payload.len();
        let (url, server) = serve_once(response(
            "206 Partial Content",
            &format!("Content-Range: bytes 10-{}/{total}\r\n", total - 1),
            &payload[10..],
        ));
        let spec = entry(url, &payload);
        install(root.path(), &spec, SourcePreference::Auto)
            .await
            .expect("续传装好");
        assert!(server.join().unwrap().contains("range: bytes=10-"));
        let weight = luna_model_fetch::layout::spec_weight_path(root.path(), &spec);
        assert_eq!(std::fs::read(weight).unwrap(), payload);
    }

    #[tokio::test]
    async fn a_checksum_mismatch_installs_nothing() {
        let payload = b"lunarca-cli-good-bytes".to_vec();
        let root = tempfile::tempdir().unwrap();
        let (url, server) = serve_once(response("200 OK", "", b"lunarca-cli-evil-bytes"));
        let spec = entry(url, &payload);
        let error = install(root.path(), &spec, SourcePreference::Auto)
            .await
            .expect_err("摘要不符必须失败");
        server.join().unwrap();
        assert!(error.starts_with("MODEL_CHECKSUM_FAILED"), "{error}");
        assert!(!luna_model_fetch::layout::spec_weight_path(root.path(), &spec).exists());
    }

    #[test]
    fn a_differently_versioned_install_is_never_replaced() {
        let root = tempfile::tempdir().unwrap();
        let spec = entry("http://127.0.0.1:9/never".to_owned(), b"catalog-bytes");
        assert!(
            would_replace(root.path(), &spec).is_none(),
            "没装：照常下载"
        );
        let manifest = |sha: &str| {
            let dir = root.path().join(&spec.id);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(
                dir.join(luna_model_fetch::layout::INSTALL_DIR_MANIFEST_FILE),
                format!(r#"{{"sha256":"{sha}"}}"#),
            )
            .unwrap();
        };
        manifest(&spec.weights.sha256);
        assert!(
            would_replace(root.path(), &spec).is_none(),
            "同一版：安装是幂等早退"
        );
        manifest("an-update-the-app-installed");
        assert!(
            would_replace(root.path(), &spec).is_some(),
            "不同版：不覆盖"
        );
    }

    #[test]
    fn whisper_is_unusable_when_neither_copy_of_the_bundled_model_exists() {
        let root = tempfile::tempdir().unwrap();
        let mut settings = luna_config::Settings::with_defaults();
        settings.set(
            "storage.models_root",
            root.path().to_string_lossy().into_owned(),
        );
        let mut device = Device::with_settings(None, settings);
        device.resources = root.path().join("no-resources");
        let whisper = |device: &Device| {
            provider_rows(device)
                .into_iter()
                .find(|row| row.id == luna_engine::WHISPER_PROVIDER_ID)
                .unwrap()
                .usable
        };
        assert!(!whisper(&device));
        let materialized = luna_model_fetch::layout::luna_managed_weight_path(
            root.path(),
            assignment::BUNDLED_WHISPER_ID,
        );
        std::fs::create_dir_all(materialized.parent().unwrap()).unwrap();
        std::fs::write(&materialized, b"w").unwrap();
        assert!(whisper(&device));
    }

    #[test]
    fn only_installed_models_with_the_slots_capability_are_assignable() {
        let root = tempfile::tempdir().unwrap();
        let records = || inventory(root.path(), Some(u32::MAX));
        let code = |slot: &str, id: &str| {
            let (_, _, capability) = assignment::slot_meta(slot).unwrap();
            assignable(&records(), slot, capability, id)
                .err()
                .map(|(code, _)| code)
        };
        assert_eq!(code("batch_asr", "no-such-model"), Some(EXIT_USAGE));
        assert_eq!(
            code("batch_asr", "whisper-small-q5_1-ggml"),
            Some(EXIT_UNREADABLE)
        );
        let small = luna_model_catalog::lookup("whisper-small-q5_1-ggml").unwrap();
        let weight = luna_model_fetch::layout::spec_weight_path(root.path(), small);
        std::fs::create_dir_all(weight.parent().unwrap()).unwrap();
        std::fs::write(&weight, b"w").unwrap();
        assert_eq!(code("batch_asr", "whisper-small-q5_1-ggml"), None);
        assert_eq!(
            code("default_llm", "whisper-small-q5_1-ggml"),
            Some(EXIT_USAGE)
        );
    }
}
