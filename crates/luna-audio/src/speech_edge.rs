//! 一轨上「开口 / 说完」的边沿（TDD-18 §6.8）：会上判断有没有人在说。
//!
//! 不借分段器的 `in_speech`：强制切窗会清掉它，之后的静音就再也等不到「说完」。

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

use crate::types::TARGET_SAMPLE_RATE;
use crate::vad::{VadLabel, VAD_FRAME_SAMPLES};

/// 攒够这么久的语音才算开口：咳嗽、敲键不算。
pub const SPEECH_START: Duration = Duration::from_millis(250);

/// 静音这么久才算说完（与分段器的尾静音迟滞同口径）。
pub const SPEECH_END: Duration = Duration::from_millis(700);

/// 静音这么久算停顿：多半说完了，可以先听写到这里；[`SPEECH_END`] 才算数。
pub const SPEECH_LULL: Duration = Duration::from_millis(300);

/// 开口确认期间容忍的停顿：音节之间的空隙不清零。
const START_GAP: Duration = Duration::from_millis(100);

/// 开口确认看最近这么多帧语音（= [`SPEECH_START`]）里有几帧听得出音高。
const ONSET_FRAMES: u32 = samples(SPEECH_START).div_ceil(VAD_FRAME_SAMPLES as u64) as u32;

/// 至少这么多帧听得出音高才算开口。底噪突然变响也会被判成语音：外放时系统回声消除在对方说话时压低
/// 麦克风，说完一松开，噪声底要几秒才跟上；那是噪声，没有音高。
const PITCHED_FRAMES: u32 = 5;

/// 隔一个音高周期的两段波形相关到这个程度，算听得出音高。
// shortcut: 嗡嗡声、低沉的轰鸣自己就有周期，仍算开口；真机常见时改用随包的神经 VAD。
const PITCH_MATCH: f32 = 0.6;

/// 人声音高 70–400 Hz 的周期（采样数）。
const PITCH_PERIODS: std::ops::RangeInclusive<usize> =
    TARGET_SAMPLE_RATE as usize / 400..=TARGET_SAMPLE_RATE as usize / 70;

/// 一次开口或说完。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SpeechEdge {
    /// 开口；否则是说完。
    pub started: bool,
    /// 会话绝对采样位置（开口 = 第一帧语音的起点，说完 = 最后一帧语音的终点）。比报出来的时刻早
    /// [`SPEECH_START`] 左右或 [`SPEECH_END`]。
    pub at_sample: u64,
}

pub(crate) const fn samples(duration: Duration) -> u64 {
    duration.as_millis() as u64 * TARGET_SAMPLE_RATE as u64 / 1000
}

/// 这段波形里听不听得出音高（归一化互相关）。
fn has_pitch(wave: &[f32]) -> bool {
    PITCH_PERIODS
        .take_while(|&period| period < wave.len())
        .any(|period| {
            let (mut both, mut early, mut late) = (0.0f32, 0.0f32, 0.0f32);
            for (a, b) in wave.iter().zip(&wave[period..]) {
                both += a * b;
                early += a * a;
                late += b * b;
            }
            both > 0.0 && both >= PITCH_MATCH * (early * late).sqrt()
        })
}

/// 两轨共用的「对方像在说」。外放时对方的声音会漏进麦克风，系统回声消除压不干净，剩下的一点仍有音高：
/// 对方像在说的时候，麦克风里听到的音高不算开口。
#[derive(Clone, Debug)]
pub enum FarVoice {
    /// 对方那一轨写。
    Writes(Arc<AtomicBool>),
    /// 麦克风那一轨读。
    Reads(Arc<AtomicBool>),
}

/// 逐帧喂波形与标签，跨过门槛时给一次边沿。
#[derive(Debug, Default)]
pub struct SpeechEdges {
    speaking: bool,
    /// 还没确认的这次开口从哪里起、攒了多少语音。
    onset: Option<(u64, u64)>,
    /// 这次开口里最近几帧语音听不听得出音高，一帧一位，新的在低位。
    pitched: u32,
    /// 上一帧的波形：一帧装不下低音的两个周期，要连着看。
    previous: Vec<f32>,
    /// 最后一帧语音的终点。
    last_speech: u64,
    /// 连续静音（只算喂进来的帧）。
    silence: u64,
    /// 与另一轨共用的标记（只有一轨时没有）。
    pub(crate) far: Option<FarVoice>,
}

/// 对方那一轨先停了：别让麦克风一直以为对方在说。
impl Drop for SpeechEdges {
    fn drop(&mut self) {
        if let Some(FarVoice::Writes(flag)) = &self.far {
            flag.store(false, Ordering::Relaxed);
        }
    }
}

impl SpeechEdges {
    /// 喂一帧；`end` = 这一帧终点的会话绝对采样位置。混进了克隆声的帧不要喂：它说明不了本人在不在说。
    pub fn push(&mut self, frame: &[f32], end: u64, label: VadLabel) -> Option<SpeechEdge> {
        let edge = self.step(frame, end, label);
        if let Some(FarVoice::Writes(flag)) = &self.far {
            // 还没确认的开口也先算上：麦克风可能早就在响，漏进去的几帧音高就够它抢先确认。响过了确认
            // 时长还听不出音高的是噪声，不算。
            let likely = self
                .onset
                .is_some_and(|(_, voiced)| voiced <= samples(SPEECH_START));
            flag.store(self.speaking || likely, Ordering::Relaxed);
        }
        edge
    }

    fn step(&mut self, frame: &[f32], end: u64, label: VadLabel) -> Option<SpeechEdge> {
        let len = frame.len() as u64;
        let mut wave = std::mem::replace(&mut self.previous, frame.to_vec());
        match label {
            VadLabel::Speech => {
                self.silence = 0;
                self.last_speech = end;
                if self.speaking {
                    return None;
                }
                let (from, voiced) = self.onset.unwrap_or_else(|| {
                    self.pitched = 0;
                    (end.saturating_sub(len), 0)
                });
                let voiced = voiced + len;
                self.onset = Some((from, voiced));
                wave.extend_from_slice(frame);
                let far = matches!(&self.far, Some(FarVoice::Reads(flag)) if flag.load(Ordering::Relaxed));
                let pitched = !far && has_pitch(&wave);
                self.pitched = (self.pitched << 1 | u32::from(pitched)) & ((1 << ONSET_FRAMES) - 1);
                let speech = self.pitched.count_ones() >= PITCHED_FRAMES;
                (speech && voiced >= samples(SPEECH_START)).then(|| {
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
    use crate::testsig::{noise, tone, Rng};

    /// `(标签, 毫秒)` 依次喂，语音是有音高的声音，返回边沿。
    fn run(parts: &[(VadLabel, u64)]) -> Vec<(bool, u64)> {
        let mut edges = SpeechEdges::default();
        let mut end = 0;
        let mut out = Vec::new();
        for (label, ms) in parts {
            for _ in 0..ms / 20 {
                let frame = tone(-20.0, VAD_FRAME_SAMPLES, end as usize);
                end += VAD_FRAME_SAMPLES as u64;
                if let Some(edge) = edges.push(&frame, end, *label) {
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

    /// 判成语音的底噪不算开口，响多久都不算；接着真有人出声，马上算。
    #[test]
    fn noise_without_pitch_is_not_speech() {
        let mut rng = Rng::new(3);
        let mut edges = SpeechEdges::default();
        let mut end = 0;
        let mut push = |frame: Vec<f32>| {
            end += VAD_FRAME_SAMPLES as u64;
            edges.push(&frame, end, Speech).is_some()
        };
        assert!(!(0..150).any(|_| push(noise(&mut rng, -20.0, VAD_FRAME_SAMPLES))));
        let heard =
            (0..150).position(|k| push(tone(-20.0, VAD_FRAME_SAMPLES, k * VAD_FRAME_SAMPLES)));
        assert!(heard.is_some_and(|k| k < 6), "{heard:?}");
    }

    /// 70 Hz 的低嗓音也听得出：一帧只有一个多周期，要连上一帧看。
    #[test]
    fn a_low_voice_has_pitch() {
        let pulse = |n: usize| {
            (0..n)
                .map(|i| (-((i % 228) as f32) / 20.0).exp() - 0.09)
                .collect::<Vec<f32>>()
        };
        assert!(has_pitch(&pulse(2 * VAD_FRAME_SAMPLES)));
        assert!(!has_pitch(&noise(
            &mut Rng::new(5),
            -20.0,
            2 * VAD_FRAME_SAMPLES
        )));
        assert!(!has_pitch(&[0.0; 640]));
    }

    /// 外放时对方的声音漏进麦克风：不算我开口，对方说完后底噪跳高也不算；之后我真的出声，马上算。
    #[test]
    fn the_other_side_leaking_into_my_microphone_is_not_me() {
        let flag = Arc::new(AtomicBool::new(false));
        let (mut far, mut me) = (SpeechEdges::default(), SpeechEdges::default());
        far.far = Some(FarVoice::Writes(flag.clone()));
        me.far = Some(FarVoice::Reads(flag.clone()));
        let mut rng = Rng::new(7);
        let mut hiss = move || noise(&mut rng, -20.0, VAD_FRAME_SAMPLES);
        let voice = |k: usize| tone(-20.0, VAD_FRAME_SAMPLES, k * VAD_FRAME_SAMPLES);
        // 麦克风的底噪一直被判成语音；漏进去的声音比系统音频晚 40 ms。
        let mut heard = Vec::new();
        for k in 0..250usize {
            let end = ((k + 1) * VAD_FRAME_SAMPLES) as u64;
            let theirs = (50..150).contains(&k);
            let label = if theirs { Speech } else { Silence };
            far.push(&voice(k), end, label);
            let mine = if (52..152).contains(&k) || k >= 220 {
                voice(k)
            } else {
                hiss()
            };
            if me.push(&mine, end, Speech).is_some() {
                heard.push(k);
            }
        }
        assert!(
            matches!(heard[..], [k] if (220..226).contains(&k)),
            "{heard:?}"
        );
        far.push(&voice(0), 0, Speech);
        assert!(flag.load(Ordering::Relaxed));
        drop(far);
        assert!(!flag.load(Ordering::Relaxed), "对方那一轨停了");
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
