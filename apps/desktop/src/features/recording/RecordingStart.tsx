/**
 * 录音页的主区（PRD-07-012）：一颗「开始录音」，下面是导入已有的音视频与这一场怎么录。
 *
 * 四个选项就是设置本身（记住上次的选择），与录音面板改的是同一份；录音进行中不在这里改，只给
 * 回到面板的路。最后一句说声音去哪儿转写，按此刻的实际去向写。
 */

import { useTranslation } from "react-i18next";
import { MicIcon, ShieldIcon } from "@lunarca/editor-core/Icon";
import { commands } from "../../ipc/bindings";
import { useComputeStatus } from "../../hooks/use-compute-status";
import { InPlaceSetting } from "../settings/InPlaceSetting";
import { TRANSLATE_TARGET_SETTING } from "../settings/language-options";
import { useSettingSpec } from "../settings/use-settings";
import { TranslateTargetSelect } from "./TranslateTargetSelect";

export interface RecordingStartProps {
  /** 已有一场录音开着：按钮改成回到面板，选项收起。 */
  active: boolean;
  /** 录音的全局快捷键（已格式化，空串 = 未设置）。 */
  shortcut: string;
  onStart: () => void;
  /** 只把录音面板显示出来。 */
  onReturn: () => void;
  /** 与侧栏「导入音视频」同一条导入。 */
  importing: boolean;
  onImport: () => void;
}

export function RecordingStart({ active, shortcut, onStart, onReturn, importing, onImport }: RecordingStartProps) {
  const { t } = useTranslation("workspace");
  const status = useComputeStatus();
  const source = useSettingSpec("recording.capture_source");
  const route = status?.routes.find((item) => item.capability === "transcription");
  const server = status?.location === "organization" ? "organization" : "official_cloud";
  const where = route && (route.location === "server" ? server : "device");
  const label = t(active ? "create.repairReturnToRecording" : "capture.startRecording");
  return (
    <section className="luna-recording-start" aria-label={t("workspace:nav.recording")}>
      <button type="button" className="luna-recording-start__button" onClick={active ? onReturn : onStart}>
        <span className="luna-recording-start__disc" data-active={active || undefined}>
          <MicIcon size={28} />
        </span>
        <span className="luna-recording-start__label">{label}</span>
        {shortcut && !active ? (
          <span className="luna-recording-start__shortcut" aria-hidden="true">
            {shortcut}
          </span>
        ) : null}
      </button>
      <button type="button" className="luna-btn luna-btn--secondary" disabled={importing} onClick={onImport}>
        {importing ? <span className="luna-spinner" aria-hidden="true" /> : null}
        {t("capture.importMedia")}
      </button>
      {active ? null : (
        <div className="luna-recording-start__options">
          <InPlaceSetting settingKey="recording.capture_source" />
          {/* 两路各说各的，各自识别：这时没有「一种语言」可选。 */}
          {source?.current_value.kind === "str" && source.current_value.value === "both" ? null : (
            <InPlaceSetting settingKey="realtime.transcribe_lang" />
          )}
          <InPlaceSetting settingKey="realtime.transcribe_enabled" />
          <TranslateWhileRecording />
        </div>
      )}
      {where && !active ? (
        <p className="luna-recording-start__where">
          <ShieldIcon size={14} />
          <span>{t(`capture.where.${where}`)}</span>
        </p>
      ) : null}
    </section>
  );
}

/** 「同时翻译成」：不翻译与目标语言是一个选择，写回开关与目标两个键。 */
function TranslateWhileRecording() {
  const { t } = useTranslation("workspace");
  const enabled = useSettingSpec("realtime.translate_enabled");
  const target = useSettingSpec(TRANSLATE_TARGET_SETTING);
  if (enabled?.current_value.kind !== "bool" || target?.current_value.kind !== "str") return null;
  return (
    <div className="luna-in-place-setting">
      <span className="luna-in-place-setting__label">{t("recording:option.translateTo")}</span>
      <TranslateTargetSelect
        value={enabled.current_value.value ? target.current_value.value : null}
        onChange={(lang) => {
          if (lang !== null) void commands.setSetting(TRANSLATE_TARGET_SETTING, { kind: "str", value: lang });
          void commands.setSetting("realtime.translate_enabled", { kind: "bool", value: lang !== null });
        }}
        noneLabel={t("recording:option.noTranslation")}
        ariaLabel={t("recording:option.translateTo")}
      />
    </div>
  );
}
