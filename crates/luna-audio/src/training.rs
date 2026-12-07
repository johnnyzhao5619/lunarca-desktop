//! 语音克隆训练样本（TDD-18 §6.6、PRD-22-014/015/016）：原始采集、有效语音时长、质量提示与内存 WAV。
//!
//! - **原始采集**：不施加降噪、压缩或任何随时间变化的增益——样本要的是本人声音本来的样子。
//!   cpal 回调只做无锁拷贝（ADR-009），消费线程降混为单声道并重采样到 44.1 kHz，样本只留在内存，
//!   不落盘。
//! - **自动增益**：各人麦克风的灵敏度与系统输入音量差得远，同一距离的电平在两台设备上能差 20 dB
//!   以上，所以音量交给应用调：停录后按整段的人声电平算出**一个**增益（[`auto_gain_db`]：把人声
//!   拉到 [`TARGET_SPEECH_DBFS`]，范围 0 到 [`MAX_GAIN_DB`]，且峰值不超过 [`PEAK_CEILING_DBFS`]），
//!   整段乘上它（[`apply_gain`]）。整段同一个增益只是音量缩放，不改音色与动态；只放大不衰减——
//!   输入端已经削波的，衰减救不回来，交给削波提示。录音中电平条按实时估计的增益（[`LiveGain`]）
//!   显示放大后的电平，与停录后落定的增益同一算法。
//! - **有效语音**：复用本 crate 的能量 VAD（ADR-077，相对本段噪声底判定）——训练下限按有效语音判，
//!   空白不算。另记最长的一段**连续语音**（[`SegmentAnalysis::longest_run_ms`]）：语音帧之间短于
//!   [`CONTINUOUS_PAUSE_MS`] 的间隙（词与词、逗号处的换气）不打断，更长的停顿就算断开——有的供应商
//!   要求样本里至少有一段连续朗读够长。
//! - **没收到声音**：整段峰值不到 16 位 PCM 的一个量化步（[`NO_SIGNAL_PEAK`]）——麦克风送来的
//!   全是零（系统没授权、设备没就绪或被别的程序独占），这一段不计入、不提交，当场提示检查麦克风。
//! - **质量提示**（PRD-22-015 的假设判据，按原始电平、增益之前判）：语音帧 RMS 中位数比噪声底高
//!   不足 20 dB → 环境太吵（增益同时放大人声与底噪，救不了信噪比）；连续 3 个以上样本绝对值
//!   ≥ 0.999 → 削波；增益已用满、人声仍比目标低 [`FAR_SHORTFALL_DB`] 以上 → 离麦太远（自动增益
//!   够不着的远）。
//! - **电平条**：电平帧按 dB 刻度编码（[`meter_byte`]），合适区间（[`level_zone`]）与离麦太远的
//!   判据、削波线同源——界面上看到的区间就是判据本身。
//!
//! 运行时部分（[`start_training_capture`]）需要真实麦克风，headless CI 只验编译。

use crate::level::WaveformMeter;
use crate::normalizer::{downmix_to_mono, AudioNormalizer};
use crate::types::{RawFrame, RawSamples};
use crate::vad::{dbfs, frame_rms, EnergyVad, Vad, VadLabel, VadSensitivity};
use crate::VAD_FRAME_SAMPLES;
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// 训练样本的采样率（服务端只收 44.1 kHz 单声道 PCM s16le 的 WAV，TDD-18 §4.2）。
pub const TRAINING_SAMPLE_RATE: u32 = 44_100;

/// 噪声底与语音中位数之差不足它即「环境太吵」（dB）。
pub const NOISY_MARGIN_DB: f32 = 20.0;

/// 自动增益的目标：人声电平（[`speech_level`]）拉到这里（dBFS）。
///
/// 取有声书与声音克隆录音规范的人声 RMS 区间（−23 到 −18 dBFS）的中段：供应商按这个响度收样本，
/// 再响就要靠压缩 / 限幅才能不碰峰值，那会改动态。
pub const TARGET_SPEECH_DBFS: f32 = -20.0;

/// 自动增益的上限（dB）。
///
/// 再往上放大的主要是底噪与量化噪声：内置麦克风正常朗读距离的人声约 −38 dBFS（真机实测），
/// 需要 +18 dB；+24 dB 留出约一倍距离的余量，更远的交给「离麦太远」提示。
pub const MAX_GAIN_DB: f32 = 24.0;

/// 增益后的峰值上限（dBFS）：增益不得把峰值推到这以上——不靠限幅器，留 1 dB 给 s16 量化与
/// 重采样过冲。
pub const PEAK_CEILING_DBFS: f32 = -1.0;

/// 增益用满后人声仍比目标低这么多（dB）即「离麦太远」。6 dB ≈ 离麦距离再翻一倍。
pub const FAR_SHORTFALL_DB: f32 = 6.0;

/// 实时增益估计的窗口（秒）。
const LIVE_GAIN_WINDOW_SECS: u32 = 5;

/// 实时估计里，电平帧比窗内噪声底高出这么多（dB）才算人声帧（与 VAD 同一思路：相对底噪）。
const LIVE_SPEECH_MARGIN_DB: f32 = 6.0;

/// 实时增益每秒最多变化这么多（dB）：电平条平稳地跟上，不随一个字跳。
const LIVE_GAIN_SLEW_DB_PER_SEC: f32 = 12.0;

/// 电平条刻度的下端（dBFS）：刻度为 [−60, 0] dBFS 线性铺开，底噪与远距门限都落在条内。
pub const METER_FLOOR_DBFS: f32 = -60.0;

/// 连续语音里允许的停顿（毫秒）：语音帧之间的间隙短于它不算断开。词间与逗号处的换气通常在几百
/// 毫秒以内，半秒以上听得出是停下来了。
pub const CONTINUOUS_PAUSE_MS: u64 = 500;

/// 没收到声音：整段峰值低于它（16 位 PCM 的一个量化步，≈ −90.3 dBFS）。
///
/// 任何真实麦克风在安静房间的底噪都在它之上几十 dB，只有数字静音会低于它——判据与设备无关。
pub const NO_SIGNAL_PEAK: f32 = 1.0 / 32_768.0;

/// 削波：绝对值达到它的样本。
pub const CLIP_LEVEL: f32 = 0.999;

/// 削波：连续这么多个以上的削波样本才算。
pub const CLIP_RUN: usize = 3;

/// 一段的质量提示。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum QualityHint {
    /// 没收到声音（整段是数字静音）：不计入、不提交。
    NoSignal,
    /// 环境太吵。
    Noisy,
    /// 削波（声音太大或离麦太近）。
    Clipped,
    /// 电平过低（离麦太远）。
    TooFar,
}

/// 一段录音的分析结果。
#[derive(Clone, Debug, PartialEq)]
pub struct SegmentAnalysis {
    /// 实际时长（毫秒）。
    pub duration_ms: u64,
    /// VAD 判定的有效语音时长（毫秒）。
    pub voiced_ms: u64,
    /// 最长的一段连续语音（毫秒；停顿短于 [`CONTINUOUS_PAUSE_MS`] 不打断，见 [`longest_run_ms`]）。
    pub longest_run_ms: u64,
    /// 质量提示（按 [`QualityHint`] 的声明顺序）。
    pub hints: Vec<QualityHint>,
    /// 判据用到的电平（只有数字，供校准）。
    pub levels: SegmentLevels,
    /// 自动增益（dB，[`auto_gain_db`]）：调用方用 [`apply_gain`] 把它乘到整段上。
    pub gain_db: f32,
}

/// 一段的电平统计（dBFS）。全部是数字，不含任何音频内容。
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SegmentLevels {
    /// 噪声底：全部帧 RMS 的第 10 百分位（没有帧为 `None`）。
    pub floor_p10: Option<f32>,
    /// 语音帧 RMS 的中位数（判「太吵」；没有语音帧为 `None`）。
    pub speech_median: Option<f32>,
    /// 语音电平：语音帧里较响一半的中位数（定增益、判「离麦太远」，见 [`speech_level`]）。
    pub speech_level: Option<f32>,
    /// 样本峰值。
    pub peak: f32,
}

impl SegmentAnalysis {
    /// 没收到声音：这一段不计入、不提交。
    #[must_use]
    pub fn no_signal(&self) -> bool {
        self.hints.contains(&QualityHint::NoSignal)
    }

    /// 校准用的一行：只有时长、电平数字与命中的提示（日志脱敏：不含任何音频内容）。
    #[must_use]
    pub fn calibration_line(&self) -> String {
        fn db(value: Option<f32>) -> String {
            value.map_or_else(|| "-".to_owned(), |v| format!("{v:.1}"))
        }
        let hints: Vec<&str> = self
            .hints
            .iter()
            .map(|hint| match hint {
                QualityHint::NoSignal => "no_signal",
                QualityHint::Noisy => "noisy",
                QualityHint::Clipped => "clipped",
                QualityHint::TooFar => "too_far",
            })
            .collect();
        format!(
            "duration_s={:.1} voiced_s={:.1} longest_run_s={:.1} floor_p10_dbfs={} \
             speech_median_dbfs={} speech_level_dbfs={} peak_dbfs={:.1} gain_db={:.1} hints=[{}]",
            self.duration_ms as f32 / 1_000.0,
            self.voiced_ms as f32 / 1_000.0,
            self.longest_run_ms as f32 / 1_000.0,
            db(self.levels.floor_p10),
            db(self.levels.speech_median),
            db(self.levels.speech_level),
            self.levels.peak,
            self.gain_db,
            hints.join(","),
        )
    }
}

/// dBFS → 电平条位置（0..1，按 [`METER_FLOOR_DBFS`] 到 0 dBFS 线性铺开）。
#[must_use]
pub fn meter_position(level_dbfs: f32) -> f32 {
    ((level_dbfs - METER_FLOOR_DBFS) / -METER_FLOOR_DBFS).clamp(0.0, 1.0)
}

/// 线性幅度 → 电平条位置的 1 字节量化（0..=255，与波形通道的字节同一口径）。
#[must_use]
pub fn meter_byte(linear: f32) -> u8 {
    (meter_position(dbfs(linear)) * 255.0).round() as u8
}

/// 训练采集的电平帧编码：每帧 `[peak, rms]` 两字节，按 dB 刻度（[`meter_byte`]）。线性字节在
/// −42 dBFS 只有 2/255，看不出离门限多远。
#[must_use]
pub fn encode_meter_levels(frames: &[crate::level::LevelFrame]) -> Vec<u8> {
    let mut out = Vec::with_capacity(frames.len() * 2);
    for frame in frames {
        out.push(meter_byte(frame.peak));
        out.push(meter_byte(frame.rms));
    }
    out
}

/// 电平条上的合适区间（与 [`meter_byte`] 同一量化；电平条显示的是增益后的电平）：下沿 = 离麦
/// 太远的判据（目标 − [`FAR_SHORTFALL_DB`]），上沿 = 削波线。两端都由判据常量算出，不另写一份。
#[must_use]
pub fn level_zone() -> (u8, u8) {
    let byte = |level_dbfs: f32| (meter_position(level_dbfs) * 255.0).round() as u8;
    (
        byte(TARGET_SPEECH_DBFS - FAR_SHORTFALL_DB),
        byte(dbfs(CLIP_LEVEL)),
    )
}

/// 自动增益（dB）：把人声电平拉到 [`TARGET_SPEECH_DBFS`]，夹在 0 到 [`MAX_GAIN_DB`]，且增益后的
/// 峰值不超过 [`PEAK_CEILING_DBFS`]。量不出人声电平（整段没有语音）时不放大。
#[must_use]
pub fn auto_gain_db(speech_level: Option<f32>, peak_dbfs: f32) -> f32 {
    let Some(level) = speech_level else {
        return 0.0;
    };
    (TARGET_SPEECH_DBFS - level)
        .min(PEAK_CEILING_DBFS - peak_dbfs)
        .clamp(0.0, MAX_GAIN_DB)
}

/// 增益用满后仍够不着目标：自动增益救不了的远。
#[must_use]
pub fn beyond_gain_range(speech_level: f32, gain_db: f32) -> bool {
    gain_db >= MAX_GAIN_DB && speech_level + gain_db < TARGET_SPEECH_DBFS - FAR_SHORTFALL_DB
}

/// 整段乘上同一个增益（dB）。
pub fn apply_gain(samples: &mut [f32], gain_db: f32) {
    if gain_db == 0.0 {
        return;
    }
    let factor = 10f32.powf(gain_db / 20.0);
    for s in samples {
        *s *= factor;
    }
}

/// 录音中的实时增益估计（只给电平条用）：最近 5 秒电平帧里，取比窗内噪声底（第 10 百分位）
/// 高出 6 dB 的帧当人声，较响一半的中位数当人声电平、窗内最大峰值当峰值，按 [`auto_gain_db`]
/// 求目标增益，再按每秒至多 12 dB 平滑跟上。跑在消费线程上，不进 cpal 回调（ADR-009）。
///
/// 停录后整段落定的增益（[`analyze_segment`]）用 VAD 判人声，与这里的估计会差一点；这里只决定
/// 电平条画在哪，不进样本。
pub struct LiveGain {
    rms: VecDeque<f32>,
    peaks: VecDeque<f32>,
    capacity: usize,
    min_speech: usize,
    step_db: f32,
    gain_db: f32,
    scratch: Vec<f32>,
}

impl LiveGain {
    /// 按电平帧率建；`initial_gain_db` = 上一段落定的增益（同一台设备、同一距离，开录就接近）。
    #[must_use]
    pub fn new(frames_per_second: u32, initial_gain_db: f32) -> Self {
        let fps = frames_per_second.max(1);
        let capacity = (fps * LIVE_GAIN_WINDOW_SECS) as usize;
        Self {
            rms: VecDeque::with_capacity(capacity),
            peaks: VecDeque::with_capacity(capacity),
            capacity,
            // 至少半秒人声才估计，开头的静默不把增益推满。
            min_speech: (fps / 2).max(1) as usize,
            step_db: LIVE_GAIN_SLEW_DB_PER_SEC / fps as f32,
            gain_db: initial_gain_db.clamp(0.0, MAX_GAIN_DB),
            scratch: Vec::with_capacity(capacity),
        }
    }

    /// 当前增益（dB）。
    #[must_use]
    pub fn gain_db(&self) -> f32 {
        self.gain_db
    }

    /// 喂一帧，返回按当前增益放大后的这一帧。
    pub fn push(&mut self, frame: crate::level::LevelFrame) -> crate::level::LevelFrame {
        if self.rms.len() == self.capacity {
            self.rms.pop_front();
            self.peaks.pop_front();
        }
        self.rms.push_back(dbfs(frame.rms));
        self.peaks.push_back(dbfs(frame.peak));
        if let Some(target) = self.target() {
            let delta = (target - self.gain_db).clamp(-self.step_db, self.step_db);
            self.gain_db += delta;
        }
        let factor = 10f32.powf(self.gain_db / 20.0);
        crate::level::LevelFrame {
            rms: frame.rms * factor,
            peak: frame.peak * factor,
        }
    }

    fn target(&mut self) -> Option<f32> {
        self.scratch.clear();
        self.scratch.extend(self.rms.iter().copied());
        let floor = noise_floor(&mut self.scratch)?;
        self.scratch
            .retain(|&level| level >= floor + LIVE_SPEECH_MARGIN_DB);
        if self.scratch.len() < self.min_speech {
            return None;
        }
        let level = speech_level(&mut self.scratch);
        let peak = self.peaks.iter().copied().fold(f32::NEG_INFINITY, f32::max);
        Some(auto_gain_db(level, peak))
    }
}

/// 是否有连续 [`CLIP_RUN`] 个以上的削波样本。
#[must_use]
pub fn has_clipping(samples: &[f32]) -> bool {
    let mut run = 0usize;
    for &s in samples {
        if s.abs() >= CLIP_LEVEL {
            run += 1;
            if run >= CLIP_RUN {
                return true;
            }
        } else {
            run = 0;
        }
    }
    false
}

/// 噪声底：帧 RMS（dBFS）的第 10 百分位。
///
/// > 假设：样本段首尾通常有停顿，10% 分位落在停顿上（理由：朗读一段前后会自然留白；整段没有
/// > 停顿时它会偏高、偏向报「太吵」——宁可多提醒一次）。
fn noise_floor(levels: &mut [f32]) -> Option<f32> {
    if levels.is_empty() {
        return None;
    }
    levels.sort_by(f32::total_cmp);
    Some(levels[levels.len() / 10])
}

fn median(values: &mut [f32]) -> Option<f32> {
    if values.is_empty() {
        return None;
    }
    values.sort_by(f32::total_cmp);
    Some(values[values.len() / 2])
}

/// 语音电平：语音帧 RMS 里较响一半的中位数（即第 75 百分位，近似 ITU-T P.56 的有效语音电平）。
///
/// 定增益、判「离麦太远」不用全部语音帧的中位数：能量 VAD 只要比底噪高出 margin 就算语音、且带拖尾，
/// 轻辅音、气声和句尾衰减都在里面，它们的占比随说话方式与停顿多少而变，把中位数往下拉，
/// 同一个人同一距离的两段会差出几 dB。只取较响的一半，量的是元音所在的那部分，与距离的关系
/// 稳定得多。「太吵」仍按 PRD-22-015 用中位数：它比的是语音与底噪之差，弱音贴近底噪正是吵的
/// 症状。
fn speech_level(speech: &mut [f32]) -> Option<f32> {
    if speech.is_empty() {
        return None;
    }
    speech.sort_by(f32::total_cmp);
    Some(speech[speech.len() * 3 / 4])
}

/// 逐帧 VAD 标签里最长的一段连续语音（毫秒）：从一段的第一个语音帧量到最后一个语音帧，中间短于
/// [`CONTINUOUS_PAUSE_MS`] 的间隙算在里面，达到它就断开另起一段。
#[must_use]
pub fn longest_run_ms(labels: &[bool], frame_ms: u64) -> u64 {
    let mut longest = 0u64;
    // 当前这段的起点与最近一个语音帧（帧序号）。
    let mut run: Option<(usize, usize)> = None;
    for (index, _) in labels.iter().enumerate().filter(|(_, speech)| **speech) {
        let start = match run {
            Some((start, last)) if (index - last - 1) as u64 * frame_ms < CONTINUOUS_PAUSE_MS => {
                start
            }
            _ => index,
        };
        run = Some((start, index));
        longest = longest.max((index - start + 1) as u64 * frame_ms);
    }
    longest
}

/// 分析一段 44.1 kHz 单声道样本。
#[must_use]
pub fn analyze_segment(samples: &[f32]) -> SegmentAnalysis {
    let duration_ms = samples.len() as u64 * 1_000 / u64::from(TRAINING_SAMPLE_RATE);
    // VAD 在 16 kHz 上判（与采集管线同一实现、同一帧长），先经归一化器重采样。
    let mut mono16 = Vec::new();
    if let Ok(mut normalizer) = AudioNormalizer::new(TRAINING_SAMPLE_RATE) {
        if let Ok(frame) = normalizer.process(&RawFrame {
            sample_rate: TRAINING_SAMPLE_RATE,
            channels: 1,
            samples: RawSamples::F32(samples.to_vec()),
        }) {
            mono16 = frame.samples;
        }
        if let Ok(tail) = normalizer.flush() {
            mono16.extend(tail);
        }
    }
    let mut vad = EnergyVad::new(VadSensitivity::default());
    let mut speech_frames = 0u64;
    let mut speech_rms = Vec::new();
    let mut all_rms = Vec::new();
    let mut labels = Vec::new();
    for frame in mono16.chunks_exact(VAD_FRAME_SAMPLES) {
        let level = dbfs(frame_rms(frame));
        all_rms.push(level);
        let speech = vad.score(frame) == VadLabel::Speech;
        labels.push(speech);
        if speech {
            speech_frames += 1;
            speech_rms.push(level);
        }
    }
    // 质量判据的噪声底取本段全部帧 RMS 的第 10 百分位：VAD 的底夹在固定区间内、长句里还会被
    // 语音抬高，拿它判「太吵」会在真吵的房间里漏报。
    let floor = noise_floor(&mut all_rms);
    let frame_ms = VAD_FRAME_SAMPLES as u64 * 1_000 / u64::from(crate::TARGET_SAMPLE_RATE);
    let voiced_ms = speech_frames * frame_ms;
    let longest_run_ms = longest_run_ms(&labels, frame_ms);
    let speech_median = median(&mut speech_rms);
    let level = speech_level(&mut speech_rms);
    let clipped = has_clipping(samples);
    let peak_linear = samples.iter().fold(0.0f32, |peak, s| peak.max(s.abs()));
    let peak = dbfs(peak_linear);
    let gain_db = auto_gain_db(level, peak);
    let mut hints = Vec::new();
    if peak_linear < NO_SIGNAL_PEAK {
        hints.push(QualityHint::NoSignal);
    }
    if let (Some(median), Some(level), Some(floor)) = (speech_median, level, floor) {
        if median - floor < NOISY_MARGIN_DB {
            hints.push(QualityHint::Noisy);
        }
        if clipped {
            hints.push(QualityHint::Clipped);
        }
        if beyond_gain_range(level, gain_db) {
            hints.push(QualityHint::TooFar);
        }
    } else if clipped {
        hints.push(QualityHint::Clipped);
    }
    SegmentAnalysis {
        duration_ms,
        voiced_ms,
        longest_run_ms,
        hints,
        levels: SegmentLevels {
            floor_p10: floor,
            speech_median,
            speech_level: level,
            peak,
        },
        gain_db,
    }
}

/// f32 → s16（饱和）。
#[must_use]
pub fn to_s16(samples: &[f32]) -> Vec<i16> {
    samples
        .iter()
        .map(|&s| (s.clamp(-1.0, 1.0) * f32::from(i16::MAX)).round() as i16)
        .collect()
}

/// 内存 WAV（PCM s16le、44.1 kHz、单声道），不落盘。
///
/// # Errors
/// WAV 编码失败。
pub fn wav_bytes(samples: &[i16]) -> Result<Vec<u8>, hound::Error> {
    wav_bytes_at(samples, TRAINING_SAMPLE_RATE)
}

/// 内存 WAV（PCM s16le、单声道、给定采样率）：训练样本与保存的克隆声共用这一份编码。
///
/// # Errors
/// WAV 编码失败。
pub fn wav_bytes_at(samples: &[i16], sample_rate: u32) -> Result<Vec<u8>, hound::Error> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut cursor = std::io::Cursor::new(Vec::with_capacity(44 + samples.len() * 2));
    {
        let mut writer = hound::WavWriter::new(&mut cursor, spec)?;
        for &s in samples {
            writer.write_sample(s)?;
        }
        writer.finalize()?;
    }
    Ok(cursor.into_inner())
}

/// 单声道 f32 重采样（试听转播放层格式用；整段一次，尾部补零冲出后截到线性长度）。
///
/// # Errors
/// rubato 构造或处理失败。
pub fn resample_mono(samples: &[f32], from: u32, to: u32) -> Result<Vec<f32>, String> {
    if from == to || samples.is_empty() {
        return Ok(samples.to_vec());
    }
    const CHUNK: usize = 1024;
    let params = SincInterpolationParameters {
        sinc_len: 128,
        f_cutoff: 0.95,
        interpolation: SincInterpolationType::Linear,
        oversampling_factor: 128,
        window: WindowFunction::BlackmanHarris2,
    };
    let mut resampler =
        SincFixedIn::<f32>::new(f64::from(to) / f64::from(from), 1.0, params, CHUNK, 1)
            .map_err(|e| e.to_string())?;
    let delay = resampler.output_delay();
    let expected = (samples.len() as u64 * u64::from(to)).div_ceil(u64::from(from)) as usize;
    let mut out = Vec::with_capacity(expected + delay + CHUNK);
    let mut padded = samples.to_vec();
    padded.resize(samples.len().div_ceil(CHUNK) * CHUNK + CHUNK * 2, 0.0);
    for chunk in padded.chunks_exact(CHUNK) {
        let produced = resampler
            .process(&[chunk], None)
            .map_err(|e| e.to_string())?;
        out.extend_from_slice(&produced[0]);
        if out.len() >= expected + delay {
            break;
        }
    }
    let start = delay.min(out.len());
    let mut trimmed = out.split_off(start);
    trimmed.truncate(expected);
    Ok(trimmed)
}

/// 训练采集错误（只带阶段与码）。
#[derive(Debug, thiserror::Error)]
pub enum TrainingCaptureError {
    /// 找不到输入设备。
    #[error("no input device available")]
    NoDevice,
    /// 设备配置或建流失败。
    #[error("failed to open the input stream: {0}")]
    Stream(String),
}

/// 运行中的训练采集。停止即交出整段 44.1 kHz 单声道样本。
pub struct TrainingCaptureHandle {
    stop: Arc<AtomicBool>,
    device_lost: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<Vec<f32>>>,
}

impl TrainingCaptureHandle {
    /// 设备是否在采集中失效（拔出、被系统收回）。
    #[must_use]
    pub fn device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Acquire)
    }

    /// 停止并交出样本。
    #[must_use]
    pub fn stop(mut self) -> Vec<f32> {
        self.stop.store(true, Ordering::Release);
        self.thread
            .take()
            .and_then(|thread| thread.join().ok())
            .unwrap_or_default()
    }
}

impl Drop for TrainingCaptureHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// 开始训练采集。`device` = cpal 输入设备名（`None` = 系统默认）；`initial_gain_db` = 电平条实时
/// 增益的起点（[`LiveGain`]，上一段落定的增益）；电平帧按实时增益放大后经 `on_level`（二进制，
/// ADR-011）。cpal `Stream` 非 `Send`、drop 即停，故在拥有线程里建与持有（TDD-02 §3.1-D）。
///
/// # Errors
/// 设备不在或建流失败。
pub fn start_training_capture(
    device: Option<&str>,
    initial_gain_db: f32,
    mut on_level: impl FnMut(Vec<u8>) + Send + 'static,
) -> Result<TrainingCaptureHandle, TrainingCaptureError> {
    let stop = Arc::new(AtomicBool::new(false));
    let device_lost = Arc::new(AtomicBool::new(false));
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<Result<(), TrainingCaptureError>>();
    let thread_stop = Arc::clone(&stop);
    let thread_lost = Arc::clone(&device_lost);
    let device = device.map(ToOwned::to_owned);
    let thread = std::thread::Builder::new()
        .name("luna-audio-training".into())
        .spawn(move || {
            let opened = match open_input(device.as_deref(), &thread_lost) {
                Ok(opened) => opened,
                Err(e) => {
                    let _ = ready_tx.send(Err(e));
                    return Vec::new();
                }
            };
            let _ = ready_tx.send(Ok(()));
            let gain = LiveGain::new(crate::level::DEFAULT_WAVEFORM_FPS, initial_gain_db);
            consume(opened, &thread_stop, &thread_lost, gain, &mut on_level)
        })
        .map_err(|e| TrainingCaptureError::Stream(e.to_string()))?;
    match ready_rx.recv() {
        Ok(Ok(())) => Ok(TrainingCaptureHandle {
            stop,
            device_lost,
            thread: Some(thread),
        }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err(TrainingCaptureError::Stream("capture thread exited".into()))
        }
    }
}

struct OpenedInput {
    _stream: cpal::Stream,
    consumer: rtrb::Consumer<f32>,
    sample_rate: u32,
    channels: u16,
}

fn open_input(
    device: Option<&str>,
    lost: &Arc<AtomicBool>,
) -> Result<OpenedInput, TrainingCaptureError> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let device = match device {
        None => host.default_input_device(),
        Some(name) => host
            .input_devices()
            .ok()
            .and_then(|mut devices| devices.find(|d| d.name().is_ok_and(|n| n == name))),
    }
    .ok_or(TrainingCaptureError::NoDevice)?;
    let supported = device
        .default_input_config()
        .map_err(|e| TrainingCaptureError::Stream(e.to_string()))?;
    let format = supported.sample_format();
    let config: cpal::StreamConfig = supported.into();
    let sample_rate = config.sample_rate.0;
    let channels = config.channels;
    // 环形缓冲按 1 秒（消费线程最坏停顿 + 余量，TDD-02 §3.1-A）。
    let (producer, consumer) = rtrb::RingBuffer::<f32>::new(crate::ring::ring_capacity(
        sample_rate,
        channels,
        crate::ring::DEFAULT_BUFFER_SECS,
    ));
    let lost_cb = Arc::clone(lost);
    let err_cb = move |_err| lost_cb.store(true, Ordering::Release);
    let stream = match format {
        cpal::SampleFormat::F32 => build::<f32>(&device, &config, producer, err_cb, |s| s),
        cpal::SampleFormat::I16 => build::<i16>(&device, &config, producer, err_cb, |s| {
            f32::from(s) / 32_768.0
        }),
        cpal::SampleFormat::U16 => build::<u16>(&device, &config, producer, err_cb, |s| {
            (f32::from(s) - 32_768.0) / 32_768.0
        }),
        other => {
            return Err(TrainingCaptureError::Stream(format!(
                "unsupported sample format: {other:?}"
            )))
        }
    }
    .map_err(|e| TrainingCaptureError::Stream(e.to_string()))?;
    stream
        .play()
        .map_err(|e| TrainingCaptureError::Stream(e.to_string()))?;
    Ok(OpenedInput {
        _stream: stream,
        consumer,
        sample_rate,
        channels,
    })
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    mut producer: rtrb::Producer<f32>,
    err_cb: impl FnMut(cpal::StreamError) + Send + 'static,
    convert: fn(T) -> f32,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: cpal::SizedSample + Send + 'static,
{
    use cpal::traits::DeviceTrait;
    device.build_input_stream(
        config,
        // ADR-009：回调内只做无锁拷贝；满了就丢（消费线程按 1 秒余量取，正常不会满）。
        move |data: &[T], _: &cpal::InputCallbackInfo| {
            for &s in data {
                let _ = producer.push(convert(s));
            }
        },
        err_cb,
        None,
    )
}

/// 消费线程：降混 → 重采样到 44.1 kHz → 累积 + 电平。
fn consume(
    mut input: OpenedInput,
    stop: &AtomicBool,
    lost: &AtomicBool,
    mut gain: LiveGain,
    on_level: &mut impl FnMut(Vec<u8>),
) -> Vec<f32> {
    const CHUNK: usize = 1024;
    let mut out = Vec::new();
    let mut meter = WaveformMeter::with_default_fps(TRAINING_SAMPLE_RATE);
    let channels = usize::from(input.channels.max(1));
    let mut resampler = (input.sample_rate != TRAINING_SAMPLE_RATE)
        .then(|| {
            SincFixedIn::<f32>::new(
                f64::from(TRAINING_SAMPLE_RATE) / f64::from(input.sample_rate),
                1.0,
                SincInterpolationParameters {
                    sinc_len: 128,
                    f_cutoff: 0.95,
                    interpolation: SincInterpolationType::Linear,
                    oversampling_factor: 128,
                    window: WindowFunction::BlackmanHarris2,
                },
                CHUNK,
                1,
            )
            .ok()
        })
        .flatten();
    let mut pending: Vec<f32> = Vec::with_capacity(CHUNK);
    let mut interleaved: Vec<f32> = Vec::new();
    loop {
        let finished = stop.load(Ordering::Acquire) || lost.load(Ordering::Acquire);
        let readable = input.consumer.slots();
        let aligned = readable - readable % channels;
        if aligned > 0 {
            if let Ok(chunk) = input.consumer.read_chunk(aligned) {
                let (a, b) = chunk.as_slices();
                interleaved.clear();
                interleaved.extend_from_slice(a);
                interleaved.extend_from_slice(b);
                chunk.commit_all();
                let mono = downmix_to_mono(&interleaved, input.channels);
                let before = out.len();
                match resampler.as_mut() {
                    None => out.extend_from_slice(&mono),
                    Some(resampler) => {
                        for s in mono {
                            pending.push(s);
                            if pending.len() == CHUNK {
                                if let Ok(produced) = resampler.process(&[&pending[..]], None) {
                                    out.extend_from_slice(&produced[0]);
                                }
                                pending.clear();
                            }
                        }
                    }
                }
                let frames = meter.push(&out[before..]);
                if !frames.is_empty() {
                    let shown: Vec<_> = frames.into_iter().map(|f| gain.push(f)).collect();
                    on_level(encode_meter_levels(&shown));
                }
            }
        } else if finished {
            break;
        } else {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    if let Some(resampler) = resampler.as_mut() {
        if !pending.is_empty() {
            pending.resize(CHUNK, 0.0);
            if let Ok(produced) = resampler.process(&[&pending[..]], None) {
                out.extend_from_slice(&produced[0]);
            }
        }
        // 去掉重采样器句首的固有延迟（静音），段首对齐真实起点。
        let delay = resampler.output_delay().min(out.len());
        out.drain(..delay);
    }
    out
}

/// 只收单段的供应商（ElevenLabs 以外的几家）：按顺序拼接（TDD-18 §4.2）。
#[must_use]
pub fn concat_segments(segments: &[Vec<i16>]) -> Vec<i16> {
    segments.iter().flatten().copied().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testsig::{noise, tone, Rng};

    /// 44.1 kHz 的 `ms` 毫秒。
    fn samples_for(ms: u64) -> usize {
        (ms * u64::from(TRAINING_SAMPLE_RATE) / 1_000) as usize
    }

    fn clean_speech(seconds: u64) -> Vec<f32> {
        let mut rng = Rng::new(7);
        let mut v = noise(&mut rng, -65.0, samples_for(500));
        v.extend(tone(-18.0, samples_for(seconds * 1_000), 0));
        v.extend(noise(&mut rng, -65.0, samples_for(500)));
        v
    }

    #[test]
    fn a_clean_take_counts_its_speech_and_raises_no_hint() {
        let analysis = analyze_segment(&clean_speech(6));
        assert!(
            (5_600..=6_200).contains(&analysis.voiced_ms),
            "有效语音应约等于 6 秒：{}",
            analysis.voiced_ms
        );
        assert!(analysis.duration_ms >= 6_900);
        assert!(analysis.hints.is_empty(), "{:?}", analysis.hints);
    }

    #[test]
    fn digital_silence_is_no_signal_but_a_quiet_room_is_not() {
        let zeros = analyze_segment(&vec![0.0; samples_for(3_000)]);
        assert_eq!(zeros.hints, vec![QualityHint::NoSignal]);
        assert!(zeros.no_signal());
        assert_eq!(zeros.gain_db, 0.0);
        assert!(zeros.calibration_line().contains("hints=[no_signal]"));
        // 极安静的房间（底噪 −85）也有信号；不到一个量化步的抖动才算没有。
        let mut rng = Rng::new(5);
        assert!(!analyze_segment(&noise(&mut rng, -85.0, samples_for(3_000))).no_signal());
        assert!(analyze_segment(&vec![NO_SIGNAL_PEAK * 0.5; samples_for(1_000)]).no_signal());
        assert!(!analyze_segment(&clean_speech(3)).no_signal());
    }

    #[test]
    fn short_pauses_keep_speech_continuous_and_a_real_pause_breaks_it() {
        // 20 ms 一帧：语音 2 秒、停 0.3 秒、语音 3 秒 = 一段 5.3 秒。
        let frames = |speech: bool, ms: u64| vec![speech; (ms / 20) as usize];
        let mut bridged = frames(false, 400);
        bridged.extend(frames(true, 2_000));
        bridged.extend(frames(false, 300));
        bridged.extend(frames(true, 3_000));
        bridged.extend(frames(false, 400));
        assert_eq!(longest_run_ms(&bridged, 20), 5_300);
        // 停半秒就断开：最长的是 3 秒那段。
        let mut broken = frames(true, 2_000);
        broken.extend(frames(false, CONTINUOUS_PAUSE_MS));
        broken.extend(frames(true, 3_000));
        assert_eq!(longest_run_ms(&broken, 20), 3_000);
        assert_eq!(longest_run_ms(&frames(false, 1_000), 20), 0);
        // 整段分析里，一口气说完的 6 秒就是一段。
        let analysis = analyze_segment(&clean_speech(6));
        assert!(
            (5_600..=6_200).contains(&analysis.longest_run_ms),
            "{}",
            analysis.longest_run_ms
        );
    }

    #[test]
    fn silence_is_not_voiced() {
        let mut rng = Rng::new(3);
        let analysis = analyze_segment(&noise(&mut rng, -60.0, samples_for(5_000)));
        assert!(
            analysis.voiced_ms < 500,
            "空白不算有效语音：{}",
            analysis.voiced_ms
        );
    }

    #[test]
    fn the_three_quality_hints_are_judged_against_the_noise_floor() {
        // 环境太吵：底噪 −30、语音 −18 → 只高 12 dB。
        let mut rng = Rng::new(9);
        let mut noisy = noise(&mut rng, -30.0, samples_for(800));
        let speech = tone(-18.0, samples_for(3_000), 0);
        let floor = noise(&mut rng, -30.0, samples_for(3_000));
        noisy.extend(speech.iter().zip(&floor).map(|(a, b)| a + b));
        assert!(analyze_segment(&noisy).hints.contains(&QualityHint::Noisy));

        // 离麦太远：底噪 −85、语音 −54（增益用满仍差 10 dB）。
        let mut far = noise(&mut rng, -85.0, samples_for(800));
        far.extend(tone(-54.0, samples_for(3_000), 0));
        let hints = analyze_segment(&far).hints;
        assert!(hints.contains(&QualityHint::TooFar), "{hints:?}");
        assert!(!hints.contains(&QualityHint::Noisy), "安静房间不报太吵");

        // 削波：一处连续 3 个满幅样本。
        let mut clipped = clean_speech(3);
        let at = samples_for(1_000);
        clipped[at..at + 3].copy_from_slice(&[1.0, 1.0, 1.0]);
        assert!(analyze_segment(&clipped)
            .hints
            .contains(&QualityHint::Clipped));
        // 两个满幅不算。
        assert!(!has_clipping(&[0.0, 1.0, 1.0, 0.0, -1.0, -1.0]));
        assert!(has_clipping(&[0.0, -1.0, -0.9995, -1.0]));
    }

    /// 底噪 −85、语音电平 `level` dBFS 的一段（信噪比足够，只看增益与远近）。
    fn take_at(level: f32) -> SegmentAnalysis {
        let mut rng = Rng::new(11);
        let mut v = noise(&mut rng, -85.0, samples_for(800));
        v.extend(tone(level, samples_for(3_000), 0));
        v.extend(noise(&mut rng, -85.0, samples_for(800)));
        analyze_segment(&v)
    }

    #[test]
    fn a_quiet_device_is_raised_to_the_target_and_raises_no_hint() {
        // 内置麦克风正常朗读距离的实测人声 −38：自动放大约 18 dB，不报离麦太远。
        let quiet = take_at(-38.0);
        assert!((quiet.gain_db - 18.0).abs() < 1.5, "{quiet:?}");
        assert!(quiet.hints.is_empty(), "{quiet:?}");
        // 已在目标附近：不放大；比目标还响：只放大不衰减。
        assert!(take_at(-20.0).gain_db.abs() < 1.5);
        assert_eq!(take_at(-12.0).gain_db, 0.0);
    }

    #[test]
    fn the_gain_stays_in_range_and_never_pushes_peaks_past_the_ceiling() {
        assert_eq!(auto_gain_db(None, -30.0), 0.0, "量不出人声不放大");
        assert_eq!(auto_gain_db(Some(-38.0), -30.0), 18.0);
        assert_eq!(auto_gain_db(Some(-60.0), -50.0), MAX_GAIN_DB, "夹在上限");
        assert_eq!(auto_gain_db(Some(-10.0), -2.0), 0.0, "不衰减");
        // 峰值离天花板只剩 9 dB：增益让位给峰值，不靠限幅。
        assert_eq!(auto_gain_db(Some(-40.0), -10.0), 9.0);

        let mut samples = vec![0.1, -0.25];
        apply_gain(&mut samples, 20.0 * 2f32.log10());
        assert!((samples[0] - 0.2).abs() < 1e-5 && (samples[1] + 0.5).abs() < 1e-5);
        let mut untouched = vec![0.3];
        apply_gain(&mut untouched, 0.0);
        assert_eq!(untouched, vec![0.3]);
    }

    #[test]
    fn too_far_means_out_of_the_gain_range() {
        // 用满 +24 后仍比目标低 6 dB 以上才算远：原始人声 −50 是界。
        assert!(beyond_gain_range(-51.0, MAX_GAIN_DB));
        assert!(!beyond_gain_range(-49.0, MAX_GAIN_DB));
        assert!(!beyond_gain_range(-60.0, 20.0), "增益被峰值卡住不是远");
        let far = take_at(-54.0);
        assert_eq!(far.gain_db, MAX_GAIN_DB);
        assert_eq!(far.hints, vec![QualityHint::TooFar], "{far:?}");
        // 原来按绝对门限 −42 会报的 −46 现在由增益补上，不报。
        assert!(take_at(-46.0).hints.is_empty());
    }

    #[test]
    fn the_live_gain_follows_the_speech_level_smoothly() {
        let frame = |rms_dbfs: f32, peak_dbfs: f32| crate::level::LevelFrame {
            rms: 10f32.powf(rms_dbfs / 20.0),
            peak: 10f32.powf(peak_dbfs / 20.0),
        };
        let fps = crate::level::DEFAULT_WAVEFORM_FPS;
        let mut live = LiveGain::new(fps, 0.0);
        for _ in 0..fps {
            live.push(frame(-70.0, -65.0));
        }
        assert_eq!(live.gain_db(), 0.0, "只有静默：不放大");
        let before = live.gain_db();
        live.push(frame(-38.0, -25.0));
        assert!(
            live.gain_db() - before <= 12.0 / fps as f32 + 1e-4,
            "每帧变化有上限"
        );
        for _ in 0..fps * 4 {
            live.push(frame(-38.0, -25.0));
        }
        assert!((live.gain_db() - 18.0).abs() < 0.5, "{}", live.gain_db());
        let shown = live.push(frame(-38.0, -25.0));
        assert!((dbfs(shown.rms) - (-38.0 + live.gain_db())).abs() < 0.1);

        // 起点接上一段：同一台设备开录就在位，越界的起点夹回范围内。
        assert_eq!(LiveGain::new(fps, 18.0).gain_db(), 18.0);
        assert_eq!(LiveGain::new(fps, 40.0).gain_db(), MAX_GAIN_DB);
    }

    #[test]
    fn weak_frames_do_not_drag_the_speech_level_down() {
        // 六成是轻辅音、气声一类的弱帧（−50），四成是元音（−38）：中位数落在弱帧上，
        // 较响一半的中位数仍落在元音上——定增益与判远近用后者。
        let mut frames: Vec<f32> = std::iter::repeat_n(-50.0, 60)
            .chain(std::iter::repeat_n(-38.0, 40))
            .collect();
        assert_eq!(median(&mut frames.clone()), Some(-50.0));
        assert_eq!(speech_level(&mut frames), Some(-38.0));
        assert_eq!(speech_level(&mut []), None);
    }

    #[test]
    fn the_level_zone_comes_from_the_far_judgement_and_the_clip_line() {
        let (low, high) = level_zone();
        assert_eq!(
            low,
            meter_byte(10f32.powf((TARGET_SPEECH_DBFS - FAR_SHORTFALL_DB) / 20.0)),
            "下沿 = 目标 − 6 dB，与电平帧同一量化"
        );
        assert_eq!(high, meter_byte(CLIP_LEVEL), "上沿是削波线");
        assert_eq!(high, 255);
        assert_eq!(meter_byte(0.0), 0);
        assert_eq!(meter_byte(1.0), 255);
        let frames = [crate::level::LevelFrame {
            peak: 1.0,
            rms: 10f32.powf(-3.0),
        }];
        assert_eq!(
            encode_meter_levels(&frames),
            vec![255, 0],
            "[peak, rms]，按 dB 刻度"
        );
    }

    #[test]
    fn the_calibration_line_carries_only_numbers_and_hints() {
        let analysis = take_at(-54.0);
        let line = analysis.calibration_line();
        for key in [
            "duration_s=",
            "voiced_s=",
            "longest_run_s=",
            "floor_p10_dbfs=",
            "speech_median_dbfs=",
            "speech_level_dbfs=",
            "peak_dbfs=",
            "gain_db=24.0",
            "hints=[too_far]",
        ] {
            assert!(line.contains(key), "{line}");
        }
        assert!(!line.contains('\n'));
        let levels = analysis.levels;
        assert!(
            (levels.speech_level.unwrap() + 54.0).abs() < 1.5,
            "{levels:?}"
        );
        assert!(levels.floor_p10.unwrap() < -75.0, "{levels:?}");
        assert!(
            (levels.peak + 51.0).abs() < 1.0,
            "正弦峰值比 RMS 高 3 dB：{levels:?}"
        );
    }

    #[test]
    fn the_wav_is_mono_16_bit_44k1_with_every_sample() {
        let pcm = vec![0i16, 1, -1, i16::MAX, i16::MIN];
        let bytes = wav_bytes(&pcm).unwrap();
        let reader = hound::WavReader::new(std::io::Cursor::new(&bytes)).unwrap();
        let spec = reader.spec();
        assert_eq!(spec.channels, 1);
        assert_eq!(spec.sample_rate, TRAINING_SAMPLE_RATE);
        assert_eq!(spec.bits_per_sample, 16);
        let back: Vec<i16> = reader.into_samples::<i16>().map(Result::unwrap).collect();
        assert_eq!(back, pcm);
        assert_eq!(to_s16(&[2.0, -2.0, 0.5]), vec![i16::MAX, -i16::MAX, 16_384]);
    }

    #[test]
    fn segments_concatenate_in_order_and_resampling_keeps_linear_length() {
        assert_eq!(
            concat_segments(&[vec![1, 2], vec![], vec![3]]),
            vec![1, 2, 3]
        );
        let one_second = vec![0.25f32; TRAINING_SAMPLE_RATE as usize];
        let at_24k = resample_mono(&one_second, TRAINING_SAMPLE_RATE, 24_000).unwrap();
        assert_eq!(at_24k.len(), 24_000);
        assert!(at_24k[12_000].abs() > 0.2, "中段保持幅度");
    }
}
