//! 音频管线的纯数据类型（零运行时句柄）。事实源：TDD-02 §3/§4。
//!
//! 设计目标 1（TDD-02 §1）：**正确性优先**——先保证"任何设备/格式都能采到正确的
//! 16k mono 数据"。故格式（`SampleFormat`）、声道、采样率全部显式携带，**不假设**
//! f32/mono/16k（"假设 f32/mono/16k"是采到噪声/静音的头号代码层根因，§3.1-B）。

use serde::{Deserialize, Serialize};

/// 转写管线统一目标采样率（16k mono f32，whisper 输入约定，TDD-02 §1/§3.6）。
pub const TARGET_SAMPLE_RATE: u32 = 16_000;

/// 设备样本格式（与 `cpal::SampleFormat` 对应，但本 crate 自持以保持归一化逻辑
/// 可脱离 cpal 单测，§3.1-B 全分支统一转 f32）。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SampleFormat {
    /// 有符号 16-bit 整数（转 f32 用 `/32768.0`）。
    I16,
    /// 无符号 16-bit 整数（先减偏置 32768 再 `/32768.0`）。
    U16,
    /// 32-bit 浮点（已在 [-1, 1]）。
    F32,
}

/// 采集回调取出的**原始交错样本**（多声道交错存储，未降混/未重采样）。
#[derive(Clone, Debug, PartialEq)]
pub enum RawSamples {
    /// i16 交错样本。
    I16(Vec<i16>),
    /// u16 交错样本。
    U16(Vec<u16>),
    /// f32 交错样本。
    F32(Vec<f32>),
}

/// cpal data callback 中推入 SPSC 环形缓冲的单个原始样本。
///
/// 该类型刻意保留设备样本格式，确保 ADR-009 实时回调只做无锁拷贝；格式转换统一留给消费线程的
/// [`crate::normalizer::AudioNormalizer`]。
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CapturedSample {
    /// i16 原始样本。
    I16(i16),
    /// u16 原始样本。
    U16(u16),
    /// f32 原始样本。
    F32(f32),
}

impl CapturedSample {
    /// 从 i16 构造。
    #[must_use]
    pub fn from_i16(sample: i16) -> Self {
        Self::I16(sample)
    }

    /// 从 u16 构造。
    #[must_use]
    pub fn from_u16(sample: u16) -> Self {
        Self::U16(sample)
    }

    /// 从 f32 构造。
    #[must_use]
    pub fn from_f32(sample: f32) -> Self {
        Self::F32(sample)
    }

    /// 同格式的静音样本（静音=数字静默：i16/f32 为 0，u16 为无符号中点）。
    ///
    /// 用于消费线程静音支路（PRD-04-003「静音」）：保持样本数与时钟推进不变，
    /// 仅内容置静默——时间轴与落盘逐样本对齐不受影响。
    #[must_use]
    pub fn silence(self) -> Self {
        match self {
            Self::I16(_) => Self::I16(0),
            Self::U16(_) => Self::U16(1 << 15),
            Self::F32(_) => Self::F32(0.0),
        }
    }

    /// 是否为**数字静默**（精确零值/无符号中点；f32 的 ±0.0 均判静默）。
    /// 真实麦克风必有底噪抖动，连续数字静默是「输入无信号」的可靠指纹
    /// （[`CaptureDiagnostic::SilentInput`] 看门狗判据）。
    #[must_use]
    pub fn is_digital_silence(self) -> bool {
        self == self.silence()
    }
}

impl RawSamples {
    /// 对应的样本格式。
    #[must_use]
    pub fn format(&self) -> SampleFormat {
        match self {
            Self::I16(_) => SampleFormat::I16,
            Self::U16(_) => SampleFormat::U16,
            Self::F32(_) => SampleFormat::F32,
        }
    }

    /// 交错样本总数（= 帧数 × 声道数）。
    #[must_use]
    pub fn len(&self) -> usize {
        match self {
            Self::I16(v) => v.len(),
            Self::U16(v) => v.len(),
            Self::F32(v) => v.len(),
        }
    }

    /// 是否为空。
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// 把回调侧原始样本批量还原为按格式分组的 [`RawSamples`]。
    ///
    /// 采集会话内 cpal stream 的 sample format 固定，因此实际输入应全为同一 variant；若未来
    /// 设备热切换改变格式，应重建 stream，而不是在同一环形缓冲内混写格式。
    #[must_use]
    pub fn from_captured(samples: Vec<CapturedSample>) -> Self {
        match samples.first().copied() {
            Some(CapturedSample::I16(_)) => {
                debug_assert!(samples.iter().all(|s| matches!(s, CapturedSample::I16(_))));
                Self::I16(
                    samples
                        .into_iter()
                        .map(|s| match s {
                            CapturedSample::I16(v) => v,
                            _ => unreachable!("capture ring mixed sample formats"),
                        })
                        .collect(),
                )
            }
            Some(CapturedSample::U16(_)) => {
                debug_assert!(samples.iter().all(|s| matches!(s, CapturedSample::U16(_))));
                Self::U16(
                    samples
                        .into_iter()
                        .map(|s| match s {
                            CapturedSample::U16(v) => v,
                            _ => unreachable!("capture ring mixed sample formats"),
                        })
                        .collect(),
                )
            }
            Some(CapturedSample::F32(_)) | None => {
                debug_assert!(samples.iter().all(|s| matches!(s, CapturedSample::F32(_))));
                Self::F32(
                    samples
                        .into_iter()
                        .map(|s| match s {
                            CapturedSample::F32(v) => v,
                            _ => unreachable!("capture ring mixed sample formats"),
                        })
                        .collect(),
                )
            }
        }
    }
}

/// 一帧原始采集数据（消费线程从环形缓冲取出后构造）。
#[derive(Clone, Debug, PartialEq)]
pub struct RawFrame {
    /// 设备采样率（常见 44.1k/48k，**非 16k**，§3.1-B）。
    pub sample_rate: u32,
    /// 声道数（常见立体声=2，交错存储）。
    pub channels: u16,
    /// 原始交错样本。
    pub samples: RawSamples,
}

/// 归一化后的单声道 f32 帧（已降混；采样率可能仍是设备率，待重采样到 16k）。
#[derive(Clone, Debug, PartialEq)]
pub struct MonoF32Frame {
    /// 当前采样率。
    pub sample_rate: u32,
    /// 单声道 f32 样本。
    pub samples: Vec<f32>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_samples_format_and_len() {
        let s = RawSamples::I16(vec![0, 1, 2, 3]);
        assert_eq!(s.format(), SampleFormat::I16);
        assert_eq!(s.len(), 4);
        assert!(!s.is_empty());
        assert!(RawSamples::F32(vec![]).is_empty());
    }

    #[test]
    fn raw_samples_from_captured_preserves_format() {
        assert_eq!(
            RawSamples::from_captured(vec![CapturedSample::I16(-1), CapturedSample::I16(2)]),
            RawSamples::I16(vec![-1, 2])
        );
        assert_eq!(
            RawSamples::from_captured(vec![CapturedSample::U16(0), CapturedSample::U16(32768)]),
            RawSamples::U16(vec![0, 32768])
        );
        assert_eq!(
            RawSamples::from_captured(vec![CapturedSample::F32(0.25)]),
            RawSamples::F32(vec![0.25])
        );
    }
}
