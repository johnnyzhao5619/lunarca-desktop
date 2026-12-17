//! 一轨上「开口 / 说完」的边沿（TDD-18 §6.8）：会上判断有没有人在说。
//!
//! 不借分段器的 `in_speech`：强制切窗会清掉它，之后的静音就再也等不到「说完」。

use std::time::Duration;

use crate::types::TARGET_SAMPLE_RATE;
use crate::vad::VadLabel;

/// 攒够这么久的语音才算开口：咳嗽、敲键不算。
pub const SPEECH_START: Duration = Duration::from_millis(250);

/// 静音这么久才算说完（与分段器的尾静音迟滞同口径）。
pub const SPEECH_END: Duration = Duration::from_millis(700);

/// 开口确认期间容忍的停顿：音节之间的空隙不清零。
const START_GAP: Duration = Duration::from_millis(100);

/// 一次开口或说完。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeechEdge {
    /// 开口；否则是说完。
    pub started: bool,
    /// 会话绝对采样位置（开口 = 第一帧语音的起点，说完 = 最后一帧语音的终点）。比报出来的时刻早
    /// [`SPEECH_START`] 左右或 [`SPEECH_END`]。
    pub at_sample: u64,
}

const fn samples(duration: Duration) -> u64 {
    duration.as_millis() as u64 * TARGET_SAMPLE_RATE as u64 / 1000
}

/// 逐帧喂标签，跨过门槛时给一次边沿。
#[derive(Debug, Default)]
pub struct SpeechEdges {
    speaking: bool,
    /// 还没确认的这次开口从哪里起、攒了多少语音。
    onset: Option<(u64, u64)>,
    /// 最后一帧语音的终点。
    last_speech: u64,
    /// 连续静音（只算喂进来的帧）。
    silence: u64,
}

impl SpeechEdges {
    /// 喂一帧；`end` = 这一帧终点的会话绝对采样位置。混进了克隆声的帧不要喂：它说明不了本人在不在说。
    pub fn push(&mut self, len: usize, end: u64, label: VadLabel) -> Option<SpeechEdge> {
        let len = len as u64;
        match label {
            VadLabel::Speech => {
                self.silence = 0;
                self.last_speech = end;
                if self.speaking {
                    return None;
                }
                let (from, voiced) = self.onset.unwrap_or((end.saturating_sub(len), 0));
                let voiced = voiced + len;
                self.onset = Some((from, voiced));
                (voiced >= samples(SPEECH_START)).then(|| {
                    self.onset = None;
                    self.speaking = true;
                    SpeechEdge {
                        started: true,
                        at_sample: from,
                    }
                })
            }
            VadLabel::Silence => {
                self.silence += len;
                if self.silence > samples(START_GAP) {
                    self.onset = None;
                }
                (self.speaking && self.silence >= samples(SPEECH_END)).then(|| {
                    self.speaking = false;
                    SpeechEdge {
                        started: false,
                        at_sample: self.last_speech,
                    }
                })
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FRAME: usize = 320;

    /// `(标签, 毫秒)` 依次喂，返回边沿。
    fn run(parts: &[(VadLabel, u64)]) -> Vec<(bool, u64)> {
        let mut edges = SpeechEdges::default();
        let mut end = 0;
        let mut out = Vec::new();
        for (label, ms) in parts {
            for _ in 0..ms / 20 {
                end += FRAME as u64;
                if let Some(edge) = edges.push(FRAME, end, *label) {
                    out.push((edge.started, edge.at_sample / 16));
                }
            }
        }
        out
    }

    use VadLabel::{Silence, Speech};

    #[test]
    fn a_short_click_is_not_speech() {
        let typing = [(Speech, 60), (Silence, 160)].repeat(20);
        assert!(run(&typing).is_empty());
        assert!(run(&[(Speech, 240), (Silence, 2_000)]).is_empty());
    }

    #[test]
    fn gaps_between_syllables_do_not_reset_the_onset() {
        let words = [
            (Silence, 1_000),
            (Speech, 140),
            (Silence, 80),
            (Speech, 120),
        ];
        assert_eq!(run(&words), [(true, 1_000)]);
    }

    #[test]
    fn silence_after_speech_ends_once() {
        assert_eq!(
            run(&[(Speech, 1_000), (Silence, 680)]),
            [(true, 0)],
            "停顿不到门槛"
        );
        assert_eq!(
            run(&[(Speech, 1_000), (Silence, 5_000)]),
            [(true, 0), (false, 1_000)]
        );
    }
}
