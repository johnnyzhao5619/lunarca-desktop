//! 输出设备查询（语音克隆播放的设备选择与延迟补偿）。事实源：TDD-18 §6.4 ①③、TDD-02 §3.8。
//!
//! - **稳定 UID**：设置里存 `kAudioDevicePropertyDeviceUID`，设备改名或重排不影响选择；
//!   cpal 0.15 只按名字找设备，这里把 UID 解析成当前名字交给 `luna_audio::playback`。
//! - **延迟补偿**：cpal 的回调时间戳不含设备延迟、安全偏移与流延迟，这里按输出作用域读
//!   `kAudioDevicePropertyLatency`、`kAudioDevicePropertySafetyOffset` 与首条输出流的
//!   `kAudioStreamPropertyLatency`，连同标称采样率交给播放层换算。
//!
//! 查询失败一律如实返回：设备不在就是不在（不回落默认设备）；延迟读不到按零补偿并由调用方
//! 记录降级，不猜一个值。

use super::coreaudio_hal::{
    fourcc, get_object_list, get_prop, read_cfstring_prop, AudioObjectId,
    AudioObjectPropertyAddress, SYSTEM_OBJECT,
};
use luna_audio::OutputLatency;

/// 一个可用输出设备。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputDeviceInfo {
    /// 稳定 UID（设置存这个）。
    pub uid: String,
    /// 当前显示名（= cpal 设备名）。
    pub name: String,
    /// 是否系统默认输出。
    pub is_default: bool,
}

/// 解析出的输出设备：交给播放层的名字与延迟。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedOutput {
    /// cpal 设备名。
    pub name: String,
    /// 输出延迟（读不到的分量为 0，采样率读不到则整体按零补偿）。
    pub latency: OutputLatency,
}

fn device_ids() -> Vec<AudioObjectId> {
    // kAudioHardwarePropertyDevices
    get_object_list(
        SYSTEM_OBJECT,
        &AudioObjectPropertyAddress::global(fourcc(b"dev#")),
    )
    .unwrap_or_default()
}

fn output_streams(device: AudioObjectId) -> Vec<AudioObjectId> {
    // kAudioDevicePropertyStreams（输出作用域）
    get_object_list(device, &AudioObjectPropertyAddress::output(fourcc(b"stm#")))
        .unwrap_or_default()
}

fn default_output_id() -> Option<AudioObjectId> {
    // kAudioHardwarePropertyDefaultOutputDevice
    get_prop::<AudioObjectId>(
        SYSTEM_OBJECT,
        &AudioObjectPropertyAddress::global(fourcc(b"dOut")),
    )
    .ok()
}

fn device_uid(device: AudioObjectId) -> Option<String> {
    // kAudioDevicePropertyDeviceUID
    read_cfstring_prop(device, fourcc(b"uid "))
        .ok()
        .map(|s| s.to_string())
}

fn device_name(device: AudioObjectId) -> Option<String> {
    // kAudioObjectPropertyName（cpal 取的也是它）
    read_cfstring_prop(device, fourcc(b"lnam"))
        .ok()
        .map(|s| s.to_string())
}

/// 当前全部输出设备（有输出流的设备）。
#[must_use]
pub fn list_output_devices() -> Vec<OutputDeviceInfo> {
    let default = default_output_id();
    device_ids()
        .into_iter()
        .filter(|&id| !output_streams(id).is_empty())
        .filter_map(|id| {
            Some(OutputDeviceInfo {
                uid: device_uid(id)?,
                name: device_name(id)?,
                is_default: Some(id) == default,
            })
        })
        .collect()
}

fn find_by_uid(uid: &str) -> Option<AudioObjectId> {
    device_ids()
        .into_iter()
        .filter(|&id| !output_streams(id).is_empty())
        .find(|&id| device_uid(id).as_deref() == Some(uid))
}

/// 读设备的输出延迟三项与标称采样率。
fn output_latency(device: AudioObjectId) -> OutputLatency {
    let device_frames =
        get_prop::<u32>(device, &AudioObjectPropertyAddress::output(fourcc(b"ltnc"))).unwrap_or(0);
    let safety_offset_frames =
        get_prop::<u32>(device, &AudioObjectPropertyAddress::output(fourcc(b"saft"))).unwrap_or(0);
    let stream_frames = output_streams(device)
        .first()
        .and_then(|&stream| {
            get_prop::<u32>(stream, &AudioObjectPropertyAddress::global(fourcc(b"ltnc"))).ok()
        })
        .unwrap_or(0);
    // kAudioDevicePropertyNominalSampleRate
    let sample_rate = get_prop::<f64>(device, &AudioObjectPropertyAddress::global(fourcc(b"nsrt")))
        .ok()
        .filter(|r| r.is_finite() && *r > 0.0 && *r <= f64::from(u32::MAX))
        .map_or(0, |r| r.round() as u32);
    OutputLatency {
        device_frames,
        safety_offset_frames,
        stream_frames,
        sample_rate,
    }
}

/// 读一个输出设备的归类事实（TDD-18 §6.5）：传输类型、内建数据源、首条输出流终端类型；
/// 聚合 / 多输出设备递归读全部活动子设备（读不出声道映射，偏保守地全部参与判定）。
fn device_facts(
    device: AudioObjectId,
    depth: u8,
) -> crate::voice_clone::mix_policy::OutputDeviceFacts {
    use crate::voice_clone::mix_policy::{DataSource, OutputDeviceFacts, Terminal, Transport};
    // kAudioDevicePropertyTransportType
    let transport =
        match get_prop::<u32>(device, &AudioObjectPropertyAddress::global(fourcc(b"tran"))) {
            Ok(t) if t == fourcc(b"bltn") => Transport::BuiltIn,
            Ok(t) if t == fourcc(b"virt") => Transport::Virtual,
            Ok(t) if t == fourcc(b"grup") => Transport::Aggregate,
            Ok(_) => Transport::External,
            Err(_) => Transport::Unknown,
        };
    // kAudioDevicePropertyDataSource（输出作用域）
    let data_source =
        match get_prop::<u32>(device, &AudioObjectPropertyAddress::output(fourcc(b"ssrc"))) {
            Ok(s) if s == fourcc(b"ispk") => DataSource::InternalSpeaker,
            Ok(s) if s == fourcc(b"hdpn") => DataSource::Headphones,
            _ => DataSource::Other,
        };
    // kAudioStreamPropertyTerminalType（首条输出流）：CoreAudio 四字码与 USB 终端类型码都可能出现。
    let terminal = output_streams(device)
        .first()
        .and_then(|&stream| {
            get_prop::<u32>(stream, &AudioObjectPropertyAddress::global(fourcc(b"term"))).ok()
        })
        .map_or(Terminal::Other, |code| match code {
            c if c == fourcc(b"spkr") || c == 0x0301 => Terminal::Speaker,
            c if c == fourcc(b"hdph") || c == 0x0302 || c == 0x0402 => Terminal::Headphones,
            _ => Terminal::Other,
        });
    // kAudioAggregateDevicePropertyActiveSubDeviceList；只下钻一层（聚合里再套聚合按判不了处理）。
    let aggregate = (transport == Transport::Aggregate).then(|| {
        if depth > 0 {
            return Vec::new();
        }
        get_object_list(device, &AudioObjectPropertyAddress::global(fourcc(b"agrp")))
            .unwrap_or_default()
            .into_iter()
            .filter(|&sub| !output_streams(sub).is_empty())
            .map(|sub| device_facts(sub, depth + 1))
            .collect()
    });
    OutputDeviceFacts {
        transport,
        data_source,
        terminal,
        monitoring: false,
        aggregate,
    }
}

/// 输出设备的归类事实：`None` = 跟随系统默认；`Some(uid)` = 指定设备，不在即 `None`。
#[must_use]
pub fn output_device_facts(
    uid: Option<&str>,
) -> Option<crate::voice_clone::mix_policy::OutputDeviceFacts> {
    let device = match uid {
        None => default_output_id()?,
        Some(uid) => find_by_uid(uid)?,
    };
    Some(device_facts(device, 0))
}

/// 按设置解析输出设备：`None` = 跟随系统默认；`Some(uid)` = 指定设备，不在即 `None`。
#[must_use]
pub fn resolve_output(uid: Option<&str>) -> Option<ResolvedOutput> {
    let device = match uid {
        None => default_output_id()?,
        Some(uid) => find_by_uid(uid)?,
    };
    Some(ResolvedOutput {
        name: device_name(device)?,
        latency: output_latency(device),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 真机与无声卡的 CI 都能跑：只验查询不崩、自洽（默认设备至多一个、UID 可回解析）。
    #[test]
    fn listing_and_resolution_are_self_consistent() {
        let devices = list_output_devices();
        assert!(devices.iter().filter(|d| d.is_default).count() <= 1);
        for device in &devices {
            let resolved = resolve_output(Some(&device.uid)).expect("列出的设备应能按 UID 解析");
            assert_eq!(resolved.name, device.name);
        }
        assert_eq!(resolve_output(Some("lunarca-test-no-such-device")), None);
        // 归类事实同样自洽：每个列出的设备都读得出，且归类不会崩。
        for device in &devices {
            let facts = output_device_facts(Some(&device.uid)).expect("列出的设备应能读出事实");
            let _ = crate::voice_clone::mix_policy::classify(&facts);
        }
        assert_eq!(
            output_device_facts(Some("lunarca-test-no-such-device")),
            None
        );
    }
}
