/**
 * 录制页签（ADR-165 ⑧ / PRD-19-039）：开录前在这里看一眼，再交给提词器。
 *
 * - **开录前检查**：跟读要麦克风与实时转写。判定与修复和「新建」的语音速记是同一套
 *   （`creator_recording_check` 复用 `create_actions` 的判定，修复走 `runCreateActionRepair`），
 *   这一行只说缺什么。
 * - **主按钮**：缺的能补，就是去补它的那一步；都就绪才是「开始跟读」——打开提词器并直接开跟读
 *   （`teleprompter_open(path, true)`）。不跟读时也可只打开提词器手动滚动。
 * - **重来标记**：脚本里已写回的 `> [!retake]`（`creator_script_retakes`），点一条回到脚本那一行。
 *
 * 判定全在 Rust，这里只发命令、渲染结果（ADR-003）。
 */

import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import {
  commands,
  events,
  type CreateActionRepairDto,
  type CreateActionStateDto,
  type RecordingCheckDto,
  type RetakeNoteDto,
} from "../../ipc/bindings";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { vaultErrorText } from "../../lib/vault-error";
import { useTeleprompterPrefs } from "../teleprompter/use-teleprompter-prefs";
import {
  CREATE_ACTION_REASON_KEYS,
  CREATE_ACTION_REPAIR_LABEL_KEYS,
  runCreateActionRepair,
  type CreateActionContext,
} from "../capture/create-actions";

/** 这里的修复是主按钮，说清点下去做什么；没列的用「新建」那份说法。 */
const REPAIR_LABEL_KEYS: Record<CreateActionRepairDto["kind"], string> = {
  ...CREATE_ACTION_REPAIR_LABEL_KEYS,
  request_microphone_permission: "onboarding:permission_recovery.request_microphone",
  open_microphone_settings: "onboarding:permission_recovery.microphone.settings",
};

export interface RecordingPanelProps {
  /** 这个项目的脚本。 */
  script: string;
  /** 修复动作要用的入口（与「新建」同一份）。 */
  createActions: CreateActionContext;
  /** 点一条重来标记：回到脚本页签的那一行。 */
  onOpenScriptAt: (line: number) => void;
  /** 操作失败：交给页面就近说（项目工作区页头下面那一条）。 */
  onError: (message: string) => void;
}

export function RecordingPanel({ script, createActions, onOpenScriptAt, onError }: RecordingPanelProps) {
  const { t } = useTranslation("workspace");
  const [check, setCheck] = useState<RecordingCheckDto | null>(null);
  const [retakes, setRetakes] = useState<RetakeNoteDto[] | null>(null);
  const checkRequestRef = useRef(0);
  const retakeRequestRef = useRef(0);

  const loadCheck = () => {
    const request = ++checkRequestRef.current;
    void commands.creatorRecordingCheck().then((result) => {
      if (request === checkRequestRef.current) setCheck(result);
    });
  };
  const loadRetakes = () => {
    const request = ++retakeRequestRef.current;
    void commands.creatorScriptRetakes(script).then((reply) => {
      if (request !== retakeRequestRef.current) return;
      setRetakes(reply.status === "ok" ? reply.data : []);
    });
  };

  useEffect(loadCheck, []);
  // 授权、模型、录音会话一变，「新建」那份快照就会重发：借它重查；从系统设置回来也重查。
  useEffect(() => {
    const unlisten = events.createActionsStatesChanged.listen(() => loadCheck());
    window.addEventListener("focus", loadCheck);
    return () => {
      void unlisten.then((dispose) => dispose());
      window.removeEventListener("focus", loadCheck);
    };
  }, []);

  useEffect(loadRetakes, [script]);
  useVaultReload(loadRetakes);
  // 停止跟读时标记写回脚本（一次普通写盘）：跟着重取。
  useEffect(() => {
    const unlisten = events.noteWritten.listen((event) => {
      if (event.payload.path === script) loadRetakes();
    });
    return () => {
      void unlisten.then((dispose) => dispose());
    };
  }, [script]);

  const open = async (follow: boolean) => {
    const reply = await commands.teleprompterOpen(script, follow);
    if (reply.status === "error") onError(vaultErrorText(reply.error));
  };
  // 跟读由用户开、默认关（ADR-176 ④）：关着时这一下就是「开启跟读并开始」——先写开关再开。
  const teleprompter = useTeleprompterPrefs();
  const startFollow = async () => {
    if (!teleprompter.followEnabled && !(await teleprompter.setFollowEnabled(true))) return;
    await open(true);
  };

  const ready = check?.microphone.kind === "available" && check.transcriber.kind === "available";

  /** 第一个应用补得了的缺项：补它就是此刻的主按钮。 */
  const repair = [check?.microphone, check?.transcriber].find((state) => state?.kind === "needs_attention")?.repair;

  /** 只列缺的那一项；齐了就不出现。 */
  const gap = (label: string, state: CreateActionStateDto | undefined) =>
    state === undefined || state.kind === "available" ? null : (
      <li className="luna-recording__check">
        <span className="luna-recording__check-name">{label}</span>
        <span className="luna-recording__check-gap">{t(CREATE_ACTION_REASON_KEYS[state.reason])}</span>
      </li>
    );

  return (
    <div className="luna-recording">
      <section className="luna-creator-page__section">
        {check !== null && !ready ? (
          <ul className="luna-recording__checks" aria-label={t("creator.recording.check")}>
            {gap(t("creator.recording.microphone"), check.microphone)}
            {gap(t("creator.recording.transcriber"), check.transcriber)}
          </ul>
        ) : null}
        <div className="luna-creator-page__row">
          {repair ? (
            <button
              type="button"
              className="luna-btn luna-btn--primary"
              onClick={() => {
                runCreateActionRepair(repair, createActions);
                loadCheck();
              }}
            >
              {t(REPAIR_LABEL_KEYS[repair.kind])}
            </button>
          ) : (
            <button type="button" className="luna-btn luna-btn--primary" disabled={!ready} onClick={() => void startFollow()}>
              {t(teleprompter.followEnabled ? "creator.recording.startFollow" : "creator.recording.enableFollow")}
            </button>
          )}
          <button type="button" className="luna-btn luna-btn--secondary" onClick={() => void open(false)}>
            {t("creator.recording.openOnly")}
          </button>
        </div>
        <p className="luna-creator-page__hint">{t("creator.recording.hint")}</p>
      </section>

      {retakes !== null && retakes.length > 0 ? (
        <section className="luna-creator-page__section" aria-labelledby="recording-retakes">
          <h2 id="recording-retakes">{t("creator.recording.retakes")}</h2>
          <ul className="luna-recording__retakes">
            {retakes.map((retake) => (
              <li key={`${retake.line}-${retake.note}`}>
                <button
                  type="button"
                  className="luna-recording__retake"
                  title={t("creator.recording.retakeHint")}
                  onClick={() => onOpenScriptAt(retake.line)}
                >
                  <span className="luna-recording__retake-text">{retake.text}</span>
                  <span className="luna-recording__retake-note">{retake.note}</span>
                </button>
              </li>
            ))}
          </ul>
        </section>
      ) : null}
    </div>
  );
}
