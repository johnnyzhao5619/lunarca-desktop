//! 录音本人轨要不要数字混入克隆声（TDD-18 §6.5、PRD-22-041）。纯判定，事实由平台层读出。
//!
//! 同一句只留一份：能确定麦克风拾不到这句（耳机、虚拟设备），或拾到的会被回声消除按播放参考消掉，
//! 或麦克风轨本就静音时，才数字混入；其余情况由麦克风拾到的外放声记录，界面说明这一点。
//! 判不了的一律按外放——宁可少一份数字混入，不留两份。

/// 输出设备的类别。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OutputRoute {
    /// 耳机口或确认的耳机 / 耳麦终端。
    Headphones,
    /// 内建扬声器或确认带扬声器终端的设备。
    Speaker,
    /// 虚拟设备（没有声学路径）。
    Virtual,
    /// 无法判定（按外放处理）。
    Undetermined,
}

/// 设备的传输类型（CoreAudio `kAudioDevicePropertyTransportType` 的归并）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Transport {
    /// 内建。
    BuiltIn,
    /// 虚拟。
    Virtual,
    /// 聚合设备。
    Aggregate,
    /// 蓝牙、USB、HDMI、AirPlay 等外接设备。
    External,
    /// 读不到。
    Unknown,
}

/// 内建输出的数据源（`kAudioDevicePropertyDataSource`）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DataSource {
    /// 内建扬声器（`ispk`）。
    InternalSpeaker,
    /// 耳机口（`hdpn`）。
    Headphones,
    /// 其他或读不到。
    Other,
}

/// 输出流的终端类型（`kAudioStreamPropertyTerminalType` 的归并）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Terminal {
    /// 扬声器类终端。
    Speaker,
    /// 耳机或耳麦。
    Headphones,
    /// 其他或读不到。
    Other,
}

/// 一个输出设备的事实（平台层读出，测试可直接构造）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputDeviceFacts {
    /// 传输类型。
    pub transport: Transport,
    /// 内建设备的数据源。
    pub data_source: DataSource,
    /// 首条输出流的终端类型。
    pub terminal: Terminal,
    /// 虚拟设备是否带监听回放（读不到 = `false`，见模块末的假设）。
    pub monitoring: bool,
    /// 聚合或多输出设备参与判定的子设备：多输出取全部子设备，聚合设备取承载 Speak 输出声道的
    /// 那些。平台层读不出声道映射时取全部活动子设备——只会多判外放、少数字混入，不会留两份。
    pub aggregate: Option<Vec<OutputDeviceFacts>>,
}

/// 按 TDD-18 §6.5 的四类归类。
#[must_use]
pub fn classify(facts: &OutputDeviceFacts) -> OutputRoute {
    if let Some(subs) = &facts.aggregate {
        if subs.is_empty() {
            return OutputRoute::Undetermined;
        }
        let routes: Vec<OutputRoute> = subs.iter().map(classify).collect();
        // 任一子设备为外放（或判不了）即整体按外放；全部为虚拟或耳机才可能数字混入。
        if routes
            .iter()
            .any(|r| matches!(r, OutputRoute::Speaker | OutputRoute::Undetermined))
        {
            return OutputRoute::Speaker;
        }
        return if routes.iter().all(|r| *r == OutputRoute::Virtual) {
            OutputRoute::Virtual
        } else {
            OutputRoute::Headphones
        };
    }
    match facts.transport {
        // 带监听回放的虚拟设备有声学路径，归入无法判定。
        Transport::Virtual if facts.monitoring => OutputRoute::Undetermined,
        Transport::Virtual => OutputRoute::Virtual,
        Transport::BuiltIn => match facts.data_source {
            DataSource::Headphones => OutputRoute::Headphones,
            // 无数据源属性的内建输出（无耳机口机型）也是扬声器。
            DataSource::InternalSpeaker | DataSource::Other => OutputRoute::Speaker,
        },
        Transport::External | Transport::Unknown | Transport::Aggregate => match facts.terminal {
            Terminal::Headphones => OutputRoute::Headphones,
            Terminal::Speaker => OutputRoute::Speaker,
            Terminal::Other => OutputRoute::Undetermined,
        },
    }
}

/// 麦克风侧的回声消除有没有本机实际播出的克隆声作参考。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EchoReference {
    /// 没有（仅麦原始采集）。
    None,
    /// 双轨档的系统级语音处理（VPIO）。
    Vpio {
        /// Speak 走的是系统默认输出（VPIO 的参考只覆盖默认设备）。
        speak_on_default_output: bool,
    },
}

/// VPIO 的「其他音频」回声参考覆盖本进程输出到默认设备的声音——这是 TDD-18 §6.9 的假设，
/// 须经真机外放证实。未证实前不据它数字混入（外放时由麦克风拾音记录）。
pub const VPIO_REFERENCE_VERIFIED: bool = false;

/// 本人轨的处置。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnTrackMix {
    /// 数字混入实际播出的 PCM。
    Digital,
    /// 不数字混入：由麦克风拾到的外放声记录，界面说明。
    Acoustic,
}

/// 只对会议录音生效（提词器跟读与语音输入不混入）。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordingKind {
    /// 会议录音（有麦克风轨）。
    Meeting,
    /// 只录系统轨：不写本人语音。
    SystemOnly,
}

/// 判定。`None` = 这类录音不混入（也不说明）。
#[must_use]
pub fn decide(
    kind: RecordingKind,
    route: OutputRoute,
    echo: EchoReference,
    mic_muted: bool,
) -> Option<OwnTrackMix> {
    if kind == RecordingKind::SystemOnly {
        return None;
    }
    let echo_covers_playback = match echo {
        EchoReference::None => false,
        EchoReference::Vpio {
            speak_on_default_output,
        } => speak_on_default_output && VPIO_REFERENCE_VERIFIED,
    };
    let silent_path = matches!(route, OutputRoute::Headphones | OutputRoute::Virtual);
    Some(if silent_path || echo_covers_playback || mic_muted {
        OwnTrackMix::Digital
    } else {
        OwnTrackMix::Acoustic
    })
}

// > 假设：虚拟设备的「监听回放」读不到时按不带监听处理（理由：CoreAudio 没有通用属性描述
// > 第三方虚拟设备是否把声音再送到扬声器；TDD-18 §8 把「带监听回放的虚拟设备识别」列为真机
// > 核验项，结论出来前不猜）。

#[cfg(test)]
mod tests {
    use super::*;

    fn device(transport: Transport) -> OutputDeviceFacts {
        OutputDeviceFacts {
            transport,
            data_source: DataSource::Other,
            terminal: Terminal::Other,
            monitoring: false,
            aggregate: None,
        }
    }

    fn builtin(source: DataSource) -> OutputDeviceFacts {
        OutputDeviceFacts {
            data_source: source,
            ..device(Transport::BuiltIn)
        }
    }

    fn external(terminal: Terminal) -> OutputDeviceFacts {
        OutputDeviceFacts {
            terminal,
            ..device(Transport::External)
        }
    }

    fn aggregate(subs: Vec<OutputDeviceFacts>) -> OutputDeviceFacts {
        OutputDeviceFacts {
            aggregate: Some(subs),
            ..device(Transport::Aggregate)
        }
    }

    #[test]
    fn single_devices_fall_into_the_four_classes() {
        assert_eq!(
            classify(&builtin(DataSource::Headphones)),
            OutputRoute::Headphones
        );
        assert_eq!(
            classify(&builtin(DataSource::InternalSpeaker)),
            OutputRoute::Speaker
        );
        assert_eq!(classify(&builtin(DataSource::Other)), OutputRoute::Speaker);
        assert_eq!(classify(&device(Transport::Virtual)), OutputRoute::Virtual);
        let monitoring = OutputDeviceFacts {
            monitoring: true,
            ..device(Transport::Virtual)
        };
        assert_eq!(classify(&monitoring), OutputRoute::Undetermined);
        assert_eq!(
            classify(&external(Terminal::Headphones)),
            OutputRoute::Headphones
        );
        assert_eq!(classify(&external(Terminal::Speaker)), OutputRoute::Speaker);
        assert_eq!(
            classify(&external(Terminal::Other)),
            OutputRoute::Undetermined
        );
        assert_eq!(
            classify(&device(Transport::Unknown)),
            OutputRoute::Undetermined
        );
    }

    #[test]
    fn aggregates_are_judged_by_every_participating_sub_device() {
        // 扬声器 + 虚拟设备的多输出组合：任一外放即整体外放。
        let speaker_plus_virtual = aggregate(vec![
            builtin(DataSource::InternalSpeaker),
            device(Transport::Virtual),
        ]);
        assert_eq!(classify(&speaker_plus_virtual), OutputRoute::Speaker);
        // 全部虚拟 → 虚拟；虚拟 + 耳机 → 耳机（都没有声学外放路径）。
        assert_eq!(
            classify(&aggregate(vec![
                device(Transport::Virtual),
                device(Transport::Virtual)
            ])),
            OutputRoute::Virtual
        );
        assert_eq!(
            classify(&aggregate(vec![
                device(Transport::Virtual),
                builtin(DataSource::Headphones)
            ])),
            OutputRoute::Headphones
        );
        // 判不了的子设备同样按外放。
        assert_eq!(
            classify(&aggregate(vec![
                device(Transport::Virtual),
                external(Terminal::Other)
            ])),
            OutputRoute::Speaker
        );
        assert_eq!(classify(&aggregate(vec![])), OutputRoute::Undetermined);
    }

    #[test]
    fn the_own_track_keeps_exactly_one_copy_of_each_sentence() {
        use OwnTrackMix::{Acoustic, Digital};
        let meeting = RecordingKind::Meeting;
        let no_echo = EchoReference::None;
        assert_eq!(
            decide(meeting, OutputRoute::Headphones, no_echo, false),
            Some(Digital)
        );
        assert_eq!(
            decide(meeting, OutputRoute::Virtual, no_echo, false),
            Some(Digital)
        );
        assert_eq!(
            decide(meeting, OutputRoute::Speaker, no_echo, false),
            Some(Acoustic)
        );
        assert_eq!(
            decide(meeting, OutputRoute::Undetermined, no_echo, false),
            Some(Acoustic)
        );
        // 麦克风轨静音：麦克风什么都不录，只能数字混入。
        assert_eq!(
            decide(meeting, OutputRoute::Speaker, no_echo, true),
            Some(Digital)
        );
        // VPIO 参考覆盖默认输出的假设未经真机证实：外放仍不数字混入。
        let vpio_default = EchoReference::Vpio {
            speak_on_default_output: true,
        };
        assert_eq!(
            decide(meeting, OutputRoute::Speaker, vpio_default, false),
            Some(Acoustic)
        );
        // 只录系统轨：不写本人语音。
        assert_eq!(
            decide(
                RecordingKind::SystemOnly,
                OutputRoute::Headphones,
                no_echo,
                false
            ),
            None
        );
    }
}
