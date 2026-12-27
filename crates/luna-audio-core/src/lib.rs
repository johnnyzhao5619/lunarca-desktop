//! `luna-audio-core` — 音频的纯逻辑：帧类型、能量 VAD、电平、归一化重采样（TDD-02），以及语音克隆
//! 录音的质量判定与素材库录够没有（TDD-18 §6.6，闭源模块）。
//!
//! 不碰设备、线程与文件：桌面经 `luna-audio` 的采集管线调用，网页版经 `luna-web` 编成 WASM 调用
//! （TDD-17 §5.8）——同一段录音在两端得出同一个判定。
#![forbid(unsafe_code)]

/// 素材库录够没有（语音克隆，闭源）。
#[cfg(feature = "voice-clone")]
pub mod bank;
pub mod level;
pub mod normalizer;
/// 确定性测试信号发生器（本 crate 的测试与下游开 `testsig` 的测试用；夹具电平口径的唯一事实源）。
#[cfg(any(test, feature = "testsig"))]
pub mod testsig;
#[cfg(feature = "voice-clone")]
pub mod training;
pub mod types;
pub mod vad;
