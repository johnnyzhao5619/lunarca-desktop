//! 本机输出（语音克隆的合成音频播放）。事实源：TDD-02 §3.8、TDD-18 §6.4、ADR-009、ADR-180 ⑦。
//!
//! ```text
//! 网络 PCM s16le 24k ──► [播放工作线程] 解码 · rubato 重采样 · 声道铺开 ──► [rtrb ≤200 ms] ──► cpal 输出回调
//!                          ▲  可取消的源缓冲（余量都在这里）                    │ 读不到写静音
//!                          └──────── 原子游标 / 时间锚 / 静音确认 ◄──────────────┘
//! ```
//!
//! - **回调铁律（ADR-009）**：[`RenderCore::render`] 只从环形缓冲取样本、读写原子量；禁分配、
//!   加锁、IO、日志。静音标志置位时整块写零，并在同一次回调里丢弃全部可读样本（容量有界，
//!   仍是 wait-free；环形缓冲只有回调这一个消费者，清空只能在这一侧做）。
//! - **代次**：每句一个代次。停止先在调用线程置静音（不等工作线程），工作线程停止生产，再请求
//!   一次静音确认；回调确认时旧缓冲已全部丢弃，此后才启用新句（「旧缓冲隔离」）。
//! - **完成边界**：网络终帧只关生产端；设备消费完最后一个样本、并过了补偿后的播放时刻，才报
//!   本机完成（[`PlaybackEvent::Finished`]）。
//! - **时刻**：回调把「本块首样本的设备播放时刻」连同推入序号发布为时间锚；工作线程据此把任一
//!   样本换算成播放时刻，再加平台层查得的输出延迟（设备延迟 + 安全偏移 + 流延迟，cpal 不含）。
//!   出声、完成、实际播出前缀共用这一换算。
//!
//! 本模块的运行时部分（[`start_playback`]）需要真实输出设备，headless CI 只验编译；回调核心、
//! 时间锚与工作线程引擎（[`PlaybackEngine`]）都是纯逻辑，由测试以假设备逐块驱动。

use crate::level::{LevelFrame, WaveformMeter};
use rubato::{
    Resampler, SincFixedIn, SincInterpolationParameters, SincInterpolationType, WindowFunction,
};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// 网关下行的 Speak 音频采样率（TDD-18 §3.1：PCM s16le、24 kHz、单声道）。
pub const SPEAK_PCM_SAMPLE_RATE: u32 = 24_000;

/// 环形缓冲容量上限（毫秒，TDD-02 §3.8）：停止时已在环里的样本由回调一次丢弃，容量即停止后
/// 最坏的「已交给设备」量；其余余量留在可取消的工作线程缓冲里。
pub const PLAYBACK_RING_MAX_MS: u32 = 200;

/// 「有效非静音语音样本」的门限（s16 幅度，≈ −50 dBFS）。
///
/// > 假设：首个绝对值达到 −50 dBFS 的样本即视为出声（理由：TDD-18 §6.4 ④ 只要求以「首个有效
/// > 非静音语音样本」估算出声；供应商 PCM 句首是数字静音或极低电平的淡入，−50 dBFS 高于
/// > 重采样振铃与抖动噪声、又远低于语音起音；以真机回采校准）。
pub const AUDIBLE_THRESHOLD_S16: i16 = 104;

/// 重采样器每次处理的输入帧数（24 kHz 下 10 ms）。
const RESAMPLE_CHUNK: usize = 240;

/// 等待回调确认静音的上限：超时视为回调已停（设备失效），保持静音并上报设备丢失。
const MUTE_ACK_TIMEOUT: Duration = Duration::from_millis(500);

/// 环形缓冲容量（样本数，含全部声道交错），不超过 [`PLAYBACK_RING_MAX_MS`]。
#[must_use]
pub fn playback_ring_capacity(sample_rate: u32, channels: u16) -> usize {
    let per_ms = u64::from(sample_rate) * u64::from(channels.max(1));
    let samples = per_ms * u64::from(PLAYBACK_RING_MAX_MS) / 1_000;
    usize::try_from(samples).unwrap_or(usize::MAX).max(1)
}

/// 输出设备的实际格式（设备探测得到，不假设）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlaybackFormat {
    /// 设备采样率。
    pub sample_rate: u32,
    /// 设备声道数（交错）。
    pub channels: u16,
}

impl PlaybackFormat {
    fn duration_of(self, samples: u64) -> Duration {
        let per_sec = u64::from(self.sample_rate) * u64::from(self.channels.max(1));
        if per_sec == 0 {
            return Duration::ZERO;
        }
        Duration::from_nanos(
            u64::try_from(u128::from(samples) * 1_000_000_000 / u128::from(per_sec))
                .unwrap_or(u64::MAX),
        )
    }
}

/// 平台层查得的输出延迟（TDD-18 §6.4 ③）：CoreAudio 的设备延迟、安全偏移与流延迟，单位为
/// 设备帧。cpal 的回调时间戳不含这三项。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct OutputLatency {
    /// `kAudioDevicePropertyLatency`（输出作用域）。
    pub device_frames: u32,
    /// `kAudioDevicePropertySafetyOffset`（输出作用域）。
    pub safety_offset_frames: u32,
    /// `kAudioStreamPropertyLatency`（首条输出流）。
    pub stream_frames: u32,
    /// 设备标称采样率（换算帧 → 时长）。
    pub sample_rate: u32,
}

impl OutputLatency {
    /// 补偿时长；采样率未知（0）时按零补偿（平台查询失败的诚实降级）。
    #[must_use]
    pub fn compensation(self) -> Duration {
        if self.sample_rate == 0 {
            return Duration::ZERO;
        }
        let frames = u64::from(self.device_frames)
            + u64::from(self.safety_offset_frames)
            + u64::from(self.stream_frames);
        Duration::from_nanos(frames * 1_000_000_000 / u64::from(self.sample_rate))
    }
}

// ---------------------------------------------------------------------------------------------
// 回调与工作线程之间的共享原子状态
// ---------------------------------------------------------------------------------------------

/// 回调 ↔ 工作线程 ↔ 调用线程共享的原子状态（全部无锁）。
#[derive(Debug, Default)]
pub struct SharedRenderState {
    /// 静音：置位时回调整块写零并丢弃全部可读样本。
    muted: AtomicBool,
    /// 静音确认请求序号（工作线程递增）。
    mute_req: AtomicU64,
    /// 回调已确认的静音请求序号（确认时环形缓冲已清空）。
    mute_ack: AtomicU64,
    /// 最近一次进入静音时的已出环样本序号：此前的样本已真实播出，此后的被丢弃。
    drain_from: AtomicU64,
    /// 进入静音的次数（每次进入先写 `drain_from` 再加一）：工作线程据此判断「这一句开始之后
    /// 有没有发生过丢弃」，有就以 `drain_from` 截断已播出前缀。
    drain_episodes: AtomicU64,
    /// 已出环样本总数（含被丢弃的）。
    popped: AtomicU64,
    /// 时间锚 seqlock：奇数 = 回调正在写。
    anchor_seq: AtomicU64,
    /// 时间锚：本块首样本的出环序号。
    anchor_index: AtomicU64,
    /// 时间锚：本块首样本的设备播放时刻（距流起点纳秒，未补偿输出延迟）。
    anchor_play_ns: AtomicU64,
    /// 当前有效代次（调用线程停止时递增，迟到帧据此丢弃）。
    active_generation: AtomicU64,
    /// 设备失效（cpal 错误回调置位）。
    device_lost: AtomicBool,
}

/// 时间锚：出环序号 `index` 的样本在流起点后 `play_ns` 纳秒到达设备。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TimeAnchor {
    /// 样本出环序号（交错样本计）。
    pub index: u64,
    /// 设备播放时刻（距流起点纳秒，未补偿输出延迟）。
    pub play_ns: u64,
}

impl SharedRenderState {
    /// 立即静音并作废 `stopped` 及之前的全部代次（调用线程直接执行，不等工作线程）：此后
    /// 这些代次的 PCM 一律丢弃，只有更大的代次能再开始。
    pub fn silence_now(&self, stopped: u64) {
        self.muted.store(true, Ordering::Release);
        self.active_generation
            .fetch_max(stopped.saturating_add(1), Ordering::AcqRel);
    }

    /// 当前有效代次。
    #[must_use]
    pub fn active_generation(&self) -> u64 {
        self.active_generation.load(Ordering::Acquire)
    }

    /// 设备是否已失效。
    #[must_use]
    pub fn device_lost(&self) -> bool {
        self.device_lost.load(Ordering::Acquire)
    }

    /// 标记设备失效（cpal 错误回调调用：一次原子写，wait-free）。
    pub fn mark_device_lost(&self) {
        self.device_lost.store(true, Ordering::Release);
        self.muted.store(true, Ordering::Release);
    }

    fn request_mute_ack(&self) -> u64 {
        self.muted.store(true, Ordering::Release);
        self.mute_req.fetch_add(1, Ordering::AcqRel) + 1
    }

    fn mute_acked(&self, req: u64) -> bool {
        self.mute_ack.load(Ordering::Acquire) >= req
    }

    fn unmute(&self) {
        self.muted.store(false, Ordering::Release);
    }

    fn popped(&self) -> u64 {
        self.popped.load(Ordering::Acquire)
    }

    fn drain_episodes(&self) -> u64 {
        self.drain_episodes.load(Ordering::Acquire)
    }

    fn drain_from(&self) -> u64 {
        self.drain_from.load(Ordering::Acquire)
    }

    /// 读一致的时间锚（seqlock 读侧；回调尚未发布过锚时为 `None`）。
    #[must_use]
    pub fn anchor(&self) -> Option<TimeAnchor> {
        loop {
            let before = self.anchor_seq.load(Ordering::Acquire);
            if before == 0 {
                return None;
            }
            if before % 2 == 1 {
                std::hint::spin_loop();
                continue;
            }
            let index = self.anchor_index.load(Ordering::Acquire);
            let play_ns = self.anchor_play_ns.load(Ordering::Acquire);
            if self.anchor_seq.load(Ordering::Acquire) == before {
                return Some(TimeAnchor { index, play_ns });
            }
        }
    }

    fn publish_anchor(&self, index: u64, play_ns: u64) {
        // seqlock 写侧：单写者（回调），只有原子写，wait-free。
        self.anchor_seq.fetch_add(1, Ordering::AcqRel);
        self.anchor_index.store(index, Ordering::Release);
        self.anchor_play_ns.store(play_ns, Ordering::Release);
        self.anchor_seq.fetch_add(1, Ordering::AcqRel);
    }
}

// ---------------------------------------------------------------------------------------------
// 实时回调核心
// ---------------------------------------------------------------------------------------------

/// 输出回调的全部工作（ADR-009：只取样本、读写原子量；无分配、无锁、无 IO、无日志）。
pub struct RenderCore {
    consumer: rtrb::Consumer<f32>,
    shared: Arc<SharedRenderState>,
    /// 上一块是否静音（回调私有状态）：进入静音的那一块记丢弃边界。
    was_muted: bool,
}

impl RenderCore {
    /// 以环形缓冲消费端与共享状态构造。
    #[must_use]
    pub fn new(consumer: rtrb::Consumer<f32>, shared: Arc<SharedRenderState>) -> Self {
        Self {
            consumer,
            shared,
            was_muted: false,
        }
    }

    /// 填满一块设备输出。`play_ns` 是本块首样本的设备播放时刻（距流起点纳秒）。
    pub fn render(&mut self, out: &mut [f32], play_ns: u64) {
        let shared = &*self.shared;
        let popped_before = shared.popped.load(Ordering::Relaxed);
        if shared.muted.load(Ordering::Acquire) {
            out.fill(0.0);
            let readable = self.consumer.slots();
            if let Ok(chunk) = self.consumer.read_chunk(readable) {
                chunk.commit_all();
            }
            if !self.was_muted {
                // 进入静音的这一块：此前出环的都已真实播出，此后出环的全部丢弃。调用线程的
                // 先行静音不带确认请求，边界也必须在这里记，不能等工作线程来要。
                shared.drain_from.store(popped_before, Ordering::Release);
                shared.drain_episodes.fetch_add(1, Ordering::AcqRel);
                self.was_muted = true;
            }
            shared
                .popped
                .store(popped_before + readable as u64, Ordering::Release);
            let req = shared.mute_req.load(Ordering::Acquire);
            if shared.mute_ack.load(Ordering::Relaxed) < req {
                shared.mute_ack.store(req, Ordering::Release);
            }
            return;
        }
        self.was_muted = false;
        let take = self.consumer.slots().min(out.len());
        if let Ok(chunk) = self.consumer.read_chunk(take) {
            let (first, second) = chunk.as_slices();
            out[..first.len()].copy_from_slice(first);
            out[first.len()..first.len() + second.len()].copy_from_slice(second);
            chunk.commit_all();
        }
        out[take..].fill(0.0);
        if take > 0 {
            // 只为真正出环了样本的块发锚：全静音块若也发锚，句尾样本的反推时刻会随空转无限后移。
            shared.publish_anchor(popped_before, play_ns);
            shared
                .popped
                .store(popped_before + take as u64, Ordering::Release);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// 源 PCM → 设备格式
// ---------------------------------------------------------------------------------------------

/// 24 kHz 单声道 s16 → 设备采样率与声道布局的 f32 交错样本（每句一个，有状态）。
///
/// 重采样器的固有延迟在句首裁掉、句尾补零冲出，使设备帧与源样本线性对应：
/// 设备帧 `f` ↔ 源样本 `f × 24000 / 设备采样率`。
struct SpeechConverter {
    format: PlaybackFormat,
    resampler: Option<SincFixedIn<f32>>,
    pending_in: Vec<f32>,
    /// 句首仍需裁掉的重采样延迟帧。
    trim_frames: usize,
    /// 本句已送入的源样本数与已产出的设备帧数（用于句尾补齐到期望长度）。
    source_in: u64,
    frames_out: u64,
}

impl SpeechConverter {
    fn new(format: PlaybackFormat) -> Result<Self, PlaybackError> {
        let resampler = if format.sample_rate == SPEAK_PCM_SAMPLE_RATE {
            None
        } else {
            let params = SincInterpolationParameters {
                sinc_len: 128,
                f_cutoff: 0.95,
                interpolation: SincInterpolationType::Linear,
                oversampling_factor: 128,
                window: WindowFunction::BlackmanHarris2,
            };
            let ratio = f64::from(format.sample_rate) / f64::from(SPEAK_PCM_SAMPLE_RATE);
            Some(
                SincFixedIn::<f32>::new(ratio, 1.0, params, RESAMPLE_CHUNK, 1)
                    .map_err(|e| PlaybackError::Resample(e.to_string()))?,
            )
        };
        let trim_frames = resampler.as_ref().map_or(0, Resampler::output_delay);
        Ok(Self {
            format,
            resampler,
            pending_in: Vec::with_capacity(RESAMPLE_CHUNK),
            trim_frames,
            source_in: 0,
            frames_out: 0,
        })
    }

    /// 期望的设备帧总数（按源样本数线性换算）。
    fn expected_frames(&self) -> u64 {
        (u128::from(self.source_in) * u128::from(self.format.sample_rate))
            .div_ceil(u128::from(SPEAK_PCM_SAMPLE_RATE)) as u64
    }

    fn convert(&mut self, source: &[i16], out: &mut Vec<f32>) -> Result<(), PlaybackError> {
        self.source_in += source.len() as u64;
        let Some(resampler) = self.resampler.as_mut() else {
            for &s in source {
                push_frame(out, f32::from(s) / 32768.0, self.format.channels);
            }
            self.frames_out += source.len() as u64;
            return Ok(());
        };
        for &s in source {
            self.pending_in.push(f32::from(s) / 32768.0);
            if self.pending_in.len() == RESAMPLE_CHUNK {
                let produced = resampler
                    .process(&[&self.pending_in[..]], None)
                    .map_err(|e| PlaybackError::Resample(e.to_string()))?;
                self.pending_in.clear();
                FrameSink {
                    trim_frames: &mut self.trim_frames,
                    frames_out: &mut self.frames_out,
                    channels: self.format.channels,
                }
                .emit(&produced[0], out);
            }
        }
        Ok(())
    }

    /// 句尾：补零冲出重采样器残余，并截到期望帧数。
    fn finish(&mut self, out: &mut Vec<f32>) -> Result<(), PlaybackError> {
        let expected = self.expected_frames();
        if let Some(resampler) = self.resampler.as_mut() {
            let mut guard = 0;
            while self.frames_out < expected && guard < 64 {
                self.pending_in.resize(RESAMPLE_CHUNK, 0.0);
                let produced = resampler
                    .process(&[&self.pending_in[..]], None)
                    .map_err(|e| PlaybackError::Resample(e.to_string()))?;
                self.pending_in.clear();
                let mut frames = produced.into_iter().next().unwrap_or_default();
                let room = usize::try_from(expected - self.frames_out).unwrap_or(usize::MAX);
                let after_trim = frames.len().saturating_sub(self.trim_frames);
                if after_trim > room {
                    frames.truncate(self.trim_frames + room);
                }
                FrameSink {
                    trim_frames: &mut self.trim_frames,
                    frames_out: &mut self.frames_out,
                    channels: self.format.channels,
                }
                .emit(&frames, out);
                guard += 1;
            }
        }
        Ok(())
    }
}

/// 裁掉句首重采样延迟后，把单声道帧铺到设备声道。
struct FrameSink<'a> {
    trim_frames: &'a mut usize,
    frames_out: &'a mut u64,
    channels: u16,
}

impl FrameSink<'_> {
    fn emit(&mut self, frames: &[f32], out: &mut Vec<f32>) {
        let skip = (*self.trim_frames).min(frames.len());
        *self.trim_frames -= skip;
        for &v in &frames[skip..] {
            push_frame(out, v, self.channels);
        }
        *self.frames_out += (frames.len() - skip) as u64;
    }
}

/// 把 Speak 的源 PCM（24 kHz 单声道 s16）流式重采样到另一采样率的单声道 f32。
///
/// 与播放层同一个转换器：句首裁掉重采样延迟、句尾补零冲出，输出样本 `j` 恰好对应源样本
/// `j × 24000 / 目标采样率`。录音本人轨混入用它把实际播出前缀转到 16 kHz（TDD-18 §6.5）。
pub struct SpeakResampler {
    inner: SpeechConverter,
}

impl SpeakResampler {
    /// 以目标采样率构造（每句一个，有状态）。
    ///
    /// # Errors
    /// 重采样器构造失败。
    pub fn new(target_rate: u32) -> Result<Self, PlaybackError> {
        Ok(Self {
            inner: SpeechConverter::new(PlaybackFormat {
                sample_rate: target_rate,
                channels: 1,
            })?,
        })
    }

    /// 喂一段源样本，交出已可用的输出。
    ///
    /// # Errors
    /// 重采样失败。
    pub fn push(&mut self, pcm: &[i16]) -> Result<Vec<f32>, PlaybackError> {
        let mut out = Vec::new();
        self.inner.convert(pcm, &mut out)?;
        Ok(out)
    }

    /// 句尾：冲出残余并截到按源长度线性换算的总长。
    ///
    /// # Errors
    /// 重采样失败。
    pub fn finish(&mut self) -> Result<Vec<f32>, PlaybackError> {
        let mut out = Vec::new();
        self.inner.finish(&mut out)?;
        Ok(out)
    }
}

fn push_frame(out: &mut Vec<f32>, value: f32, channels: u16) {
    for _ in 0..channels.max(1) {
        out.push(value);
    }
}

// ---------------------------------------------------------------------------------------------
// 工作线程引擎（纯逻辑：命令进、事件出、按需向环形缓冲推样本）
// ---------------------------------------------------------------------------------------------

/// 播放错误（只带阶段与码，绝不含音频或正文——日志脱敏铁律）。
#[derive(Debug, thiserror::Error, Clone, PartialEq, Eq)]
pub enum PlaybackError {
    /// 指定的输出设备不在（不回落默认设备，TDD-02 §3.8）。
    #[error("the selected output device is unavailable")]
    DeviceUnavailable,
    /// 设备配置查询失败。
    #[error("output device configuration error: {0}")]
    Config(String),
    /// 构建输出流失败。
    #[error("failed to build the output stream: {0}")]
    BuildStream(String),
    /// 重采样失败。
    #[error("resample failed: {0}")]
    Resample(String),
}

/// 一句实际播出的前缀（源域：24 kHz 单声道 s16）。静音块、取消残余与未渲染样本都不在内。
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PlayedPrefix {
    /// 已播出的源样本。
    pub pcm: Vec<i16>,
    /// 首个样本的设备播放时刻（已补偿输出延迟）；一个样本也没播出时为 `None`。
    pub started_at: Option<Instant>,
}

/// 播放事件（工作线程 → 编排层；不经前端）。
#[derive(Clone, Debug, PartialEq)]
pub enum PlaybackEvent {
    /// 本句首个有效非静音样本的设备播放时刻（已补偿输出延迟，TDD-18 §6.4 ③④）。
    Audible {
        /// 代次。
        generation: u64,
        /// 设备出声时刻。
        at: Instant,
    },
    /// 本句正常播完：设备已消费最后一个样本，且已过补偿后的播放时刻。
    Finished {
        /// 代次。
        generation: u64,
        /// 最后一个样本的设备播放时刻。
        at: Instant,
        /// 实际播出的前缀（= 整句）。
        played: PlayedPrefix,
    },
    /// 本句被停止，旧缓冲已隔离（回调确认已丢弃全部残余）。
    Stopped {
        /// 代次。
        generation: u64,
        /// 实际播出的前缀。
        played: PlayedPrefix,
    },
    /// 一段刚被设备真实播出的前缀（源域：24 kHz 单声道 s16），按播放顺序逐块交出。
    ///
    /// 同一代次的各块首尾相接，拼起来恰好等于 [`Self::Finished`] / [`Self::Stopped`] 里的前缀：
    /// 静音丢弃的残余、未渲染样本都不在内。录音本人轨的数字混入用它（TDD-18 §6.5），越早交出
    /// 越能赶上录音侧的对齐窗口。
    Rendered {
        /// 代次。
        generation: u64,
        /// 本块首个样本的设备播放时刻（已补偿输出延迟）。
        started_at: Instant,
        /// 本块样本。
        pcm: Vec<i16>,
    },
    /// 输出电平（波形帧率节流，走二进制 Channel，ADR-011）。
    Level(LevelFrame),
    /// 设备失效：已静音，不切设备、不补播。
    DeviceLost,
}

/// 编排层 → 工作线程的命令。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaybackCommand {
    /// 开始一句（代次须单调递增）。
    Begin {
        /// 代次。
        generation: u64,
    },
    /// 本句的一段 PCM s16le 24 kHz 单声道字节（按网络二进制帧原样转交）。
    Pcm {
        /// 代次。
        generation: u64,
        /// 原始字节。
        bytes: Vec<u8>,
    },
    /// 网络终帧：只关生产端。
    End {
        /// 代次。
        generation: u64,
    },
    /// 停止该代次（调用线程已先行静音）。
    Stop {
        /// 代次。
        generation: u64,
    },
}

/// 当前句的生产与边界记录。
struct Utterance {
    generation: u64,
    converter: SpeechConverter,
    /// 尚未转换的源样本（可取消的余量都在这里）。
    source_pending: VecDeque<i16>,
    /// 已转换、尚未推入环的设备样本。
    device_pending: VecDeque<f32>,
    /// 奇数字节的残余（s16le 跨帧边界）。
    odd_byte: Option<u8>,
    /// 本句保留的源样本（用于前缀；只保留不丢）。
    source_all: Vec<i16>,
    /// 本句首个设备样本的推入序号。
    start_index: u64,
    /// 已推入环的设备样本数。
    pushed: u64,
    /// 首个有效非静音源样本的序号。
    first_audible_source: Option<u64>,
    audible_reported: bool,
    ended: bool,
    flushed: bool,
    /// 已经以 [`PlaybackEvent::Rendered`] 交出的源样本数。
    emitted_source: usize,
    /// 本句开始出声时回调已进入静音的次数（之后再变即发生了丢弃）。
    episodes_at_start: u64,
}

/// 已停止、等待回调确认丢弃残余的一句。
struct Isolation {
    generation: u64,
    /// 静音确认请求序号。
    req: u64,
    requested_at: Instant,
    /// 整句源样本（确认后按丢弃边界截成实际播出前缀）。
    source_all: Vec<i16>,
    /// 本句首个设备样本的推入序号与已推入数。
    start_index: u64,
    pushed: u64,
    /// 已经以 [`PlaybackEvent::Rendered`] 交出的源样本数。
    emitted_source: usize,
}

/// 工作线程引擎：命令进、事件出、按环形缓冲空位推样本。运行时由 [`start_playback`] 的拥有
/// 线程循环驱动；测试以假设备（直接调 [`RenderCore::render`]）逐块驱动。
pub struct PlaybackEngine {
    format: PlaybackFormat,
    producer: rtrb::Producer<f32>,
    shared: Arc<SharedRenderState>,
    epoch: Instant,
    latency: Duration,
    /// 推入环的设备样本总数（与回调的出环序号同一计数空间）。
    pushed_total: u64,
    current: Option<Utterance>,
    /// 等待旧缓冲隔离的停止；期间新句只缓冲、不推环、不解除静音。
    isolating: Option<Isolation>,
    /// 命令处理中产生、待下一次推进交出的事件。
    pending_events: Vec<PlaybackEvent>,
    meter: WaveformMeter,
    device_lost_reported: bool,
}

impl PlaybackEngine {
    /// 构造。`epoch` 是回调 `play_ns` 的时间零点；`latency` 是平台层查得的输出延迟补偿。
    #[must_use]
    pub fn new(
        format: PlaybackFormat,
        producer: rtrb::Producer<f32>,
        shared: Arc<SharedRenderState>,
        epoch: Instant,
        latency: Duration,
    ) -> Self {
        Self {
            format,
            producer,
            shared,
            epoch,
            latency,
            pushed_total: 0,
            current: None,
            isolating: None,
            pending_events: Vec::new(),
            meter: WaveformMeter::with_default_fps(SPEAK_PCM_SAMPLE_RATE),
            device_lost_reported: false,
        }
    }

    /// 是否空闲（无在播句、无待隔离的停止）。
    #[must_use]
    pub fn is_idle(&self) -> bool {
        self.current.is_none() && self.isolating.is_none()
    }

    /// 处理一条命令。
    ///
    /// # Errors
    /// 重采样失败时返回 [`PlaybackError::Resample`]。
    pub fn handle(&mut self, command: PlaybackCommand, now: Instant) -> Result<(), PlaybackError> {
        match command {
            PlaybackCommand::Begin { generation } => {
                if generation < self.shared.active_generation() {
                    return Ok(());
                }
                self.shared
                    .active_generation
                    .fetch_max(generation, Ordering::AcqRel);
                // 上一句尚未结束：先停它；新句立即建档，隔离完成前只缓冲。
                self.begin_isolation(now);
                self.start_utterance(generation)?;
            }
            PlaybackCommand::Pcm { generation, bytes } => {
                if let Some(u) = self.current.as_mut().filter(|u| u.generation == generation) {
                    if !u.ended {
                        append_pcm(u, &bytes);
                    }
                }
            }
            PlaybackCommand::End { generation } => {
                if let Some(u) = self.current.as_mut().filter(|u| u.generation == generation) {
                    u.ended = true;
                }
            }
            PlaybackCommand::Stop { generation } => {
                if self
                    .current
                    .as_ref()
                    .is_some_and(|u| u.generation == generation)
                {
                    self.begin_isolation(now);
                }
            }
        }
        Ok(())
    }

    fn start_utterance(&mut self, generation: u64) -> Result<(), PlaybackError> {
        if self.isolating.is_none() {
            self.shared.unmute();
        }
        self.meter = WaveformMeter::with_default_fps(SPEAK_PCM_SAMPLE_RATE);
        self.current = Some(Utterance {
            generation,
            converter: SpeechConverter::new(self.format)?,
            source_pending: VecDeque::new(),
            device_pending: VecDeque::new(),
            odd_byte: None,
            source_all: Vec::new(),
            start_index: self.pushed_total,
            pushed: 0,
            first_audible_source: None,
            audible_reported: false,
            ended: false,
            flushed: false,
            emitted_source: 0,
            episodes_at_start: self.shared.drain_episodes(),
        });
        Ok(())
    }

    /// 停止生产、请求静音确认；前缀待确认后按丢弃边界结算。
    fn begin_isolation(&mut self, now: Instant) {
        let Some(u) = self.current.take() else {
            return;
        };
        if self.isolating.is_some() {
            // 隔离期间建档的句子从未推过环：没有任何样本播出，直接报停。
            self.pending_events.push(PlaybackEvent::Stopped {
                generation: u.generation,
                played: PlayedPrefix::default(),
            });
            return;
        }
        let req = self.shared.request_mute_ack();
        self.isolating = Some(Isolation {
            generation: u.generation,
            req,
            requested_at: now,
            source_all: u.source_all,
            start_index: u.start_index,
            pushed: u.pushed,
            emitted_source: u.emitted_source,
        });
    }

    /// 推进：向环推样本、检查出声/完成/隔离。返回本轮事件。
    ///
    /// # Errors
    /// 重采样失败时返回 [`PlaybackError::Resample`]。
    pub fn pump(&mut self, now: Instant) -> Result<Vec<PlaybackEvent>, PlaybackError> {
        let mut events = std::mem::take(&mut self.pending_events);
        if self.shared.device_lost() {
            if !self.device_lost_reported {
                self.device_lost_reported = true;
                self.current = None;
                self.isolating = None;
                events.push(PlaybackEvent::DeviceLost);
            }
            return Ok(events);
        }
        self.pump_isolation(now, &mut events);
        if self.current.is_some() && self.isolating.is_none() {
            self.fill_ring(&mut events)?;
            self.check_progress(now, &mut events);
        }
        Ok(events)
    }

    fn pump_isolation(&mut self, now: Instant, events: &mut Vec<PlaybackEvent>) {
        let Some(iso) = self.isolating.as_ref() else {
            return;
        };
        if !self.shared.mute_acked(iso.req) {
            if now.duration_since(iso.requested_at) >= MUTE_ACK_TIMEOUT {
                // 回调不再运行：保持静音，按设备失效处理，绝不在未隔离时启用新句。
                self.shared.mark_device_lost();
            }
            return;
        }
        let Some(iso) = self.isolating.take() else {
            return;
        };
        // 丢弃边界之前出环的样本已真实播出；之后的（含停止后才推入的）全部被丢弃。
        let rendered = self
            .shared
            .drain_from()
            .saturating_sub(iso.start_index)
            .min(iso.pushed);
        let frames = rendered / u64::from(self.format.channels.max(1));
        let keep = usize::try_from(self.source_samples_for_frames(frames)).unwrap_or(usize::MAX);
        let mut pcm = iso.source_all;
        pcm.truncate(keep);
        if keep > iso.emitted_source {
            if let Some(started_at) = self.play_time_of(
                iso.start_index + self.device_index_of_source(iso.emitted_source as u64),
            ) {
                events.push(PlaybackEvent::Rendered {
                    generation: iso.generation,
                    started_at,
                    pcm: pcm[iso.emitted_source..].to_vec(),
                });
            }
        }
        let started_at = if rendered > 0 {
            self.play_time_of(iso.start_index)
        } else {
            None
        };
        events.push(PlaybackEvent::Stopped {
            generation: iso.generation,
            played: PlayedPrefix { pcm, started_at },
        });
        // 旧缓冲已隔离：在隔离期间建档的新句此刻才可出声。它的「开始时的静音次数」从这一刻算
        // ——隔离那一次静音发生在它出声之前，不是它的丢弃。
        let episodes = self.shared.drain_episodes();
        if let Some(u) = self.current.as_mut() {
            u.episodes_at_start = episodes;
            self.shared.unmute();
        }
    }

    /// 源样本序号 → 本句内的设备样本偏移（交错样本计）。
    fn device_index_of_source(&self, source: u64) -> u64 {
        let frame = (u128::from(source) * u128::from(self.format.sample_rate))
            .div_ceil(u128::from(SPEAK_PCM_SAMPLE_RATE)) as u64;
        frame * u64::from(self.format.channels.max(1))
    }

    /// 把当前句里新近真实播出的那段源样本交出去（[`PlaybackEvent::Rendered`]）。
    ///
    /// 先读出环序号、再读静音次数：回调进入静音时先写丢弃边界、再加次数、最后才更新出环序号，
    /// 于是只要读到的出环序号含了被丢弃的样本，就一定读得到变化了的次数，转而以丢弃边界截断。
    fn emit_rendered(&mut self, events: &mut Vec<PlaybackEvent>) {
        let popped = self.shared.popped();
        let episodes = self.shared.drain_episodes();
        let channels = u64::from(self.format.channels.max(1));
        let Some(u) = self.current.as_ref() else {
            return;
        };
        let limit = if episodes == u.episodes_at_start {
            popped
        } else {
            self.shared.drain_from()
        };
        let rendered = limit.saturating_sub(u.start_index).min(u.pushed);
        let frames = rendered / channels;
        let upto = usize::try_from(self.source_samples_for_frames(frames))
            .unwrap_or(usize::MAX)
            .min(u.source_all.len());
        if upto <= u.emitted_source {
            return;
        }
        let from = u.emitted_source;
        let Some(started_at) =
            self.play_time_of(u.start_index + self.device_index_of_source(from as u64))
        else {
            return;
        };
        let generation = u.generation;
        let pcm = u.source_all[from..upto].to_vec();
        if let Some(u) = self.current.as_mut() {
            u.emitted_source = upto;
        }
        events.push(PlaybackEvent::Rendered {
            generation,
            started_at,
            pcm,
        });
    }

    fn source_samples_for_frames(&self, frames: u64) -> u64 {
        u64::try_from(
            u128::from(frames) * u128::from(SPEAK_PCM_SAMPLE_RATE)
                / u128::from(self.format.sample_rate.max(1)),
        )
        .unwrap_or(u64::MAX)
    }

    fn fill_ring(&mut self, events: &mut Vec<PlaybackEvent>) -> Result<(), PlaybackError> {
        let Some(u) = self.current.as_mut() else {
            return Ok(());
        };
        let mut room = self.producer.slots();
        loop {
            // 先把已转换的设备样本推进环。
            let n = room.min(u.device_pending.len());
            if n > 0 {
                if let Ok(chunk) = self.producer.write_chunk_uninit(n) {
                    let written = chunk.fill_from_iter(u.device_pending.drain(..n));
                    u.pushed += written as u64;
                    self.pushed_total += written as u64;
                    room -= written;
                }
            }
            if room == 0 || !u.device_pending.is_empty() {
                break;
            }
            // 环还有空位：再转换一小块源样本（每次至多一个重采样块，余量留在源缓冲里）。
            if u.source_pending.is_empty() {
                if u.ended && !u.flushed {
                    let mut out = Vec::new();
                    u.converter.finish(&mut out)?;
                    u.device_pending.extend(out);
                    u.flushed = true;
                    continue;
                }
                break;
            }
            let take = u.source_pending.len().min(RESAMPLE_CHUNK);
            let block: Vec<i16> = u.source_pending.drain(..take).collect();
            let floats: Vec<f32> = block.iter().map(|&s| f32::from(s) / 32768.0).collect();
            for frame in self.meter.push(&floats) {
                events.push(PlaybackEvent::Level(frame));
            }
            let mut out = Vec::with_capacity(block.len() * 4);
            u.converter.convert(&block, &mut out)?;
            u.device_pending.extend(out);
        }
        Ok(())
    }

    fn check_progress(&mut self, now: Instant, events: &mut Vec<PlaybackEvent>) {
        let channels = u64::from(self.format.channels.max(1));
        let popped = self.shared.popped();
        let Some(u) = self.current.as_mut() else {
            return;
        };
        if u.generation < self.shared.active_generation() {
            // 调用线程已先行静音作废本句，停止命令尚在路上：回调可能已把样本整批丢弃，
            // 出环 ≠ 播出，不得据此报出声或完成。
            return;
        }
        if !u.audible_reported {
            if let Some(src) = u.first_audible_source {
                let frame = (u128::from(src) * u128::from(self.format.sample_rate))
                    .div_ceil(u128::from(SPEAK_PCM_SAMPLE_RATE)) as u64;
                let index = u.start_index + frame * channels;
                if popped > index && index < u.start_index + u.pushed {
                    let generation = u.generation;
                    u.audible_reported = true;
                    if let Some(at) = self.play_time_of(index) {
                        events.push(PlaybackEvent::Audible { generation, at });
                    }
                }
            }
        }
        self.emit_rendered(events);
        let Some(u) = self.current.as_ref() else {
            return;
        };
        let fully_produced =
            u.ended && u.flushed && u.source_pending.is_empty() && u.device_pending.is_empty();
        if !fully_produced {
            return;
        }
        let end = u.start_index + u.pushed;
        if popped < end {
            return;
        }
        let last = end.saturating_sub(1).max(u.start_index);
        let at = if u.pushed == 0 {
            Some(now)
        } else {
            self.play_time_of(last)
        };
        let Some(at) = at else {
            return;
        };
        if now < at {
            return;
        }
        let Some(u) = self.current.take() else {
            return;
        };
        let started_at = if u.pushed > 0 {
            self.play_time_of(u.start_index)
        } else {
            None
        };
        if u.source_all.len() > u.emitted_source {
            if let Some(tail_at) = self
                .play_time_of(u.start_index + self.device_index_of_source(u.emitted_source as u64))
            {
                events.push(PlaybackEvent::Rendered {
                    generation: u.generation,
                    started_at: tail_at,
                    pcm: u.source_all[u.emitted_source..].to_vec(),
                });
            }
        }
        events.push(PlaybackEvent::Finished {
            generation: u.generation,
            at,
            played: PlayedPrefix {
                pcm: u.source_all,
                started_at,
            },
        });
    }

    /// 推入序号 `index` 的样本的设备播放时刻（已补偿输出延迟）。
    ///
    /// 用最新时间锚线性换算。锚在样本之后（中间若有欠载补零）时反推会偏晚——偏保守：完成
    /// 只会晚报、不会早报。
    fn play_time_of(&self, index: u64) -> Option<Instant> {
        let anchor = self.shared.anchor()?;
        let base = self.epoch + Duration::from_nanos(anchor.play_ns) + self.latency;
        if index >= anchor.index {
            Some(base + self.format.duration_of(index - anchor.index))
        } else {
            base.checked_sub(self.format.duration_of(anchor.index - index))
        }
    }
}

fn append_pcm(u: &mut Utterance, bytes: &[u8]) {
    let mut iter = bytes.iter().copied();
    let mut next_pair = |odd: &mut Option<u8>| -> Option<i16> {
        let lo = match odd.take() {
            Some(lo) => lo,
            None => iter.next()?,
        };
        match iter.next() {
            Some(hi) => Some(i16::from_le_bytes([lo, hi])),
            None => {
                *odd = Some(lo);
                None
            }
        }
    };
    let mut odd = u.odd_byte.take();
    while let Some(sample) = next_pair(&mut odd) {
        if u.first_audible_source.is_none()
            && sample.unsigned_abs() >= AUDIBLE_THRESHOLD_S16.unsigned_abs()
        {
            u.first_audible_source = Some(u.source_all.len() as u64);
        }
        u.source_all.push(sample);
        u.source_pending.push_back(sample);
    }
    u.odd_byte = odd;
}

// ---------------------------------------------------------------------------------------------
// 运行时：cpal 输出流 + 拥有线程（需真实设备；headless CI 只验编译）
// ---------------------------------------------------------------------------------------------

/// 输出设备选择（TDD-18 §6.4 ①）。设备名由平台层从稳定 UID 解析而来。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputDeviceSelection {
    /// 跟随系统默认输出。
    SystemDefault,
    /// 指定设备（cpal 设备名）；不在即 [`PlaybackError::DeviceUnavailable`]，不回落默认。
    Named(String),
}

/// 播放配置。
#[derive(Clone, Debug)]
pub struct PlaybackConfig {
    /// 输出设备。
    pub device: OutputDeviceSelection,
    /// 平台层查得的输出延迟补偿（[`OutputLatency::compensation`]）。
    pub latency: Duration,
}

/// 运行中的输出流句柄：命令经通道交给拥有线程；停止在调用线程先行静音。
pub struct PlaybackHandle {
    commands: std::sync::mpsc::Sender<PlaybackCommand>,
    shared: Arc<SharedRenderState>,
    format: PlaybackFormat,
    thread: Option<std::thread::JoinHandle<()>>,
    shutdown: Arc<AtomicBool>,
}

impl PlaybackHandle {
    /// 设备实际格式。
    #[must_use]
    pub fn format(&self) -> PlaybackFormat {
        self.format
    }

    /// 发送一条命令（拥有线程已退出时静默丢弃：流已关闭，无从播放）。
    pub fn send(&self, command: PlaybackCommand) {
        let _ = self.commands.send(command);
    }

    /// 停止 `generation`：本线程立即静音并作废该代次，再交拥有线程隔离旧缓冲。
    pub fn stop(&self, generation: u64) {
        self.shared.silence_now(generation);
        self.send(PlaybackCommand::Stop { generation });
    }

    /// 关闭输出流（静音后释放设备）。
    pub fn close(mut self) {
        self.shutdown_now();
    }

    fn shutdown_now(&mut self) {
        self.shared.muted.store(true, Ordering::Release);
        self.shutdown.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for PlaybackHandle {
    fn drop(&mut self) {
        self.shutdown_now();
    }
}

/// 拥有线程的轮询周期：命令最长等这么久就推进一次（向环补样本、查完成）。
const OWNER_TICK: Duration = Duration::from_millis(5);

/// 打开输出流。事件经 `events` 交给编排层（含电平帧）。
///
/// cpal `Stream` 在部分平台非 `Send` 且 drop 即停（TDD-02 §3.1-D），故流在专用拥有线程内
/// 构建并持有，工作线程引擎也跑在这条线程上。
///
/// # Errors
/// 设备不在、配置查询或建流失败。
pub fn start_playback(
    config: &PlaybackConfig,
    events: std::sync::mpsc::Sender<PlaybackEvent>,
) -> Result<PlaybackHandle, PlaybackError> {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<PlaybackCommand>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<
        Result<(PlaybackFormat, Arc<SharedRenderState>), PlaybackError>,
    >();
    let shutdown = Arc::new(AtomicBool::new(false));
    let thread_shutdown = Arc::clone(&shutdown);
    let config = config.clone();
    let thread = std::thread::Builder::new()
        .name("luna-audio-playback".into())
        .spawn(move || owner_loop(&config, &cmd_rx, &events, &ready_tx, &thread_shutdown))
        .map_err(|e| PlaybackError::BuildStream(e.to_string()))?;
    match ready_rx.recv() {
        Ok(Ok((format, shared))) => Ok(PlaybackHandle {
            commands: cmd_tx,
            shared,
            format,
            thread: Some(thread),
            shutdown,
        }),
        Ok(Err(e)) => {
            let _ = thread.join();
            Err(e)
        }
        Err(_) => {
            let _ = thread.join();
            Err(PlaybackError::BuildStream("playback thread exited".into()))
        }
    }
}

fn owner_loop(
    config: &PlaybackConfig,
    commands: &std::sync::mpsc::Receiver<PlaybackCommand>,
    events: &std::sync::mpsc::Sender<PlaybackEvent>,
    ready: &std::sync::mpsc::Sender<
        Result<(PlaybackFormat, Arc<SharedRenderState>), PlaybackError>,
    >,
    shutdown: &AtomicBool,
) {
    let opened = match open_output_stream(&config.device) {
        Ok(opened) => opened,
        Err(e) => {
            let _ = ready.send(Err(e));
            return;
        }
    };
    let OpenedStream {
        stream,
        format,
        producer,
        shared,
        epoch,
    } = opened;
    let _ = ready.send(Ok((format, Arc::clone(&shared))));
    let mut engine = PlaybackEngine::new(format, producer, shared, epoch, config.latency);
    while !shutdown.load(Ordering::Acquire) {
        let now = Instant::now();
        match commands.recv_timeout(OWNER_TICK) {
            Ok(command) => {
                if engine.handle(command, now).is_err() {
                    break;
                }
                while let Ok(more) = commands.try_recv() {
                    if engine.handle(more, now).is_err() {
                        break;
                    }
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
        }
        match engine.pump(Instant::now()) {
            Ok(batch) => {
                for event in batch {
                    if events.send(event).is_err() {
                        return;
                    }
                }
            }
            Err(_) => break,
        }
    }
    drop(stream);
}

struct OpenedStream {
    stream: cpal::Stream,
    format: PlaybackFormat,
    producer: rtrb::Producer<f32>,
    shared: Arc<SharedRenderState>,
    epoch: Instant,
}

fn open_output_stream(selection: &OutputDeviceSelection) -> Result<OpenedStream, PlaybackError> {
    use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
    let host = cpal::default_host();
    let device = match selection {
        OutputDeviceSelection::SystemDefault => host
            .default_output_device()
            .ok_or(PlaybackError::DeviceUnavailable)?,
        OutputDeviceSelection::Named(name) => host
            .output_devices()
            .map_err(|e| PlaybackError::Config(e.to_string()))?
            .find(|d| d.name().is_ok_and(|n| &n == name))
            .ok_or(PlaybackError::DeviceUnavailable)?,
    };
    let supported = device
        .default_output_config()
        .map_err(|e| PlaybackError::Config(e.to_string()))?;
    if supported.sample_format() != cpal::SampleFormat::F32 {
        return Err(PlaybackError::Config(format!(
            "unsupported output sample format: {:?}",
            supported.sample_format()
        )));
    }
    let stream_config: cpal::StreamConfig = supported.into();
    let format = PlaybackFormat {
        sample_rate: stream_config.sample_rate.0,
        channels: stream_config.channels,
    };
    let (producer, consumer) =
        rtrb::RingBuffer::<f32>::new(playback_ring_capacity(format.sample_rate, format.channels));
    let shared = Arc::new(SharedRenderState::default());
    let mut core = RenderCore::new(consumer, Arc::clone(&shared));
    let epoch = Instant::now();
    let err_shared = Arc::clone(&shared);
    let stream = device
        .build_output_stream(
            &stream_config,
            move |data: &mut [f32], info: &cpal::OutputCallbackInfo| {
                // ADR-009：一次 `Instant::now` + 原子写是回调唯一许可的重操作（与采集锚点同口径）。
                let ts = info.timestamp();
                let ahead = ts.playback.duration_since(&ts.callback).unwrap_or_default();
                let play_ns =
                    u64::try_from((Instant::now() + ahead).duration_since(epoch).as_nanos())
                        .unwrap_or(u64::MAX);
                core.render(data, play_ns);
            },
            move |_err| err_shared.mark_device_lost(),
            None,
        )
        .map_err(|e| PlaybackError::BuildStream(e.to_string()))?;
    stream
        .play()
        .map_err(|e| PlaybackError::BuildStream(e.to_string()))?;
    Ok(OpenedStream {
        stream,
        format,
        producer,
        shared,
        epoch,
    })
}

/// 当前可用的输出设备名（cpal 阻塞调用，调用方放阻塞线程）。
#[must_use]
pub fn list_output_devices() -> Vec<String> {
    use cpal::traits::{DeviceTrait, HostTrait};
    cpal::default_host()
        .output_devices()
        .map(|devices| devices.filter_map(|d| d.name().ok()).collect())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MONO_24K: PlaybackFormat = PlaybackFormat {
        sample_rate: SPEAK_PCM_SAMPLE_RATE,
        channels: 1,
    };

    /// 假设备：持有回调核心，按固定块长逐块渲染，播放时刻按块推进。
    struct FakeDevice {
        core: RenderCore,
        block: usize,
        format: PlaybackFormat,
        next_play_ns: u64,
        output: Vec<f32>,
    }

    impl FakeDevice {
        fn tick(&mut self) -> Vec<f32> {
            let mut buf = vec![1.0f32; self.block];
            self.core.render(&mut buf, self.next_play_ns);
            self.next_play_ns += self.format.duration_of(self.block as u64).as_nanos() as u64;
            self.output.extend_from_slice(&buf);
            buf
        }
    }

    fn rig(format: PlaybackFormat, latency: Duration) -> (PlaybackEngine, FakeDevice, Instant) {
        let (producer, consumer) = rtrb::RingBuffer::<f32>::new(playback_ring_capacity(
            format.sample_rate,
            format.channels,
        ));
        let shared = Arc::new(SharedRenderState::default());
        let epoch = Instant::now();
        let engine = PlaybackEngine::new(format, producer, Arc::clone(&shared), epoch, latency);
        let device = FakeDevice {
            core: RenderCore::new(consumer, shared),
            // 10 ms 一块。
            block: (format.sample_rate as usize / 100) * format.channels as usize,
            format,
            next_play_ns: 0,
            output: Vec::new(),
        };
        (engine, device, epoch)
    }

    fn pcm_bytes(samples: &[i16]) -> Vec<u8> {
        samples.iter().flat_map(|s| s.to_le_bytes()).collect()
    }

    /// 一句：`lead` 个数字静音样本 + `body` 个恒定幅度样本。
    fn utterance(lead: usize, body: usize, amplitude: i16) -> Vec<i16> {
        let mut v = vec![0i16; lead];
        v.extend(std::iter::repeat_n(amplitude, body));
        v
    }

    fn drain_events(engine: &mut PlaybackEngine, now: Instant, sink: &mut Vec<PlaybackEvent>) {
        sink.extend(
            engine
                .pump(now)
                .unwrap()
                .into_iter()
                .filter(|e| !matches!(e, PlaybackEvent::Level(_))),
        );
    }

    #[test]
    fn ring_capacity_never_exceeds_200_ms() {
        assert_eq!(playback_ring_capacity(48_000, 2), 19_200);
        assert_eq!(playback_ring_capacity(44_100, 1), 8_820);
        assert_eq!(playback_ring_capacity(24_000, 1), 4_800);
        for (rate, ch) in [(48_000u32, 2u16), (44_100, 2), (96_000, 8), (16_000, 1)] {
            let cap = playback_ring_capacity(rate, ch) as u64;
            assert!(cap * 1_000 <= u64::from(rate) * u64::from(ch) * 200);
        }
    }

    #[test]
    fn latency_compensation_sums_device_safety_and_stream_frames() {
        let latency = OutputLatency {
            device_frames: 480,
            safety_offset_frames: 96,
            stream_frames: 384,
            sample_rate: 48_000,
        };
        assert_eq!(latency.compensation(), Duration::from_millis(20));
        assert_eq!(OutputLatency::default().compensation(), Duration::ZERO);
    }

    #[test]
    fn render_writes_silence_on_underrun_and_publishes_anchor_only_when_samples_left_the_ring() {
        let (mut producer, consumer) = rtrb::RingBuffer::<f32>::new(16);
        let shared = Arc::new(SharedRenderState::default());
        let mut core = RenderCore::new(consumer, Arc::clone(&shared));
        let mut out = [9.0f32; 8];
        core.render(&mut out, 1_000);
        assert_eq!(out, [0.0; 8]);
        assert_eq!(shared.anchor(), None, "全静音块不发锚");
        for v in [0.5f32, 0.25, 0.125] {
            producer.push(v).unwrap();
        }
        core.render(&mut out, 2_000);
        assert_eq!(&out[..3], &[0.5, 0.25, 0.125]);
        assert_eq!(&out[3..], &[0.0; 5]);
        assert_eq!(
            shared.anchor(),
            Some(TimeAnchor {
                index: 0,
                play_ns: 2_000
            })
        );
        core.render(&mut out, 3_000);
        assert_eq!(shared.anchor().unwrap().play_ns, 2_000, "空转块不得推后锚");
    }

    #[test]
    fn muted_callback_discards_every_readable_sample_at_once_and_acks() {
        let (mut producer, consumer) = rtrb::RingBuffer::<f32>::new(64);
        let shared = Arc::new(SharedRenderState::default());
        let mut core = RenderCore::new(consumer, Arc::clone(&shared));
        for _ in 0..40 {
            producer.push(0.5).unwrap();
        }
        let mut out = [9.0f32; 8];
        core.render(&mut out, 0);
        assert_eq!(shared.popped(), 8);
        let req = shared.request_mute_ack();
        assert!(!shared.mute_acked(req));
        core.render(&mut out, 1);
        assert_eq!(out, [0.0; 8], "静音块整块写零");
        assert_eq!(producer.slots(), 64, "一次回调丢弃全部可读样本");
        assert!(shared.mute_acked(req));
        assert_eq!(shared.drain_from(), 8, "丢弃边界 = 丢弃前的出环序号");
        assert_eq!(shared.popped(), 40);
    }

    /// 一句一帧音频都没收到就封口（上游没产出音频）：照样报完成（前缀为空、从不报出声），不让
    /// 上层一直停在「在说」。
    #[test]
    fn an_utterance_ended_without_any_audio_still_finishes() {
        let (mut engine, mut dev, epoch) = rig(MONO_24K, Duration::from_millis(30));
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, epoch)
            .unwrap();
        engine
            .handle(PlaybackCommand::End { generation: 1 }, epoch)
            .unwrap();
        let mut events = Vec::new();
        for _ in 0..4 {
            drain_events(&mut engine, epoch, &mut events);
            dev.tick();
        }
        let played = events
            .iter()
            .find_map(|e| match e {
                PlaybackEvent::Finished {
                    generation: 1,
                    played,
                    ..
                } => Some(played.clone()),
                _ => None,
            })
            .expect("没音频也要报完成");
        assert!(played.pcm.is_empty());
        assert!(!events
            .iter()
            .any(|e| matches!(e, PlaybackEvent::Audible { .. })));
    }

    #[test]
    fn plays_whole_utterance_and_reports_audible_and_finished_on_device_boundaries() {
        let latency = Duration::from_millis(30);
        let (mut engine, mut dev, epoch) = rig(MONO_24K, latency);
        let pcm = utterance(1_200, 4_800, 3_000);
        let bytes = pcm_bytes(&pcm);
        let now = epoch;
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, now)
            .unwrap();
        // 奇数字节切分：s16le 跨网络帧边界不得错位。
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: bytes[..1_001].to_vec(),
                },
                now,
            )
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: bytes[1_001..].to_vec(),
                },
                now,
            )
            .unwrap();
        engine
            .handle(PlaybackCommand::End { generation: 1 }, now)
            .unwrap();

        let mut events = Vec::new();
        // 整句 250 ms；推进 400 ms 的设备块，并让「现在」远在播放时刻之后。
        for _ in 0..40 {
            drain_events(&mut engine, now, &mut events);
            dev.tick();
        }
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, PlaybackEvent::Finished { .. })),
            "未过补偿后的播放时刻不得报完成"
        );
        let late = epoch + Duration::from_secs(5);
        drain_events(&mut engine, late, &mut events);

        let audible_at = events.iter().find_map(|e| match e {
            PlaybackEvent::Audible { generation: 1, at } => Some(*at),
            _ => None,
        });
        // 首个有效样本是源样本 1200 → 50 ms 处（假设备从 0 起播）+ 30 ms 输出延迟。
        assert_eq!(
            audible_at,
            Some(epoch + Duration::from_millis(50) + latency)
        );
        let (finished_at, played) = events
            .iter()
            .find_map(|e| match e {
                PlaybackEvent::Finished {
                    generation: 1,
                    at,
                    played,
                } => Some((*at, played.clone())),
                _ => None,
            })
            .expect("整句播完应报完成");
        // 最后一个样本（序号 5999）的播放时刻 + 输出延迟。
        assert_eq!(finished_at, epoch + MONO_24K.duration_of(5_999) + latency);
        assert_eq!(played.pcm, pcm, "正常播完的前缀 = 整句");
        assert_eq!(played.started_at, Some(epoch + latency));
        let rendered: Vec<i16> = dev.output[..pcm.len()]
            .iter()
            .map(|v| (v * 32768.0).round() as i16)
            .collect();
        assert_eq!(rendered, pcm, "直通格式逐样本一致");
        assert!(engine.is_idle());
    }

    #[test]
    fn stop_silences_within_one_callback_and_isolates_old_buffer_before_next_utterance() {
        let (mut engine, mut dev, epoch) = rig(MONO_24K, Duration::ZERO);
        let first = utterance(0, 24_000, 5_000); // 1 秒
        let now = epoch;
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, now)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: pcm_bytes(&first),
                },
                now,
            )
            .unwrap();
        let mut events = Vec::new();
        for _ in 0..10 {
            drain_events(&mut engine, now, &mut events);
            dev.tick();
        }
        // 100 ms 已播出；环里还压着不超过 200 ms。
        let shared = Arc::clone(&engine.shared);
        shared.silence_now(1);
        let after_stop = dev.tick();
        assert!(after_stop.iter().all(|&v| v == 0.0), "停止后的下一块即静音");
        let discarded = shared.popped() - shared.drain_from();
        assert!(
            discarded as usize <= playback_ring_capacity(24_000, 1),
            "停止时最多丢弃一环（≤200 ms）"
        );

        // 停止命令尚在路上时，引擎不得据出环序号报出声或完成。
        drain_events(&mut engine, now, &mut events);
        // 迟到帧（旧代次）与停止命令到达。
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: pcm_bytes(&[7_777; 2_400]),
                },
                now,
            )
            .unwrap();
        engine
            .handle(PlaybackCommand::Stop { generation: 1 }, now)
            .unwrap();
        // 新句在隔离完成前到达：必须等确认。
        let second = utterance(0, 2_400, -4_000);
        engine
            .handle(PlaybackCommand::Begin { generation: 2 }, now)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 2,
                    bytes: pcm_bytes(&second),
                },
                now,
            )
            .unwrap();
        engine
            .handle(PlaybackCommand::End { generation: 2 }, now)
            .unwrap();
        // 被拒的 Begin：代次 ≤ 已作废的不能再开始。
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, now)
            .unwrap();
        drain_events(&mut engine, now, &mut events);
        let output_before_ack = dev.output.len();
        dev.tick(); // 回调确认静音（此时尚无新句样本）
        for _ in 0..30 {
            drain_events(&mut engine, epoch + Duration::from_secs(9), &mut events);
            dev.tick();
        }
        drain_events(&mut engine, epoch + Duration::from_secs(9), &mut events);

        let stopped = events
            .iter()
            .find_map(|e| match e {
                PlaybackEvent::Stopped {
                    generation: 1,
                    played,
                } => Some(played.clone()),
                _ => None,
            })
            .expect("停止应在隔离后报告");
        assert_eq!(stopped.pcm.len(), 2_400, "前缀 = 停止前真实播出的 100 ms");
        assert!(stopped.pcm.iter().all(|&s| s == 5_000));
        assert!(
            !events
                .iter()
                .any(|e| matches!(e, PlaybackEvent::Finished { generation: 1, .. })),
            "被停的句子不得报完成"
        );
        assert!(events
            .iter()
            .any(|e| matches!(e, PlaybackEvent::Finished { generation: 2, .. })));
        // 停止之后设备上只出现新句的样本：旧句残余与迟到帧都没有。
        let after: Vec<i16> = dev.output[output_before_ack..]
            .iter()
            .map(|v| (v * 32768.0).round() as i16)
            .filter(|&s| s != 0)
            .collect();
        assert_eq!(after, second);
    }

    #[test]
    fn resampled_stereo_output_keeps_linear_length_and_reports_audible() {
        let format = PlaybackFormat {
            sample_rate: 48_000,
            channels: 2,
        };
        let (mut engine, mut dev, epoch) = rig(format, Duration::ZERO);
        let pcm = utterance(2_400, 7_200, 8_000); // 100 ms 静音 + 300 ms
        engine
            .handle(PlaybackCommand::Begin { generation: 7 }, epoch)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 7,
                    bytes: pcm_bytes(&pcm),
                },
                epoch,
            )
            .unwrap();
        engine
            .handle(PlaybackCommand::End { generation: 7 }, epoch)
            .unwrap();
        let mut events = Vec::new();
        for _ in 0..60 {
            drain_events(&mut engine, epoch, &mut events);
            dev.tick();
        }
        drain_events(&mut engine, epoch + Duration::from_secs(5), &mut events);
        let finished = events
            .iter()
            .find_map(|e| match e {
                PlaybackEvent::Finished { played, .. } => Some(played.clone()),
                _ => None,
            })
            .expect("应播完");
        assert_eq!(finished.pcm.len(), pcm.len());
        // 24k → 48k 立体声：设备样本 = 源样本 × 2 × 2。
        assert_eq!(engine.pushed_total, pcm.len() as u64 * 4);
        let audible = events
            .iter()
            .find_map(|e| match e {
                PlaybackEvent::Audible { at, .. } => Some(*at),
                _ => None,
            })
            .expect("应报出声");
        let offset = audible.duration_since(epoch);
        assert!(
            offset >= Duration::from_millis(95) && offset <= Duration::from_millis(105),
            "出声估算应落在静音前导之后（实得 {offset:?}）"
        );
        // 设备上左右声道一致。
        assert!(dev.output.chunks(2).all(|f| f[0] == f[1]));
    }

    /// 取出全部事件（含 `Rendered`，不含电平）。
    fn pump_all(engine: &mut PlaybackEngine, now: Instant, sink: &mut Vec<PlaybackEvent>) {
        sink.extend(
            engine
                .pump(now)
                .unwrap()
                .into_iter()
                .filter(|e| !matches!(e, PlaybackEvent::Level(_))),
        );
    }

    fn rendered_of(events: &[PlaybackEvent], generation: u64) -> (Vec<i16>, Option<Instant>) {
        let mut pcm = Vec::new();
        let mut first = None;
        for event in events {
            if let PlaybackEvent::Rendered {
                generation: g,
                started_at,
                pcm: chunk,
            } = event
            {
                if *g == generation {
                    first.get_or_insert(*started_at);
                    pcm.extend_from_slice(chunk);
                }
            }
        }
        (pcm, first)
    }

    /// 已播出前缀逐块交出：在设备播放过程中就陆续到达（不必等整句结束），拼起来恰好是整句，
    /// 首块时刻就是前缀的起播时刻（录音混入赶得上对齐窗口，TDD-18 §6.5）。
    #[test]
    fn rendered_chunks_arrive_during_playback_and_concatenate_to_the_finished_prefix() {
        let (mut engine, mut dev, epoch) = rig(MONO_24K, Duration::from_millis(20));
        let pcm = utterance(0, 12_000, 2_000); // 500 ms
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, epoch)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: pcm_bytes(&pcm),
                },
                epoch,
            )
            .unwrap();
        engine
            .handle(PlaybackCommand::End { generation: 1 }, epoch)
            .unwrap();
        let mut events = Vec::new();
        for _ in 0..20 {
            pump_all(&mut engine, epoch, &mut events);
            dev.tick();
        }
        let (midway, _) = rendered_of(&events, 1);
        assert!(
            !midway.is_empty() && midway.len() < pcm.len(),
            "播到一半时应已交出一部分（实得 {}）",
            midway.len()
        );
        for _ in 0..40 {
            pump_all(&mut engine, epoch, &mut events);
            dev.tick();
        }
        pump_all(&mut engine, epoch + Duration::from_secs(5), &mut events);
        let finished = events
            .iter()
            .find_map(|e| match e {
                PlaybackEvent::Finished { played, .. } => Some(played.clone()),
                _ => None,
            })
            .expect("应播完");
        let (all, first) = rendered_of(&events, 1);
        assert_eq!(all, finished.pcm);
        assert_eq!(first, finished.started_at);
    }

    /// 调用线程先行静音、停止命令还在路上时，增量前缀也不能把被丢弃的残余算作播出：
    /// 各块拼起来恰好等于 `Stopped` 的前缀。
    #[test]
    fn rendered_chunks_stop_at_the_discard_boundary() {
        let (mut engine, mut dev, epoch) = rig(MONO_24K, Duration::ZERO);
        let pcm = utterance(0, 24_000, 3_000);
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, epoch)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: pcm_bytes(&pcm),
                },
                epoch,
            )
            .unwrap();
        let mut events = Vec::new();
        for _ in 0..7 {
            pump_all(&mut engine, epoch, &mut events);
            dev.tick();
        }
        engine.shared.silence_now(1);
        dev.tick(); // 回调丢弃残余
                    // 停止命令到达前的推进：不得把丢弃的样本交出去。
        pump_all(&mut engine, epoch, &mut events);
        engine
            .handle(PlaybackCommand::Stop { generation: 1 }, epoch)
            .unwrap();
        for _ in 0..3 {
            pump_all(&mut engine, epoch, &mut events);
            dev.tick();
        }
        let stopped = events
            .iter()
            .find_map(|e| match e {
                PlaybackEvent::Stopped { played, .. } => Some(played.clone()),
                _ => None,
            })
            .expect("应报停止");
        assert_eq!(stopped.pcm.len(), 7 * 240, "七块 10 ms 真实播出");
        assert_eq!(rendered_of(&events, 1).0, stopped.pcm);
    }

    #[test]
    fn the_public_resampler_keeps_linear_length() {
        let mut resampler = SpeakResampler::new(16_000).unwrap();
        let mut out = resampler.push(&vec![1_000i16; 2_400]).unwrap();
        out.extend(resampler.push(&vec![1_000i16; 2_400]).unwrap());
        out.extend(resampler.finish().unwrap());
        assert_eq!(out.len(), 3_200, "4800 × 16/24");
    }

    #[test]
    fn utterance_stopped_while_waiting_for_isolation_reports_an_empty_prefix() {
        let (mut engine, mut dev, epoch) = rig(MONO_24K, Duration::ZERO);
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, epoch)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: pcm_bytes(&utterance(0, 2_400, 1_000)),
                },
                epoch,
            )
            .unwrap();
        let mut events = Vec::new();
        drain_events(&mut engine, epoch, &mut events);
        dev.tick();
        engine.shared.silence_now(1);
        engine
            .handle(PlaybackCommand::Stop { generation: 1 }, epoch)
            .unwrap();
        engine
            .handle(PlaybackCommand::Begin { generation: 2 }, epoch)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 2,
                    bytes: pcm_bytes(&utterance(0, 2_400, 2_000)),
                },
                epoch,
            )
            .unwrap();
        engine.shared.silence_now(2);
        engine
            .handle(PlaybackCommand::Stop { generation: 2 }, epoch)
            .unwrap();
        for _ in 0..5 {
            drain_events(&mut engine, epoch, &mut events);
            dev.tick();
        }
        assert!(events.contains(&PlaybackEvent::Stopped {
            generation: 2,
            played: PlayedPrefix::default(),
        }));
        assert!(events
            .iter()
            .any(|e| matches!(e, PlaybackEvent::Stopped { generation: 1, played } if played.pcm.len() == 240)));
        assert!(engine.is_idle());
        assert!(
            dev.output[240..].iter().all(|&v| v == 0.0),
            "两句都停后设备上只剩静音"
        );
    }

    #[test]
    fn unacknowledged_mute_is_treated_as_device_loss_and_never_unmutes() {
        let (mut engine, _dev, epoch) = rig(MONO_24K, Duration::ZERO);
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, epoch)
            .unwrap();
        engine.shared.silence_now(1);
        engine
            .handle(PlaybackCommand::Stop { generation: 1 }, epoch)
            .unwrap();
        engine
            .handle(PlaybackCommand::Begin { generation: 2 }, epoch)
            .unwrap();
        let mut events = Vec::new();
        drain_events(&mut engine, epoch + MUTE_ACK_TIMEOUT, &mut events);
        drain_events(&mut engine, epoch + MUTE_ACK_TIMEOUT, &mut events);
        assert_eq!(events, vec![PlaybackEvent::DeviceLost]);
        assert!(
            engine.shared.muted.load(Ordering::Acquire),
            "回调失联时保持静音"
        );
    }

    #[test]
    fn device_loss_reports_once_and_drops_the_utterance() {
        let (mut engine, _dev, epoch) = rig(MONO_24K, Duration::ZERO);
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, epoch)
            .unwrap();
        engine.shared.mark_device_lost();
        let mut events = Vec::new();
        drain_events(&mut engine, epoch, &mut events);
        drain_events(&mut engine, epoch, &mut events);
        assert_eq!(events, vec![PlaybackEvent::DeviceLost]);
        assert!(engine.is_idle());
    }

    #[test]
    fn levels_are_emitted_as_binary_level_frames() {
        let (mut engine, mut dev, epoch) = rig(MONO_24K, Duration::ZERO);
        engine
            .handle(PlaybackCommand::Begin { generation: 1 }, epoch)
            .unwrap();
        engine
            .handle(
                PlaybackCommand::Pcm {
                    generation: 1,
                    bytes: pcm_bytes(&utterance(0, 4_800, 16_000)),
                },
                epoch,
            )
            .unwrap();
        let mut levels = Vec::new();
        for _ in 0..5 {
            levels.extend(
                engine
                    .pump(epoch)
                    .unwrap()
                    .into_iter()
                    .filter_map(|e| match e {
                        PlaybackEvent::Level(frame) => Some(frame),
                        _ => None,
                    }),
            );
            dev.tick();
        }
        assert!(!levels.is_empty());
        assert!(levels.iter().all(|f| f.peak_byte() > 0));
        assert_eq!(crate::level::encode_levels(&levels).len(), levels.len() * 2);
    }
}
