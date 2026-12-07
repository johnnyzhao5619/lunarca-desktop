/**
 * 发声相关的共用部分（试听、「说过的话」与会议分身共用）：提示文案、连接状态与输出设备选择。
 *
 * 判定全在 Rust（快照里的 `notice` / `lane` / `output_device`）；这里只按快照选文案、发设置命令（ADR-003）。
 */

import { useTranslation } from "react-i18next";

import { SelectBox } from "../../components/ui/SelectBox";
import { commands, type LaneState, type OutputDeviceDto, type SpeakNotice } from "../../ipc/bindings";

/** 「跟随系统默认」在输出设备设置里的取值。 */
const FOLLOW_DEFAULT = "";
const OUTPUT_DEVICE_KEY = "voice_clone.output_device";

/** 发声问题的文案键（原因 + 下一步，PRD-22-065）。 */
export function speakNoticeKey(notice: SpeakNotice): string {
  return `voiceClone.speak.notice.${notice}`;
}

/** 连接在准备、重建或排队时值得说一声；就绪不说。 */
export function laneKey(lane: LaneState | null): string | null {
  return lane === null || lane === "ready" ? null : `voiceClone.speak.lane.${lane}`;
}

/** 当前输出设备的显示名（空串 = 跟随系统默认）。 */
export function outputDeviceName(
  selected: string,
  devices: OutputDeviceDto[],
  followDefault: string,
): string {
  if (selected === FOLLOW_DEFAULT) return followDefault;
  return devices.find((device) => device.uid === selected)?.name ?? selected;
}

/**
 * 输出设备（PRD-22-035）：「跟随系统默认」或指定设备；指定的设备不在时 Rust 不播、不改用别的设备。
 * 写入设置后由调用方重取快照。
 */
export function OutputDeviceField({
  selected,
  devices,
  disabled,
  onChanged,
}: {
  selected: string;
  devices: OutputDeviceDto[];
  disabled: boolean;
  onChanged: () => void;
}) {
  const { t } = useTranslation("workspace");
  return (
    <label className="luna-voice-clone__field">
      <span>{t("voiceClone.speak.output.label")}</span>
      <SelectBox
        ariaLabel={t("voiceClone.speak.output.label")}
        value={selected}
        disabled={disabled}
        onChange={(event) =>
          void commands
            .setSetting(OUTPUT_DEVICE_KEY, { kind: "str", value: event.currentTarget.value })
            .then(onChanged)
        }
      >
        <option value={FOLLOW_DEFAULT}>{t("voiceClone.speak.output.follow_default")}</option>
        {devices.map((device) => (
          <option key={device.uid} value={device.uid}>
            {device.name}
          </option>
        ))}
      </SelectBox>
    </label>
  );
}
