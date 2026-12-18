//! 模型安装编排（TDD-04 §2.3/§2.4）：取字节 → 校验 → 提取 → 落地。应用的模型面板与
//! `luna model download` 走这同一条（PRD-08-002）。
//!
//! 「取字节到本地文件」是 [`ArtifactFetcher`] 接缝（TDD-14 §3.2 ②）：本 crate 给直连实现
//! [`DirectArtifactFetcher`]（按目录来源顺序、断点续传、sha256 终验）；应用另有云感知的实现
//! （制品面镜像优先、回落直连），按同一契约注入。临时目录布局、归档提取、manifest 落盘与
//! 最终改名都在 [`install_luna_managed_model`]。

use std::path::{Path, PathBuf};

use luna_model_catalog::{Gguf, ModelEntry, SourcePreference};

use crate::layout;

/// 一次工件下载请求。
pub struct ArtifactRequest<'a> {
    /// 按顺序尝试的下载地址（目录条目的来源，ADR-144 ①）；至少一个。
    pub urls: &'a [String],
    /// 本地落点（`.part` 暂存文件）：已存在的部分字节按实现的断点语义续传；
    /// 成功返回时该文件字节完整且已通过 sha256 终验。
    pub dest: &'a Path,
    /// 期望字节数（直连实现据此判定续传起点与完整性）。
    pub expected_size_bytes: u64,
    /// 期望 sha256（小写十六进制）。本地终验以此为准——镜像 URL 可换、工件身份不变
    /// （TDD-14 §3.1 制品面不变量）。
    pub expected_sha256: &'a str,
}

/// 下载进度回调：参数 = 累计已下载字节（续传时含既有起点）。调用节奏与既有直连路径
/// 一致：开始时一次 + 每个 chunk 一次；事件构造/节流归调用侧。
pub type ArtifactProgress<'a> = dyn Fn(u64) + Send + Sync + 'a;

/// 「取字节到本地文件」抽象（TDD-14 §3.2 ②）。
#[async_trait::async_trait]
pub trait ArtifactFetcher: Send + Sync {
    /// 把 `request.urls` 指向的字节取到 `request.dest`，完成大小与 sha256 终验。
    ///
    /// # Errors
    /// 网络失败 / IO 失败 / 大小不符 / 摘要不符时返回稳定错误码字符串
    /// （`MODEL_DOWNLOAD_FAILED` / `MODEL_INSTALL_FAILED` / `MODEL_CHECKSUM_FAILED`），
    /// 与既有直连路径完全一致。
    async fn fetch(
        &self,
        request: ArtifactRequest<'_>,
        on_progress: &ArtifactProgress<'_>,
    ) -> Result<(), String>;
}

/// 直连实现（OSS 默认）：按目录来源顺序取（`luna-model-fetch`：断点续传、流式 sha256、
/// 跳转白名单、限流退避），错误码与此前一致。
pub struct DirectArtifactFetcher;

/// `luna-model-fetch` 的失败分类 → 模型安装的稳定错误码（前端据此出文案）。
pub fn fetch_error_code(error: crate::FetchError) -> String {
    use crate::FetchError;
    match error {
        FetchError::Download { detail } => format!("MODEL_DOWNLOAD_FAILED: {detail}"),
        FetchError::Install { detail } => format!("MODEL_INSTALL_FAILED: {detail}"),
        FetchError::SizeMismatch { expected, actual } => {
            format!("MODEL_CHECKSUM_FAILED: 下载大小不匹配，期望 {expected}，实际 {actual}")
        }
        FetchError::ChecksumMismatch => "MODEL_CHECKSUM_FAILED: sha256 校验失败".to_owned(),
    }
}

#[async_trait::async_trait]
impl ArtifactFetcher for DirectArtifactFetcher {
    async fn fetch(
        &self,
        request: ArtifactRequest<'_>,
        on_progress: &ArtifactProgress<'_>,
    ) -> Result<(), String> {
        let client = crate::catalog_client().map_err(|e| format!("MODEL_DOWNLOAD_FAILED: {e}"))?;
        crate::download(
            &client,
            request.urls,
            request.dest,
            request.expected_size_bytes,
            request.expected_sha256,
            on_progress,
        )
        .await
        .map_err(fetch_error_code)
    }
}

/// 安装编排逐阶段如实上报的进度事实（类型化事件，不是裸 `Fn(u64)`）。
///
/// **为什么是类型化事件**：编排真正经历的是「取字节 → 解压 → 落地 → 完成」四段，
/// 只有第一段有字节数。此前这条接缝是 `&tauri::AppHandle` + 一个字节回调，于是
/// **编排能说的只剩「下载了多少」**——解压一个 tar.bz2、把 1.6 GB 权重改名落地这些
/// 真实发生且可能很慢的阶段，在接缝上根本没有词可以表达，测试也就无从断言编排到底
/// 走了哪条腿。类型化之后，「走了归档腿还是直下腿」「终态恰好一次」都成为可断言的事实。
///
/// 事件里**不带 model_id**：一次安装 = 一个 sink = 一个模型，把同一个常量塞进每个变体
/// 只是把同一个事实重复四遍；模型身份由 sink 在构造时绑定（见 `TauriInstallProgressSink`）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModelInstallProgress {
    /// 幂等早退没有发生，确实要装：开始取字节。
    Started { total_bytes: u64 },
    /// 取字节中。`received_bytes` = 累计已下载（续传时含既有起点）。
    Downloading {
        received_bytes: u64,
        total_bytes: u64,
    },
    /// 归档提取中（仅 `archive_member` 那条腿会经过）。
    Extracting,
    /// 落地中：写 manifest、改名到最终路径。
    Finalizing,
    /// 安装完成（终态，一次安装恰好一次）。
    Installed { total_bytes: u64 },
}

/// 安装进度出口。
///
/// 生产实现把阶段翻译成既有的 `model://download-progress` 事件；测试实现只把阶段记进
/// 一个 `Vec`，于是**整条安装编排不需要 Tauri app 也能跑**——那正是本接缝存在的理由。
pub trait ModelInstallProgressSink: Send + Sync {
    /// 上报一个阶段。实现必须是非阻塞的：编排在下载热路径上逐 chunk 调用它。
    fn report(&self, progress: ModelInstallProgress);
}

/// 从 tar.bz2 归档提取单个成员到 `dest`（细分-分割模型官方发布物为归档，TDD-04 §2）。
///
/// 阻塞 IO/CPU：调用方须在阻塞线程（`spawn_blocking`）执行。
///
/// # Errors
/// 归档不可读/成员缺失/写出失败 → `MODEL_INSTALL_FAILED`。
pub fn extract_tar_bz2_member(archive: &Path, member: &str, dest: &Path) -> Result<(), String> {
    let install_err = |detail: String| format!("MODEL_INSTALL_FAILED: 归档提取失败：{detail}");
    let file = std::fs::File::open(archive).map_err(|e| install_err(e.to_string()))?;
    let mut tar = tar::Archive::new(bzip2::read::BzDecoder::new(file));
    let entries = tar.entries().map_err(|e| install_err(e.to_string()))?;
    for entry in entries {
        let mut entry = entry.map_err(|e| install_err(e.to_string()))?;
        let matched = entry
            .path()
            .map(|p| p == Path::new(member))
            .unwrap_or(false);
        if !matched {
            continue;
        }
        let mut out = std::fs::File::create(dest).map_err(|e| install_err(e.to_string()))?;
        std::io::copy(&mut entry, &mut out).map_err(|e| install_err(e.to_string()))?;
        return Ok(());
    }
    Err(install_err(format!("归档缺少成员 {member}")))
}

/// 安装前核对 GGUF 文件头与目录声明（ADR-144 ③；判据唯一定义在
/// [`luna_model_catalog::gguf::check_entry`]，服务端冻结前跑同一份）。
/// 不过就不落位：「安装损坏」好过「已安装却跑不起来」。
pub fn check_gguf_header(path: &std::path::Path, gguf: &Gguf) -> Result<(), String> {
    use luna_model_catalog::gguf;
    let file = std::fs::File::open(path).map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
    let header = gguf::read_header(&mut std::io::BufReader::new(file))
        .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
    gguf::check_entry(&header, gguf)
        .map_err(|why| format!("MODEL_INSTALL_FAILED: GGUF 文件头与目录不符：{why}"))
}

/// LunaManaged 模型的安装编排（TDD-04 §2.3/§2.4）：下载 → 校验 → 提取 → 落地。
///
/// 进度经 [`ModelInstallProgressSink`] 注入而**不收 `&AppHandle`**：
/// app 在这条编排里唯一的用途就是发进度，收着它等于让整段编排只能在跑起来的 Tauri
/// app 里被验证——于是这段最容易留下半成品、最难重来的代码此前零测试覆盖。
pub async fn install_luna_managed_model(
    root: PathBuf,
    spec: &ModelEntry,
    progress: &dyn ModelInstallProgressSink,
    fetcher: &dyn ArtifactFetcher,
    preference: SourcePreference,
) -> Result<(), String> {
    use ModelInstallProgress as Stage;

    let final_dir = root.join(&spec.id);
    let weight_final = layout::spec_weight_path(&root, spec);
    // 更新 = 已装那份的 sha256（manifest 里记的）与目录当前这条不同（ADR-145 ④）。
    let is_update = weight_final.is_file()
        && layout::installed_sha256(&root, spec).is_some_and(|sha| sha != spec.weights.sha256);
    if weight_final.is_file() && !is_update {
        // 幂等早退：权重已在最终路径上，什么都不做也什么都不报（重复点安装不该重下一遍）。
        return Ok(());
    }
    std::fs::create_dir_all(&root).map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
    let tmp_dir = layout::install_staging_dir(&root, &spec.id);
    tokio::fs::create_dir_all(&tmp_dir)
        .await
        .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
    let part_path = tmp_dir.join(layout::INSTALL_PART_FILE);
    let weights_path = tmp_dir.join(layout::weight_file_name(spec));

    progress.report(Stage::Started {
        total_bytes: spec.weights.size_bytes,
    });

    // 「取字节到 part 文件 + sha256 终验」经 ArtifactFetcher 接缝（TDD-14 §3.2 ②）：
    // OSS 默认直连实现的断点/覆盖语义与错误分类零变化；进度节奏 = 回调节奏 = 既有节奏
    // （开始一次 + 每 chunk 一次）。
    let on_progress = |received_bytes: u64| {
        progress.report(Stage::Downloading {
            received_bytes,
            total_bytes: spec.weights.size_bytes,
        });
    };
    if let Err(err) = fetcher
        .fetch(
            ArtifactRequest {
                urls: &spec.weights.urls_preferring(preference),
                dest: &part_path,
                expected_size_bytes: spec.weights.size_bytes,
                expected_sha256: &spec.weights.sha256,
            },
            &on_progress,
        )
        .await
    {
        // 下载段的残留由 fetcher 定夺，本层只收拾**空**暂存目录（`remove_dir` 非递归）：
        // 大小/摘要不符时 fetcher 已删掉 `.part`，目录随即为空 → 这里删得掉，root 下零残留；
        // 网络中断时 fetcher 刻意留下部分字节，目录非空 → `remove_dir` 失败，那些字节得以保住。
        // 一行同时防住两个相反的错：「校验失败留下一个空壳目录」与
        // 「一次断网就把已下载的 1.6 GB 全丢掉、下次从头再来」。
        let _ = tokio::fs::remove_dir(&tmp_dir).await;
        return Err(err);
    }

    let staged: Result<(), String> = async {
        // 归档发布物（细分-分割模型 tar.bz2）：校验后提取成员为权重；直下发布物：part 即权重。
        let staged_weight = if let Some(member) = &spec.weights.archive_member {
            progress.report(Stage::Extracting);
            let extracted = tmp_dir.join(layout::INSTALL_EXTRACTED_FILE);
            let archive = part_path.clone();
            let member = member.to_owned();
            let out = extracted.clone();
            tokio::task::spawn_blocking(move || extract_tar_bz2_member(&archive, &member, &out))
                .await
                .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))??;
            let _ = tokio::fs::remove_file(&part_path).await;
            extracted
        } else {
            tokio::fs::rename(&part_path, &weights_path)
                .await
                .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
            weights_path.clone()
        };

        progress.report(Stage::Finalizing);
        if let Some(gguf) = &spec.gguf {
            let path = staged_weight.clone();
            let gguf = gguf.clone();
            tokio::task::spawn_blocking(move || check_gguf_header(&path, &gguf))
                .await
                .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))??;
        }
        let manifest = serde_json::json!({
            "id": spec.id,
            "name": spec.name,
            "source_url": spec.weights.primary_url(),
            "sha256": spec.weights.sha256,
            "license": spec.license.label,
            "license_upstream": spec.license.upstream,
            "quantized_by": spec.license.quantized_by,
            "size_bytes": spec.weights.size_bytes,
        });
        let manifest_bytes = serde_json::to_vec_pretty(&manifest)
            .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
        if spec.weight_rel.is_some() {
            // 文件式安装（约定路径，如 diarize/）：权重直落最终路径 + 邻接 manifest 边车，
            // 同目录可容纳多个模型（删除互不影响）；临时目录整体清理。
            if let Some(parent) = weight_final.parent() {
                tokio::fs::create_dir_all(parent)
                    .await
                    .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
            }
            let sidecar = layout::weight_manifest_path(&weight_final);
            if is_update {
                // 更新：新边车先落临时名，权重原子覆盖成功后才改名——中途失败时旧权重与
                // 旧边车仍是一对，不会出现「边车说新版、权重还是旧版」于是再也提示不出更新。
                let sidecar_tmp = sidecar.with_extension("json.updating");
                tokio::fs::write(&sidecar_tmp, &manifest_bytes)
                    .await
                    .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
                if let Err(e) = tokio::fs::rename(&staged_weight, &weight_final).await {
                    let _ = tokio::fs::remove_file(&sidecar_tmp).await;
                    return Err(format!("MODEL_INSTALL_FAILED: {e}"));
                }
                tokio::fs::rename(&sidecar_tmp, &sidecar)
                    .await
                    .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
                let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
                return Ok(());
            }
            tokio::fs::write(&sidecar, &manifest_bytes)
                .await
                .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
            if let Err(e) = tokio::fs::rename(&staged_weight, &weight_final).await {
                // 边车先写、权重后落地；改名失败就留下一个「有 License 溯源、没有模型」的
                // 孤儿文件——而删除路径（§2.3）按权重是否存在去找伴生件，孤儿边车再没人清。
                let _ = tokio::fs::remove_file(&sidecar).await;
                return Err(format!("MODEL_INSTALL_FAILED: {e}"));
            }
            let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        } else {
            tokio::fs::write(
                tmp_dir.join(layout::INSTALL_DIR_MANIFEST_FILE),
                &manifest_bytes,
            )
            .await
            .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
            if is_update {
                // 更新：旧目录先挪开、新目录就位后再删旧的；就位失败就挪回——任何一刻
                // 最终路径上要么是完整的旧版、要么是完整的新版。
                let replaced = root.join(format!(".{}.replaced", spec.id));
                let _ = tokio::fs::remove_dir_all(&replaced).await;
                tokio::fs::rename(&final_dir, &replaced)
                    .await
                    .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
                if let Err(e) = tokio::fs::rename(&tmp_dir, &final_dir).await {
                    let _ = tokio::fs::rename(&replaced, &final_dir).await;
                    return Err(format!("MODEL_INSTALL_FAILED: {e}"));
                }
                let _ = tokio::fs::remove_dir_all(&replaced).await;
            } else {
                tokio::fs::rename(&tmp_dir, &final_dir)
                    .await
                    .map_err(|e| format!("MODEL_INSTALL_FAILED: {e}"))?;
            }
        }
        Ok(())
    }
    .await;
    if let Err(err) = staged {
        // 走到这里 sha256 **已经过了**，字节却依然不可用（归档损坏 / 缺成员 / 落地失败）：
        // 续传救不了它——下次安装会看到一个「大小正好、摘要正确」的 `.part` 而直接重放同一个
        // 失败，用户于是永远装不上，且没有任何迹象指向「上次的残骸」。这堆字节必须整包丢弃。
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        return Err(err);
    }
    progress.report(Stage::Installed {
        total_bytes: spec.weights.size_bytes,
    });
    Ok(())
}
