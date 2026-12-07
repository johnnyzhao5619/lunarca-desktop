/**
 * 会议分身浮窗（PRD-22-032 / 063 / 064）：当前稿（没有当前稿时是空白输入框）、「说出」「停止」、常用句、
 * 新稿计数与自动状态，外加当前输出设备（PRD-22-035）。非激活面板：点按钮与常用句不抢会议软件的焦点，
 * 点进编辑框才取得键盘输入。
 *
 * 不放重播：自动下一句说完才出下一句，在浮窗里重播会与出队争同一路输出，也容易在会上误播旧句
 * （PRD-22-042）；说过的句子到应用里的合成记录重播。显示与收起由 Rust 管（本场开始时出现、结束时收起）。
 */

import { useTranslation } from "react-i18next";

import { MinusIcon } from "@lunarca/editor-core/Icon";
import { HudSurface } from "../../components/ui/HudSurface";
import { IconButton } from "../../components/ui/IconButton";
import { usePanelTextEditing } from "../../hooks/use-panel-text-editing";
import { useWindowDrag } from "../../hooks/use-window-drag";
import { commands } from "../../ipc/bindings";
import { PhrasesMenu } from "./phrases";
import { outputDeviceName } from "./speak-shared";
import { ModeBar } from "./TwinPanel";
import { CurrentDraftEditor, shouldOfferStop, twinNoticeKey, useTwinSnapshot } from "./twin-shared";

export function TwinFloat() {
  const { t } = useTranslation("workspace");
  const { snapshot, apply } = useTwinSnapshot();
  const editing = usePanelTextEditing();
  const { onPointerDown: drag } = useWindowDrag();
  const collapse = () => void commands.voiceCloneTwinPanel(false).then(apply);

  const session = snapshot?.session;
  const current = session?.current ?? null;

  return (
    <HudSurface
      className="luna-voice-clone-float"
      aria-label={t("voiceClone.twin.float.title")}
      // 正文是可编辑的文本框：只由头部拖动（同速记）。
      dragRoot={false}
      onDismiss={collapse}
    >
      <header className="luna-voice-clone-float__header" onPointerDown={drag}>
        <span className="luna-voice-clone-float__title">{t("voiceClone.twin.float.title")}</span>
        {session ? (
          <span className="luna-voice-clone__hint">{t("voiceClone.twin.drafts.count", { count: session.drafts.length })}</span>
        ) : null}
        <IconButton
          label={t("voiceClone.twin.action.hide_panel")}
          icon={<MinusIcon />}
          density="hud"
          onClick={collapse}
        />
      </header>
      {snapshot === null || session === undefined ? null : snapshot.phase !== "active" ? (
        <p className="luna-voice-clone__hint">{t("voiceClone.twin.float.ended")}</p>
      ) : (
        <>
          <ModeBar snapshot={snapshot} apply={apply} />
          {current !== null ? (
            <CurrentDraftEditor
              key={current.draft_id}
              draft={current}
              blank={session.slot_free}
              apply={apply}
              editing={editing}
              rows={3}
            />
          ) : null}
          <PhrasesMenu canFill={session.slot_free} applyTwin={apply} />
          {session.slot_free && session.drafts.length > 0 ? (
            <div className="luna-voice-clone__actions">
              <span className="luna-voice-clone__hint">{t("voiceClone.twin.current.pick")}</span>
              <button
                type="button"
                className="luna-btn luna-btn--secondary luna-btn--sm"
                onClick={() => void commands.voiceCloneTwinSelect(null).then(apply)}
              >
                {t("voiceClone.twin.action.next")}
              </button>
            </div>
          ) : null}
          {shouldOfferStop(snapshot) ? (
            <button
              type="button"
              className="luna-btn luna-btn--secondary"
              onClick={() => void commands.voiceCloneTwinStop().then(apply)}
            >
              {t("voiceClone.twin.action.stop")}
            </button>
          ) : null}
          {session.notice !== null ? (
            <p className="luna-voice-clone__notice" role="alert">
              {t(twinNoticeKey(session.notice))}
            </p>
          ) : null}
          <p className="luna-voice-clone__hint">
            {t("voiceClone.twin.float.output", {
              device: outputDeviceName(
                snapshot.output_device,
                snapshot.output_devices,
                t("voiceClone.speak.output.follow_default"),
              ),
            })}
          </p>
        </>
      )}
    </HudSurface>
  );
}
