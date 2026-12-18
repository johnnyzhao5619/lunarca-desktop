//! 本机模型根的磁盘布局与「装了什么」（TDD-04 §2.3）：应用与 `luna` CLI 共用这一份——
//! 权重落在哪、暂存目录叫什么、装着的那份 sha256 是多少、引擎里能跑哪些模型。
//!
//! 一个模型「装没装」只看权重文件在不在最终路径上；路径由 [`spec_weight_path`] 一处生成，
//! 下载器、安装态探测、Provider 注册与 CLI 都问它。

use std::path::{Path, PathBuf};

use luna_model_catalog::assignment::{EngineModelKind, EngineModelRef};
use luna_model_catalog::{GgufRole, ModelEntry, Pooling};
use serde::{Deserialize, Serialize};

pub use luna_model_catalog::assignment::BUNDLED_WHISPER_ID;

/// 目录式安装的权重文件名（whisper 惯例：`<id>/weights.bin`）。
pub const LUNA_MANAGED_WEIGHT_FILE: &str = "weights.bin";
/// GGUF 条目（`llm` / `embed`，随包 llama-server）的权重文件名：`<id>/weights.gguf`。
pub const LUNA_MANAGED_GGUF_FILE: &str = "weights.gguf";

/// 安装暂存目录名前缀（`.` 开头 = 对目录扫描不可见）。
const INSTALL_STAGING_PREFIX: &str = ".";
/// 安装暂存目录名后缀。
const INSTALL_STAGING_SUFFIX: &str = ".download";
/// 暂存目录内的下载中转文件（断点续传的落点；`ArtifactFetcher` 的 `dest`）。
pub const INSTALL_PART_FILE: &str = "weights.bin.part";
/// 暂存目录内的归档提取产物（`archive_member` 那条腿）。
pub const INSTALL_EXTRACTED_FILE: &str = "weight.extracted";
/// 目录式安装的目录内 manifest 文件名（`weight_rel` 为 `None` 时随整目录一并改名落地）。
pub const INSTALL_DIR_MANIFEST_FILE: &str = "manifest.json";

/// 模型根：设置 `storage.models_root` 里搬移状态机写过的绝对目录优先（PRD-10-014）；空 / 非绝对
/// 一律回默认 `<应用数据目录>/models`，不猜。应用与 `luna` CLI 同一个答案。
#[must_use]
pub fn models_root(configured: Option<&str>, app_data_dir: Option<PathBuf>) -> PathBuf {
    if let Some(custom) = configured.map(PathBuf::from).filter(|p| p.is_absolute()) {
        return custom;
    }
    app_data_dir
        .map(|dir| dir.join("models"))
        .unwrap_or_else(|| std::env::temp_dir().join("luna-models"))
}

/// whisper 惯例的权重路径（`<root>/<id>/weights.bin`）。
#[must_use]
pub fn luna_managed_weight_path(root: &Path, model_id: &str) -> PathBuf {
    root.join(model_id).join(LUNA_MANAGED_WEIGHT_FILE)
}

/// 一条目录项的权重最终落盘绝对路径（`weight_rel` 优先，否则 whisper 惯例
/// `<id>/weights.bin`）。下载器、安装态探测、Provider 注册共用此单一来源。
#[must_use]
pub fn spec_weight_path(root: &Path, spec: &ModelEntry) -> PathBuf {
    match &spec.weight_rel {
        Some(rel) => root.join(rel),
        None => root.join(&spec.id).join(weight_file_name(spec)),
    }
}

/// 目录式安装的权重文件名：GGUF 条目 `weights.gguf`，其余沿 whisper 惯例 `weights.bin`。
#[must_use]
pub fn weight_file_name(spec: &ModelEntry) -> &'static str {
    if spec.gguf.is_some() {
        LUNA_MANAGED_GGUF_FILE
    } else {
        LUNA_MANAGED_WEIGHT_FILE
    }
}

/// 已装那份的 sha256（取自安装时写下的 manifest）；没有 manifest（随包物化、手动放置）为空。
#[must_use]
pub fn installed_sha256(root: &Path, spec: &ModelEntry) -> Option<String> {
    let manifest = if spec.weight_rel.is_some() {
        weight_manifest_path(&spec_weight_path(root, spec))
    } else {
        root.join(&spec.id).join(INSTALL_DIR_MANIFEST_FILE)
    };
    let value: serde_json::Value = serde_json::from_slice(&std::fs::read(manifest).ok()?).ok()?;
    value.get("sha256")?.as_str().map(str::to_owned)
}

/// 文件式安装的邻接 manifest 路径（`<weight>.manifest.json`；License 溯源，ADR-005）。
#[must_use]
pub fn weight_manifest_path(weight: &Path) -> PathBuf {
    let mut name = weight
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    name.push_str(".manifest.json");
    weight.with_file_name(name)
}

/// 一次安装的暂存目录绝对路径（`<root>/.<id>.download`）。
///
/// 名字由此单一来源生成而不是各处 `format!`：目录扫描要靠「`.` 开头」把它排除在模型
/// 列表之外（否则安装中途的半成品会作为一行「模型」出现在界面上），拼错一次就漏一次。
#[must_use]
pub fn install_staging_dir(root: &Path, model_id: &str) -> PathBuf {
    root.join(format!(
        "{INSTALL_STAGING_PREFIX}{model_id}{INSTALL_STAGING_SUFFIX}"
    ))
}

/// 暂存目录里 `.part` 的字节数（>0 才算断点）。
#[must_use]
pub fn partial_bytes(root: &Path, model_id: &str) -> Option<u64> {
    std::fs::metadata(install_staging_dir(root, model_id).join(INSTALL_PART_FILE))
        .ok()
        .map(|meta| meta.len())
        .filter(|len| *len > 0)
}

/// 装着、但目录里已撤下的条目：不再提供下载，仍要列得出、用得了、删得掉（PRD-13-035）。
pub fn installed_withdrawn(
    root: &Path,
    engine_build: Option<u32>,
) -> impl Iterator<Item = &'static ModelEntry> + '_ {
    luna_model_catalog::withdrawn()
        .into_iter()
        .filter(move |entry| {
            luna_model_catalog::visible(entry, engine_build)
                && spec_weight_path(root, entry).is_file()
        })
}

// ---- 导入的 GGUF 用户条目（ADR-144 ③）----

/// 导入条目 id 前缀。
pub const IMPORTED_PREFIX: &str = "gguf-";
/// manifest 里标明「这是导入的」的 kind 值。
pub const IMPORTED_KIND: &str = "imported";

/// 导入的来源。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportOrigin {
    /// 用户选的本地文件（只记文件名，不记完整路径——路径里常有用户名）。
    LocalFile {
        /// 原文件名。
        file_name: String,
    },
    /// Hugging Face 仓库里的一个文件（钉到提交）。
    HuggingFace {
        /// `owner/name`。
        repo: String,
        /// 提交号。
        revision: String,
        /// 仓库内文件。
        file: String,
    },
}

/// 导入模型的角色（由文件头推断）。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ImportedRole {
    /// 对话。
    Chat,
    /// 嵌入。
    Embed {
        /// 池化。
        pooling: Pooling,
        /// 编码器结构（BERT 类）。
        encoder: bool,
    },
}

/// 导入条目的 manifest（`<id>/manifest.json`）。
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportedManifest {
    /// 恒为 `imported`。
    pub kind: String,
    /// `gguf-<sha256 前 12 位>`。
    pub id: String,
    /// 展示名（文件头的 `general.name`，没有就取文件名）。
    pub name: String,
    /// 来源。
    pub origin: ImportOrigin,
    /// 权重 sha256。
    pub sha256: String,
    /// 权重字节数。
    pub size_bytes: u64,
    /// 架构（`general.architecture`）。
    pub architecture: String,
    /// 训练上下文。
    pub context_length: u64,
    /// 角色。
    pub role: ImportedRole,
    /// 许可（HF 仓库卡片里读到的；本地文件无从得知，为空）。
    pub license: Option<String>,
}

impl ImportedManifest {
    /// 给引擎编排用的目录运行参数（导入条目没有目录条目，按文件头推断）。
    #[must_use]
    pub fn gguf_role(&self) -> GgufRole {
        match self.role {
            // 导入的对话模型一律按「可能会思考」处理：`reasoning = off` 对不思考的模型无副作用，
            // 漏关则短请求预算全耗在思考上（P0-1）。
            ImportedRole::Chat => GgufRole::Chat { thinking: true },
            ImportedRole::Embed { pooling, encoder } => GgufRole::Embed { pooling, encoder },
        }
    }
}

/// 读一个导入条目的 manifest（不是导入条目返回 `None`）。
#[must_use]
pub fn read_imported_manifest(dir: &Path) -> Option<ImportedManifest> {
    let manifest: ImportedManifest =
        serde_json::from_slice(&std::fs::read(dir.join(INSTALL_DIR_MANIFEST_FILE)).ok()?).ok()?;
    (manifest.kind == IMPORTED_KIND && dir.join(LUNA_MANAGED_GGUF_FILE).is_file())
        .then_some(manifest)
}

/// 模型根下全部导入条目（按 id 排序）。
#[must_use]
pub fn imported(models_root: &Path) -> Vec<ImportedManifest> {
    let Ok(dirs) = std::fs::read_dir(models_root) else {
        return Vec::new();
    };
    let mut found: Vec<ImportedManifest> = dirs
        .flatten()
        .filter(|d| d.file_name().to_string_lossy().starts_with(IMPORTED_PREFIX))
        .filter_map(|d| read_imported_manifest(&d.path()))
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}

/// 导入条目的权重路径。
#[must_use]
pub fn imported_weights_path(models_root: &Path, id: &str) -> PathBuf {
    models_root.join(id).join(LUNA_MANAGED_GGUF_FILE)
}

// ---- 引擎里能跑的已装模型 ----

/// 一个可进引擎的已装模型：目录条目与导入条目（ADR-144 ③）都转成它。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineCandidate {
    /// 目录条目 / 导入条目 id。
    pub id: String,
    /// 展示名。
    pub name: String,
    /// 运行角色。
    pub role: GgufRole,
    /// 愿意给的最大上下文（目录条目取目录声明；导入条目取训练上下文与角色上限的较小者）。
    pub max_context: u32,
    /// 权重文件。
    pub path: PathBuf,
    /// 权重 sha256（manifest 里记的）。
    pub digest: Option<String>,
    /// 目录声明的专用翻译模型。
    pub translation_only: bool,
}

impl EngineCandidate {
    /// 目录条目 → 候选（非 GGUF 条目为 `None`）。
    #[must_use]
    pub fn from_entry(entry: &ModelEntry, path: PathBuf) -> Option<Self> {
        let gguf = entry.gguf.as_ref()?;
        Some(Self {
            id: entry.id.clone(),
            name: entry.name.clone(),
            role: gguf.role,
            max_context: gguf.max_context,
            path,
            digest: None,
            translation_only: gguf.translation_only,
        })
    }

    /// 导入条目 → 候选。
    #[must_use]
    pub fn from_imported(manifest: &ImportedManifest, path: PathBuf) -> Self {
        let role = manifest.gguf_role();
        let cap: u32 = match role {
            GgufRole::Chat { .. } => 16_384,
            GgufRole::Embed { .. } => 8192,
        };
        Self {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            role,
            max_context: u32::try_from(manifest.context_length)
                .unwrap_or(u32::MAX)
                .min(cap),
            path,
            digest: Some(manifest.sha256.clone()),
            translation_only: false,
        }
    }

    /// 给分配槽解析用的身份。
    #[must_use]
    pub fn model_ref(&self) -> EngineModelRef {
        EngineModelRef {
            id: self.id.clone(),
            kind: match self.role {
                GgufRole::Chat { .. } => EngineModelKind::Chat,
                GgufRole::Embed { .. } => EngineModelKind::Embed,
            },
            digest: self.digest.clone(),
            translation_only: self.translation_only,
            size_bytes: std::fs::metadata(&self.path).map_or(0, |m| m.len()),
        }
    }
}

/// 已装、可进引擎的模型：按**磁盘上实际装了什么**查——目录条目（模型根下每个带 `weights.gguf`
/// 的目录按 id 查目录）加导入条目。不从可下载列表出发，否则远程目录撤下一条时，已装的模型会从
/// 引擎里消失（ADR-145 ⑤）。按 id 排序，编排结论稳定。`engine_build` 为 `None`（本平台没有
/// 引擎包）时一个都没有。
#[must_use]
pub fn installed_engine_candidates(
    models_root: &Path,
    engine_build: Option<u32>,
) -> Vec<EngineCandidate> {
    let Ok(dirs) = std::fs::read_dir(models_root) else {
        return Vec::new();
    };
    let mut found: Vec<EngineCandidate> = dirs
        .flatten()
        .filter_map(|dir| {
            let id = dir.file_name().to_string_lossy().into_owned();
            let entry = luna_model_catalog::lookup_visible(&id, engine_build)
                .filter(|e| e.gguf.is_some())?;
            let path = spec_weight_path(models_root, entry);
            path.is_file()
                .then(|| EngineCandidate::from_entry(entry, path))
                .flatten()
                .map(|candidate| EngineCandidate {
                    digest: installed_sha256(models_root, entry),
                    ..candidate
                })
        })
        .collect();
    if engine_build.is_some() {
        found.extend(
            imported(models_root).iter().map(|m| {
                EngineCandidate::from_imported(m, imported_weights_path(models_root, &m.id))
            }),
        );
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found
}
