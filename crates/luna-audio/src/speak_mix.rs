//! 克隆声混入录音本人轨（TDD-18 §6.5、TDD-02 §3.2 软静音新语义）。
//!
//! 实际播出的 Speak 前缀按录音的有效时间轴混入本人轨，同一句只留一份。混入点在回声消除与
//! 静音置零之后、写盘与 VAD 之前；本模块只做这一段的纯逻辑：
//!
//! - **对齐窗口**：播放前缀要等设备真的渲染过才知道（取消会截断），而消费线程处理麦克风样本时
//!   这段前缀可能还在路上。故混入器把输出整体延后一个有界窗口 [`ALIGN_WINDOW_MS`]，窗口内到达的
//!   前缀照常混入，晚于窗口的部分不回补（已经写盘、送进 VAD 的样本不改）。
//! - **限幅**：数字相加后硬限在 ±[`MIX_CEILING`]，不让本人声与克隆声叠出削波。
//! - **逐样本掩码**：交出每个样本「此刻是否静音」「是否混入了克隆声」，管线据此让 VAD 在静音期间
//!   只对混入段评分（噪声底与游程计数照旧冻结）。
//!
//! 时间轴以本管线的 16 kHz 输出样本序号计；`Instant` → 序号的换算属于编排层（它持有采集时钟）。

use std::collections::VecDeque;
use std::sync::mpsc::Receiver;

use crate::TARGET_SAMPLE_RATE;

/// 对齐窗口（毫秒）。
///
/// > 假设：取 200 ms（理由：与播放环形缓冲容量同一上限，TDD-02 §3.8——设备渲染过的前缀最晚在
/// > 环里那段播完时确定；麦克风到消费线程的路径另有十余毫秒，窗口覆盖两者。以真机录音对齐核验）。
pub const ALIGN_WINDOW_MS: u32 = 200;

/// 混入后的限幅上限。
pub const MIX_CEILING: f32 = 0.999;

fn window_samples() -> usize {
    (TARGET_SAMPLE_RATE as usize) * (ALIGN_WINDOW_MS as usize) / 1000
}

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

/// 混入器（每个录音段一个；段建立时挂接混入源）。
pub struct SpeakMixer {
    source: Receiver<MixSegment>,
    pending: VecDeque<MixSegment>,
    /// 延迟线：尚未交出的样本与其静音标记。
    delay: VecDeque<(f32, bool)>,
    /// 下一个交出样本的序号。
    released: u64,
    /// 晚于窗口、未能混入而被丢弃的克隆声样本数（诊断）。
    late_dropped: u64,
}

impl SpeakMixer {
    /// 从混入源构造；`start` 是本段第一个样本在时间轴上的序号。
    #[must_use]
    pub fn new(source: Receiver<MixSegment>, start: u64) -> Self {
        Self {
            source,
            pending: VecDeque::new(),
            delay: VecDeque::new(),
            released: start,
            late_dropped: 0,
        }
    }

    /// 晚于对齐窗口而被丢弃的克隆声样本数。
    #[must_use]
    pub fn late_dropped(&self) -> u64 {
        self.late_dropped
    }

    /// 喂一批（回声消除与静音置零之后的）样本，交出延迟窗口之外的那部分。
    /// `muted` 与 `samples` 逐样本对齐（静音翻转点随样本延迟传下来，TDD-18 §6.5）。
    pub fn process(&mut self, samples: &[f32], muted: &[bool]) -> MixedBatch {
        debug_assert_eq!(samples.len(), muted.len());
        self.delay
            .extend(samples.iter().copied().zip(muted.iter().copied()));
        let ready = self.delay.len().saturating_sub(window_samples());
        self.release(ready)
    }

    /// 收尾：交出延迟线里的全部样本。
    pub fn drain(&mut self) -> MixedBatch {
        let all = self.delay.len();
        self.release(all)
    }

    fn release(&mut self, count: usize) -> MixedBatch {
        while let Ok(segment) = self.source.try_recv() {
            self.pending.push_back(segment);
        }
        let start = self.released;
        let mut batch = MixedBatch {
            samples: Vec::with_capacity(count),
            muted: Vec::with_capacity(count),
            mixed: vec![false; count],
        };
        for (sample, muted) in self.delay.drain(..count) {
            batch.samples.push(sample);
            batch.muted.push(muted);
        }
        let end = start + count as u64;
        let mut keep = VecDeque::with_capacity(self.pending.len());
        while let Some(segment) = self.pending.pop_front() {
            let seg_end = segment.start + segment.samples.len() as u64;
            // 早于本批起点的部分已经交出（写盘、送进 VAD），不回补。
            if segment.start < start {
                self.late_dropped +=
                    (start.min(seg_end) - segment.start).min(segment.samples.len() as u64);
            }
            let from = segment.start.max(start);
            let to = seg_end.min(end);
            for at in from..to {
                let src = usize::try_from(at - segment.start).unwrap_or(usize::MAX);
                let dst = usize::try_from(at - start).unwrap_or(usize::MAX);
                let mixed = batch.samples[dst] + segment.samples[src];
                batch.samples[dst] = mixed.clamp(-MIX_CEILING, MIX_CEILING);
                batch.mixed[dst] = true;
            }
            // 还有落在本批之后的部分：截掉已处理的前缀，留待下一批。
            if seg_end > end {
                let consumed = usize::try_from(end.saturating_sub(segment.start)).unwrap_or(0);
                let rest = segment.samples[consumed.min(segment.samples.len())..].to_vec();
                keep.push_back(MixSegment {
                    start: segment.start.max(end),
                    samples: rest,
                });
            }
        }
        self.pending = keep;
        self.released = end;
        batch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mixer() -> (std::sync::mpsc::Sender<MixSegment>, SpeakMixer) {
        let (tx, rx) = std::sync::mpsc::channel();
        (tx, SpeakMixer::new(rx, 0))
    }

    #[test]
    fn an_inlet_is_taken_once_and_its_clones_share_the_same_receiver() {
        let (tx, inlet) = SpeakMixInlet::channel();
        let clone = inlet.clone();
        let rx = inlet.take().expect("第一次取得到");
        assert!(clone.take().is_none(), "同一段只挂接一次");
        tx.send(MixSegment {
            start: 0,
            samples: vec![0.1],
        })
        .unwrap();
        assert_eq!(rx.try_recv().unwrap().samples, vec![0.1]);
    }

    #[test]
    fn output_is_delayed_by_exactly_the_alignment_window_and_drain_releases_the_rest() {
        let (_tx, mut mixer) = mixer();
        let w = window_samples();
        assert_eq!(w, 3_200, "16 kHz × 200 ms");
        let out = mixer.process(&vec![0.1; w + 100], &vec![false; w + 100]);
        assert_eq!(out.samples.len(), 100);
        let out = mixer.drain();
        assert_eq!(out.samples.len(), w);
    }

    #[test]
    fn a_prefix_arriving_within_the_window_is_mixed_at_its_timeline_position() {
        let (tx, mut mixer) = mixer();
        let w = window_samples();
        // 先喂 1000 个样本（全部还在窗口里）。
        assert!(mixer
            .process(&vec![0.0; 1_000], &vec![true; 1_000])
            .samples
            .is_empty());
        // 这段前缀落在 [500, 700)：此刻它们还没交出，仍可混入。
        tx.send(MixSegment {
            start: 500,
            samples: vec![0.5; 200],
        })
        .unwrap();
        let out = mixer.process(&vec![0.0; w], &vec![true; w]);
        assert_eq!(out.samples.len(), 1_000);
        assert!(out.samples[..500].iter().all(|&s| s == 0.0));
        assert!(out.samples[500..700].iter().all(|&s| s == 0.5));
        assert!(out.samples[700..].iter().all(|&s| s == 0.0));
        assert!(out.mixed[500..700].iter().all(|&m| m));
        assert!(!out.mixed[499] && !out.mixed[700]);
        assert!(
            out.muted.iter().all(|&m| m),
            "静音标记随样本走，不随交出时刻"
        );
    }

    #[test]
    fn a_prefix_arriving_after_the_window_is_not_backfilled() {
        let (tx, mut mixer) = mixer();
        let w = window_samples();
        let first = mixer.process(&vec![0.0; w + 1_000], &vec![false; w + 1_000]);
        assert_eq!(first.samples.len(), 1_000);
        // 落在 [900, 1100)：前 100 个已经交出，只混后 100 个。
        tx.send(MixSegment {
            start: 900,
            samples: vec![0.25; 200],
        })
        .unwrap();
        let out = mixer.process(&vec![0.0; 200], &[false; 200]);
        assert!(out.samples[..100].iter().all(|&s| s == 0.25));
        assert_eq!(mixer.late_dropped(), 100);
    }

    #[test]
    fn a_segment_spanning_batches_continues_in_the_next_one_and_the_sum_is_limited() {
        let (tx, mut mixer) = mixer();
        let w = window_samples();
        tx.send(MixSegment {
            start: 50,
            samples: vec![0.8; 100],
        })
        .unwrap();
        let a = mixer.process(&vec![0.5; w + 100], &vec![false; w + 100]);
        assert_eq!(a.samples.len(), 100);
        assert!(
            a.samples[50..].iter().all(|&s| s == MIX_CEILING),
            "0.5 + 0.8 限幅"
        );
        let b = mixer.process(&vec![0.5; 100], &[false; 100]);
        assert!(b.samples[..50].iter().all(|&s| s == MIX_CEILING));
        assert!(b.mixed[..50].iter().all(|&m| m) && !b.mixed[50]);
    }
}
