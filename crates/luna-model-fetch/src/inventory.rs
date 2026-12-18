//! 模型根里有什么（PRD-13-035、ADR-144 ③）：随包转写档 + 目录条目（含已撤下仍装着的）+ 根下散装的
//! whisper + 导入的 GGUF。应用的模型管理与 `luna model list` 同一份清单（PRD-08-002）。

use std::path::{Path, PathBuf};

use luna_model_catalog::assignment::{entry_capabilities, kind_capabilities, BUNDLED_WHISPER_ID};
use luna_model_catalog::ModelEntry;

use crate::layout::{
    installed_sha256, luna_managed_weight_path, spec_weight_path, LUNA_MANAGED_WEIGHT_FILE,
};

/// 随包转写档的文件名（`bundle.resources` 的源与落点共用这一个名字）。
pub const BUNDLED_WHISPER_FILE: &str = "ggml-tiny-q5_1.bin";

/// 随包转写档在应用资源目录里的相对路径（`tauri.conf.json` 的 `bundle.resources` 落点）。
pub const BUNDLED_WHISPER_RESOURCE_REL: &str = "models/ggml-tiny-q5_1.bin";

/// 随包转写档的目录条目（名称、许可、体积与恢复下载规格的唯一来源）。
///
/// # Panics
/// 随包目录里没有它——那是构建缺陷，目录测试会先红。
#[must_use]
pub fn bundled_tiny_spec() -> &'static ModelEntry {
    luna_model_catalog::lookup_visible(BUNDLED_WHISPER_ID, None)
        .expect("随包目录里必须有随包转写档")
}

/// 模型根里的全部模型：随包档在前，然后是本平台可见的目录条目与已撤下仍装着的，最后是散装与导入的。
#[must_use]
pub fn inventory(root: &Path, engine_build: Option<u32>) -> Vec<ModelRecord> {
    let mut records = vec![ModelRecord::bundled_whisper(root)];
    for spec in luna_model_catalog::downloadable(engine_build)
        .chain(crate::layout::installed_withdrawn(root, engine_build))
    {
        records.push(ModelRecord::remote(root, spec));
    }
    scan_downloaded(root, engine_build, &mut records);
    scan_imported(root, engine_build, &mut records);
    records
}

/// 模型根里的一条模型（目录条目 / 随包档 / 散装 whisper / 导入的 GGUF）。
#[derive(Debug, Clone)]
pub struct ModelRecord {
    pub id: String,
    pub name: String,
    /// 内部资产类别；只用于 LunaManaged 生命周期和 Provider 装配，绝不下发前端决策。
    pub asset_kind: String,
    pub declared_capabilities: Vec<String>,
    pub runtime_digest: Option<String>,
    pub quantization: Option<String>,
    pub managed_by: String,
    pub origin: String,
    pub license_label: String,
    pub bundled: bool,
    pub installed: bool,
    pub size_bytes: Option<f64>,
    pub est_on_disk_bytes: Option<f64>,
    pub install_path: Option<PathBuf>,
    /// 已装、且目录里这一条换了权重（sha256 与安装时记下的不同）时，新版本的下载体积。
    pub update_size_bytes: Option<f64>,
}

impl ModelRecord {
    /// 随包转写档（物化到模型根才算装着）。
    #[must_use]
    pub fn bundled_whisper(root: &Path) -> Self {
        let path = root.join(BUNDLED_WHISPER_ID);
        let installed = luna_managed_weight_path(root, BUNDLED_WHISPER_ID).is_file();
        // 名称 / 许可 / 体积全部取自目录条目：同一档模型写两遍名字，
        // 换档时必然只改到一处（这里此前写死 "Whisper Tiny"）。
        let spec = bundled_tiny_spec();
        Self {
            id: BUNDLED_WHISPER_ID.to_owned(),
            name: spec.name.clone(),
            asset_kind: "asr".to_owned(),
            declared_capabilities: vec!["transcribe".to_owned()],
            runtime_digest: None,
            quantization: quantization_from_catalog_id(BUNDLED_WHISPER_FILE).map(str::to_owned),
            managed_by: "LunaManaged".to_owned(),
            origin: "bundled".to_owned(),
            license_label: spec.license.label.clone(),
            bundled: true,
            installed,
            size_bytes: Some(spec.weights.size_bytes as f64),
            est_on_disk_bytes: Some(spec.est_on_disk_bytes as f64),
            install_path: installed.then_some(path),
            update_size_bytes: None,
        }
    }

    /// 一个目录条目（装没装按约定路径上的权重判）。
    #[must_use]
    pub fn remote(root: &Path, spec: &ModelEntry) -> Self {
        let weight = spec_weight_path(root, spec);
        let installed = weight.is_file();
        // 有更新 = 装着的那份 sha256（安装时记在 manifest 里）与目录当前这条不同（ADR-145 ④）。
        // 没有 manifest（随包物化、手动放置）不算——无从比较，也就不提示。
        let update_size_bytes = installed
            .then(|| installed_sha256(root, spec))
            .flatten()
            .filter(|sha| *sha != spec.weights.sha256)
            .map(|_| spec.weights.size_bytes as f64);
        // 目录式（whisper 惯例）install_path = 模型目录；文件式（`weight_rel` 约定路径，
        // 如 diarize/ 下两模型共目录）= 权重文件本身——删除只移除该文件与其 manifest，
        // 不影响同目录的其他模型。
        let path = if spec.weight_rel.is_some() {
            weight
        } else {
            root.join(&spec.id)
        };
        Self {
            id: spec.id.clone(),
            name: spec.name.clone(),
            asset_kind: spec.task.as_str().to_owned(),
            declared_capabilities: capabilities_for_spec(spec),
            runtime_digest: None,
            quantization: spec
                .gguf
                .as_ref()
                .map(|gguf| gguf.quant.clone())
                .or_else(|| quantization_from_catalog_id(&spec.id).map(str::to_owned)),
            managed_by: "LunaManaged".to_owned(),
            origin: if installed { "downloaded" } else { "remote" }.to_owned(),
            license_label: spec.license.label.clone(),
            bundled: false,
            installed,
            size_bytes: Some(spec.weights.size_bytes as f64),
            est_on_disk_bytes: Some(spec.est_on_disk_bytes as f64),
            install_path: installed.then_some(path),
            update_size_bytes,
        }
    }

    /// `bundled` / `installed` / `downloadable` / `unavailable`（即模型 DTO 的 `status`）。
    #[must_use]
    pub fn status(&self) -> &'static str {
        if self.bundled && !self.installed {
            if
            // 随包条目只有 whisper：可见性门不问引擎构建号。
            luna_model_catalog::lookup_visible(&self.id, None).is_some() {
                "downloadable"
            } else {
                "unavailable"
            }
        } else if self.bundled {
            "bundled"
        } else if self.installed || self.install_path.is_some() {
            "installed"
        } else {
            "downloadable"
        }
    }

    /// 转写模型的权重文件（不是转写模型、没装为 `None`）。
    #[must_use]
    pub fn weight_path(&self) -> Option<PathBuf> {
        if self.asset_kind != "asr" {
            return None;
        }
        self.install_path
            .as_ref()
            .map(|path| path.join(LUNA_MANAGED_WEIGHT_FILE))
            .filter(|path| path.is_file())
    }
}

/// 导入的 GGUF 用户条目（ADR-144 ③）：与目录并列，按 manifest 登记；GGUF 不可用的构建里不出现。
fn scan_imported(root: &Path, engine_build: Option<u32>, records: &mut Vec<ModelRecord>) {
    if engine_build.is_none() {
        return;
    }
    for manifest in crate::layout::imported(root) {
        if records.iter().any(|record| record.id == manifest.id) {
            continue;
        }
        let asset_kind = match manifest.role {
            crate::layout::ImportedRole::Chat => "llm",
            crate::layout::ImportedRole::Embed { .. } => "embed",
        };
        records.push(ModelRecord {
            id: manifest.id.clone(),
            name: manifest.name.clone(),
            asset_kind: asset_kind.to_owned(),
            declared_capabilities: capabilities_for_asset_kind(asset_kind),
            runtime_digest: None,
            quantization: None,
            managed_by: "LunaManaged".to_owned(),
            origin: "imported".to_owned(),
            license_label: manifest.license.clone().unwrap_or_default(),
            bundled: false,
            installed: true,
            size_bytes: Some(manifest.size_bytes as f64),
            est_on_disk_bytes: Some(manifest.size_bytes as f64),
            install_path: Some(root.join(&manifest.id)),
            update_size_bytes: None,
        });
    }
}

/// 扫描 root 下每个子目录为一条已下载的 LunaManaged 模型（whisper 权重等）。
fn scan_downloaded(root: &Path, engine_build: Option<u32>, records: &mut Vec<ModelRecord>) {
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.path().is_dir() {
            continue;
        }
        if !entry.path().join(LUNA_MANAGED_WEIGHT_FILE).is_file() {
            continue;
        }
        let id = entry.file_name().to_string_lossy().into_owned();
        if id.starts_with('.')
            || id == BUNDLED_WHISPER_ID
            || luna_model_catalog::lookup_visible(&id, engine_build).is_some()
            || records.iter().any(|record| record.id == id)
        {
            continue;
        }
        records.push(ModelRecord {
            name: id.clone(),
            id,
            asset_kind: "asr".to_owned(),
            declared_capabilities: vec!["transcribe".to_owned()],
            runtime_digest: None,
            quantization: None,
            managed_by: "LunaManaged".to_owned(),
            origin: "downloaded".to_owned(),
            license_label: "MIT".to_owned(),
            bundled: false,
            installed: true,
            size_bytes: None,
            est_on_disk_bytes: None,
            install_path: Some(entry.path()),
            update_size_bytes: None,
        });
    }
}

#[must_use]
pub fn quantization_from_catalog_id(id: &str) -> Option<&'static str> {
    // LunaManaged 目录是权威元数据，量化级别只从目录 id 中已定义的有限标记投影；
    // 不把文件格式后缀（如 `-ggml`）误当成量化名称，也不对外部模型做名称猜测。
    ["q5_0", "q5_1"]
        .into_iter()
        .find(|quantization| id.contains(quantization))
}

fn capabilities_for_asset_kind(asset_kind: &str) -> Vec<String> {
    to_owned_names(kind_capabilities(asset_kind))
}

fn capabilities_for_spec(spec: &ModelEntry) -> Vec<String> {
    to_owned_names(entry_capabilities(spec))
}

fn to_owned_names(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| (*name).to_owned()).collect()
}
