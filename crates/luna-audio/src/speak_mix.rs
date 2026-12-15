//! 录音本人轨的外部混入接缝（TDD-18 §6.5、TDD-02 §3.2 软静音新语义）：混入段、混入后的批与掩码、
//! 混入源的接收端。混入器本身（对齐窗口内的延迟线与限幅）在 `speak_mixer`（功能 `voice-clone`，
//! ADR-182）；没有混入器时管线照常交出未混入的批。
//!
//! 时间轴以本管线的 16 kHz 输出样本序号计；`Instant` → 序号的换算属于编排层（它持有采集时钟）。

use std::sync::mpsc::Receiver;

/// 对齐窗口（毫秒）。
///
/// > 假设：取 200 ms（理由：与播放环形缓冲容量同一上限，TDD-02 §3.8——设备渲染过的前缀最晚在
/// > 环里那段播完时确定；麦克风到消费线程的路径另有十余毫秒，窗口覆盖两者。以真机录音对齐核验）。
pub const ALIGN_WINDOW_MS: u32 = 200;

/// 一段待混入的克隆声（已重采样到 16 kHz 单声道）。
#[derive(Clone, Debug, PartialEq)]
pub struct MixSegment {
    /// 在本管线 16 kHz 输出时间轴上的起点（样本序号）。
    pub start: u64,
    /// 样本。
    pub samples: Vec<f32>,
}

/// 混入器交出的一批样本与逐样本掩码。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct MixedBatch {
    /// 样本（已混入、已限幅）。
    pub samples: Vec<f32>,
    /// 该样本进入管线时麦克风是否静音。
    pub muted: Vec<bool>,
    /// 该样本是否混入了克隆声。
    pub mixed: Vec<bool>,
}

/// 混入源的接收端，可随采集配置克隆传递、只被取走一次（采集配置要 `Clone`，`Receiver` 不能）。
/// 录音每个段建立时新建一对：发送端留在录音控制器，接收端随配置进管线（TDD-18 §6.5）。
#[derive(Clone)]
pub struct SpeakMixInlet(std::sync::Arc<std::sync::Mutex<Option<Receiver<MixSegment>>>>);

impl std::fmt::Debug for SpeakMixInlet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SpeakMixInlet(..)")
    }
}

impl SpeakMixInlet {
    /// 新建一对（发送端，接收端）。
    #[must_use]
    pub fn channel() -> (std::sync::mpsc::Sender<MixSegment>, Self) {
        let (tx, rx) = std::sync::mpsc::channel();
        (
            tx,
            Self(std::sync::Arc::new(std::sync::Mutex::new(Some(rx)))),
        )
    }

    /// 取走接收端（第二次起为 `None`：一个段只挂接一次）。
    #[must_use]
    pub fn take(&self) -> Option<Receiver<MixSegment>> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take()
    }
}
