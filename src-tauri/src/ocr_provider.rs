//! 进程内 OCR Provider（`vision-ocr`，macOS Vision framework）。
//! 事实源：ADR-001（一切 AI 动作走单一主干）、PRD-01-007 截屏翻译。
//!
//! OCR 是继 ASR/LLM 之后第三类 AI 能力，同实现 [`AIProvider`] 接入 `JobQueue`：截屏翻译与
//! PDF 扫描页（ADR-164 ⑬）经 `JobKind::Ocr` 提交、按 `Capability::Ocr` 路由到本 Provider，与 whisper / 随包引擎等价治理
//! （用量记账 / 取消传播 / 路由）。Vision 同步识别为 CPU 密集阻塞调用 → 专用阻塞线程
//! （ADR-010 纪律：绝不占用 tokio async executor）；结果经 oneshot 桥回异步 `execute` 流。
//!
//! **平台边界**：本 Provider 仅 macOS 注册；其它平台不注册 OCR Provider → OCR Job 按能力
//! 路由失败（诚实的「该平台暂无 OCR」，而非静默兜底），为 Windows OCR / 本地 PaddleOCR /
//! 云 OCR API 留出唯一插槽（架构评估缺口 A 收口）。

use async_trait::async_trait;
use luna_core::{
    AIProvider, CancelToken, Capability, CapabilitySet, ImageRef, Job, JobError, JobEvent,
    JobEventStream, JobKind, JobResult, ProviderDescriptor, ProviderHealth, ProviderId,
    ProviderLocation, ResultPayload, Timestamp, Timings, Usage, UsageEstimate,
};

/// `vision-ocr` 稳定 Provider id。
pub const PROVIDER_ID: &str = "vision-ocr";

/// macOS Vision OCR Provider（Device 级；无模型权重、无预热，随系统框架可用）。
pub struct VisionOcrProvider;

#[async_trait]
impl AIProvider for VisionOcrProvider {
    fn id(&self) -> ProviderId {
        ProviderId::from(PROVIDER_ID)
    }

    fn descriptor(&self) -> ProviderDescriptor {
        ProviderDescriptor {
            id: self.id(),
            display_name: "macOS Vision OCR".into(),
            location: ProviderLocation::Device,
            model: None,
            license_summary: Some("Apple Vision（系统框架，随 OS）".into()),
        }
    }

    fn capabilities(&self) -> CapabilitySet {
        let mut capabilities = std::collections::BTreeSet::new();
        capabilities.insert(Capability::Ocr);
        CapabilitySet {
            capabilities,
            streaming: false,
            location: ProviderLocation::Device,
            explicit_only: false,
        }
    }

    async fn health(&self) -> ProviderHealth {
        ProviderHealth::ready()
    }

    async fn execute(&self, job: Job, cancel: CancelToken) -> JobEventStream {
        Box::pin(async_stream::stream! {
            yield JobEvent::Started;

            let JobKind::Ocr { image } = job.kind else {
                yield JobEvent::Failed(JobError::InvalidInput("非 OCR Job".into()));
                return;
            };

            if cancel.is_cancelled() {
                yield JobEvent::Cancelled;
                return;
            }

            // Vision 识别 CPU 密集阻塞 → 专用阻塞线程（ADR-010）；oneshot 桥回异步流。
            let (tx, rx) = tokio::sync::oneshot::channel();
            let spawn = std::thread::Builder::new()
                .name("luna-vision-ocr".into())
                .spawn(move || {
                    use crate::platform::macos::ocr;
                    let _ = tx.send(match image {
                        ImageRef::Path(path) => ocr::recognize_text_at_path(&path),
                        ImageRef::PdfPage { path, page } => ocr::recognize_pdf_page(&path, page),
                    });
                });
            if spawn.is_err() {
                yield JobEvent::Failed(JobError::ResourceExhausted {
                    detail: "无法启动 OCR 线程".into(),
                });
                return;
            }

            let outcome = tokio::select! {
                outcome = rx => outcome,
                () = cancelled(&cancel) => {
                    yield JobEvent::Cancelled;
                    return;
                }
            };
            match outcome {
                Ok(Ok(text)) => yield JobEvent::Finished(JobResult {
                    job_id: job.id,
                    provider_id: ProviderId::from(PROVIDER_ID),
                    model_id: None,
                    payload: ResultPayload::Text(text),
                    usage: Usage::default(),
                    timings: Timings::default(),
                    output_truncated: None,
                    finished_at: Timestamp::ZERO,
                }),
                Ok(Err(e)) => yield JobEvent::Failed(JobError::InvalidInput(e)),
                Err(_) => yield JobEvent::Failed(JobError::ResourceExhausted {
                    detail: "OCR 线程异常退出".into(),
                }),
            }
        })
    }

    fn estimate(&self, _job: &Job) -> Option<UsageEstimate> {
        None
    }
}

/// 等到有人取消。头一次识别要先加载系统模型（十几秒），不能让「取消」等它；识别线程自己跑完，
/// 结果丢掉。
async fn cancelled(cancel: &CancelToken) {
    while !cancel.is_cancelled() {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 正在认的时候取消：马上收到「已取消」，不等这一张认完。
    #[tokio::test]
    async fn cancelling_does_not_wait_for_the_recognition_in_flight() {
        use futures::StreamExt as _;
        let cancel = CancelToken::new();
        // 读这条管道会一直等着对面来写：等于一次永远认不完的识别。
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("永远读不完.pdf");
        assert!(std::process::Command::new("mkfifo")
            .arg(&path)
            .status()
            .unwrap()
            .success());
        let job = Job::new(
            JobKind::Ocr {
                image: ImageRef::PdfPage { path, page: 1 },
            },
            luna_core::JobOrigin::Batch,
        );
        let mut events = VisionOcrProvider.execute(job, cancel.clone()).await;
        assert!(matches!(events.next().await, Some(JobEvent::Started)));
        let stop = async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            cancel.cancel();
        };
        let (event, ()) = tokio::time::timeout(std::time::Duration::from_secs(5), async {
            tokio::join!(events.next(), stop)
        })
        .await
        .expect("取消之后还在等");
        assert!(matches!(event, Some(JobEvent::Cancelled)));
    }

    /// 契约锁定：Provider 宣告 `Capability::Ocr` 且 id 稳定——Router 按能力匹配（ADR-001）依赖此。
    #[test]
    fn advertises_ocr_capability_on_device() {
        let p = VisionOcrProvider;
        assert_eq!(p.id().as_str(), PROVIDER_ID);
        let caps = p.capabilities();
        assert!(caps.capabilities.contains(&Capability::Ocr));
        assert!(!caps.streaming);
        assert_eq!(caps.location, ProviderLocation::Device);
        // OCR 为设备内处理，绝不外发（隐私边界）。
        assert!(!p.descriptor().location.is_external());
    }
}
