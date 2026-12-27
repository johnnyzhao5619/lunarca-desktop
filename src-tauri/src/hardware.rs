//! 设备算力检测与档位划分（PRD-14-010/011，TDD-04 §4）。
//!
//! 职责：按物理内存划分设备档位，并给出推荐的 whisper 档 + 对话模型（随包目录条目 id；映射单一
//! 来源在 [`crate::model_store`]）。档位推导为纯逻辑、headless 可单测；AI 页据此标出「推荐」与
//! 「内存不够」，防止低配设备下载跑不动的大模型。

use crate::cloud::ComputeLocation;
use crate::model_store::{recommended_asr_for, recommended_llm_for, DeviceTier};

const GIB: u64 = 1024 * 1024 * 1024;

/// 这台机器的内存与推荐模型。
#[derive(Debug, Clone)]
pub struct HardwareSummary {
    /// 物理内存字节数（f64 供 JS number 消费，字节数远不及 2^53）。
    pub memory_bytes: f64,
    /// 推荐的 LunaManaged whisper 模型 id。
    pub recommended_asr_model_id: &'static str,
    /// 推荐的对话模型（随包目录条目 id，如 `qwen3.5-2b-q8_0-gguf`）。服务端形态恒为最小兜底档，完全本机
    /// 形态才按设备性能推荐主力档。
    pub recommended_llm_model: String,
}

/// 按物理内存划分设备档位（纯逻辑，PRD-14-010）。
///
/// > 假设：以内存为唯一划档信号——<8GiB 低配、8–16GiB 标准、≥16GiB 高配（理由：Apple Silicon
/// > 统一内存下 RAM 同时约束 ASR/LLM 权重驻留，是"跑不跑得动"的第一瓶颈；核数/GPU 差异在同代
/// > 芯片内远小于内存差异，TDD-04 §4 亦以 RAM 为准入信号 `min_ram_gb`）。
#[must_use]
pub fn derive_tier(memory_bytes: u64) -> DeviceTier {
    if memory_bytes < 8 * GIB {
        DeviceTier::Low
    } else if memory_bytes < 16 * GIB {
        DeviceTier::Standard
    } else {
        DeviceTier::High
    }
}

/// 只取设备档位。给只关心「这台机器算哪一档」的调用方（如对话上下文上限）用，
/// 免得为一个枚举值把芯片型号、核数、系统版本全采一遍。
#[must_use]
pub fn probe_tier() -> DeviceTier {
    // 进程级缓存：内存总量在一次运行里不会变，而问它的地方不少。
    static TIER: std::sync::OnceLock<DeviceTier> = std::sync::OnceLock::new();
    *TIER.get_or_init(|| {
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        derive_tier(sys.total_memory())
    })
}

/// 采集本机内存，并给出**这一种算力落点下**的本机模型推荐。
///
/// 推荐吃 `location` 而不是只吃档位：算力在服务端时本机模型只是断线兜底，推荐档
/// 因此完全不同（见 [`recommended_asr_for`]）。此前这里只看硬件，于是一台连着服务端的
/// 高配机器仍被推荐下载 1.6GB 的大档——为一个但愿用不上的兜底。
#[must_use]
pub fn probe(location: ComputeLocation, second_pass: Option<&[String]>) -> HardwareSummary {
    let mut sys = sysinfo::System::new();
    sys.refresh_memory();
    let memory_bytes = sys.total_memory();
    let tier = derive_tier(memory_bytes);
    HardwareSummary {
        memory_bytes: memory_bytes as f64,
        recommended_asr_model_id: &recommended_asr_for(tier, location).id,
        recommended_llm_model: recommended_llm_for(tier, location, second_pass),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_thresholds_split_at_8_and_16_gib() {
        assert_eq!(derive_tier(4 * GIB), DeviceTier::Low);
        assert_eq!(derive_tier(8 * GIB - 1), DeviceTier::Low);
        assert_eq!(derive_tier(8 * GIB), DeviceTier::Standard);
        assert_eq!(derive_tier(16 * GIB - 1), DeviceTier::Standard);
        assert_eq!(derive_tier(16 * GIB), DeviceTier::High);
        assert_eq!(derive_tier(64 * GIB), DeviceTier::High);
    }

    /// 档位在一次运行里恒定：缓存过的答案与现采的必须一致，且反复问不改口。
    ///
    /// 这条同时是缓存的**正确性**判据——如果哪天有人把随运行变化的东西（可用内存、
    /// 电源状态）塞进 `derive_tier` 的输入，它会在这里以"两次结果不同"的形式现形。
    #[test]
    fn device_tier_is_stable_within_a_process() {
        let first = probe_tier();
        assert_eq!(first, probe_tier());
        let mut sys = sysinfo::System::new();
        sys.refresh_memory();
        assert_eq!(first, derive_tier(sys.total_memory()));
    }

    #[test]
    fn probe_returns_consistent_recommendation() {
        let summary = probe(ComputeLocation::OnDevice, None);
        assert!(summary.memory_bytes > 0.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let memory_bytes = summary.memory_bytes as u64;
        let tier = derive_tier(memory_bytes);
        assert_eq!(tier, probe_tier());
        assert_eq!(
            summary.recommended_asr_model_id,
            recommended_asr_for(tier, ComputeLocation::OnDevice).id
        );
        assert!(!summary.recommended_llm_model.is_empty());
    }

    /// 算力在服务端时推荐必须落到**内置 tiny**（下载量为零）——本机模型此时只是
    /// 断线兜底。这条断言拦的是「高配机器连着服务端，却被推荐下载 1.6GB 大档」。
    #[test]
    fn server_compute_recommends_the_bundled_fallback_not_a_big_download() {
        for location in [
            ComputeLocation::OfficialCloud,
            ComputeLocation::Organization,
        ] {
            let summary = probe(location, None);
            assert_eq!(
                summary.recommended_asr_model_id,
                crate::model_store::BUNDLED_WHISPER_ID,
                "{location:?} 下应推荐内置兜底档"
            );
        }
    }

    /// 反向：用户选了「完全在本机跑」时，档位推荐必须还在——否则产品质量被钉死在最低档。
    #[test]
    fn on_device_compute_still_recommends_by_tier() {
        for location in [ComputeLocation::OnDevice, ComputeLocation::StrictLocal] {
            let summary = probe(location, None);
            assert_eq!(
                summary.recommended_asr_model_id,
                crate::model_store::recommended_asr_for_tier(probe_tier()).id,
                "{location:?} 下应按设备档位推荐"
            );
            assert!(!summary.recommended_llm_model.is_empty());
        }
    }

    /// 算力在服务端、任务表没给二次翻译限定模型时，只推荐最小本机 LLM。
    #[test]
    fn server_compute_recommends_the_smallest_local_llm_fallback() {
        for location in [
            ComputeLocation::OfficialCloud,
            ComputeLocation::Organization,
        ] {
            assert_eq!(
                probe(location, None).recommended_llm_model,
                crate::model_store::recommended_llm_for_tier(DeviceTier::Low),
                "{location:?} 下必须只推荐最小本机兜底"
            );
        }
    }
}
