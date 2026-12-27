// 破坏性动作确认宿主——全应用**唯一**的「你确定吗」。
//
// **此前同一件事有三种语言，外加两处压根不问**：
// - 原生 `window.confirm`（笔记/文件夹删除、清空回收站与永久删除、清空通知、回放
//   cue 删除、恢复本组设置——共 7 处）；
// - 面板内两步确认（版本回滚、知识度量清除、回放 cue 删除的**另一条**入口——同一个
//   动作从右键进是原生弹窗、从行内进是两步确认）；
// - `.luna-dialog` 确认卡（知识度量清除）。
// 而 **AI 会话删除与清空全部用量记录直接执行，一句都不问**——「动态」页里两个页签，
// 清空通知问一句、清空用量不问。
//
// 更要紧的是：`VersionHistoryPanel` 的注释里**早就写着** `window.confirm`「夺焦、
// 无法主题化」并据此改掉了自己那一处——而全应用最高频的删除路径用的恰是它。一条只
// 写在注释里的裁决，管不住下一个人。
//
// 形态与行为全部复用既有原语（`.luna-overlay` + `.luna-dialog` + `useDialogBehavior`），
// 因此确认卡天然带 Esc / 焦点圈定 / 焦点归还——那正是原生 confirm 给不了的东西。
//
// API 刻意做成**命令式 Promise**（`await confirm({...})`）而不是声明式组件：调用点
// 全在菜单回调与异步函数里，若要每处自己持一份 `open`/`pending` 状态，等于把状态
// 管理复制 9 遍。与本仓库既有的 `useContextMenu().open(...)` 同一条路子。

import { createContext, useCallback, useContext, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { useTranslation } from "react-i18next";
import { useDialogBehavior } from "../hooks/use-dialog-behavior";

export interface ConfirmOptions {
  /** 标题：说清**要对什么做什么**，而不是「确认」。 */
  title: string;
  /** 补充说明：后果、影响范围、能不能撤销。可省。 */
  description?: string;
  content?: ReactNode;
  /** 确认按钮文案；缺省为通用「确认」。破坏性动作应给动词（「删除」「清空」）。 */
  confirmLabel?: string;
  /** 取消按钮文案；缺省为通用「取消」。 */
  cancelLabel?: string;
  /**
   * 是否为破坏性动作（默认 **true**）。
   *
   * 默认破坏性是刻意的：这个宿主存在的理由就是那些不可逆的操作，而"忘了标"应该退化成
   * 更醒目而不是更不醒目。
   */
  destructive?: boolean;
  /** 要先勾选这一句才能确认（后果重、又不拦的操作：如库在别的同步盘里仍要开启同步）。 */
  acknowledge?: string;
}

export type ConfirmFn = (options: ConfirmOptions) => Promise<boolean>;

/** 两个动作的确认卡（如「只删除声音」与「声音和录音都删除」）：取消为 `null`。 */
export interface ChoiceOptions extends ConfirmOptions {
  /** 第二个动作的按钮文案（排在确认按钮之前，同样按 `destructive` 着色）。 */
  alternateLabel: string;
}

export type ConfirmChoice = "confirm" | "alternate" | null;

export type ChoiceFn = (options: ChoiceOptions) => Promise<ConfirmChoice>;

const ConfirmContext = createContext<ChoiceFn | null>(null);

/** 取确认函数。宿主在 `main.tsx` 包住整棵树，故任意窗口的任意组件都可用。 */
export function useConfirm(): ConfirmFn {
  const choose = useConfirmChoice();
  return useCallback((options) => choose({ ...options, alternateLabel: "" }).then((c) => c === "confirm"), [choose]);
}

/** 取两个动作的确认函数（同一个宿主）。 */
export function useConfirmChoice(): ChoiceFn {
  const choose = useContext(ConfirmContext);
  if (!choose) {
    throw new Error("useConfirm 必须在 <ConfirmHost> 内使用");
  }
  return choose;
}

interface PendingConfirm extends ChoiceOptions {
  resolve: (value: ConfirmChoice) => void;
}

export function ConfirmHost({ children }: { children: ReactNode }) {
  const [pending, setPending] = useState<PendingConfirm | null>(null);
  // 同一时刻只可能有一张确认卡；后来者若挤掉前一张，前一张的 Promise 必须以「取消」
  // 落地——否则调用方会永远等下去（而它多半正 `await` 在一条删除路径上）。
  const pendingRef = useRef<PendingConfirm | null>(null);
  pendingRef.current = pending;

  const settle = useCallback((value: ConfirmChoice) => {
    const current = pendingRef.current;
    pendingRef.current = null;
    setPending(null);
    current?.resolve(value);
  }, []);

  const confirm = useCallback<ChoiceFn>(
    (options) =>
      new Promise<ConfirmChoice>((resolve) => {
        pendingRef.current?.resolve(null);
        const next = { ...options, resolve };
        pendingRef.current = next;
        setPending(next);
      }),
    [],
  );

  return (
    <ConfirmContext.Provider value={confirm}>
      {children}
      {pending
        ? createPortal(<ConfirmDialog pending={pending} onSettle={settle} />, document.body)
        : null}
    </ConfirmContext.Provider>
  );
}

function ConfirmDialog({
  pending,
  onSettle,
}: {
  pending: PendingConfirm;
  onSettle: (value: ConfirmChoice) => void;
}) {
  const { t } = useTranslation("common");
  const cancelRef = useRef<HTMLButtonElement>(null);
  const cancel = useCallback(() => onSettle(null), [onSettle]);
  // 初始焦点落在**取消**上：确认卡是一道闸，回车不该顺手把它推过去。
  const dialogRef = useDialogBehavior<HTMLDivElement>({
    onClose: cancel,
    initialFocusRef: cancelRef,
  });
  const destructive = pending.destructive ?? true;
  // 记的是勾的是**哪一张卡**：前后脚两张卡可能落在同一个组件实例上，勾选不能带过去。
  const [acknowledged, setAcknowledged] = useState<PendingConfirm | null>(null);

  return (
    <div className="luna-overlay" role="presentation" onClick={cancel}>
      <div
        ref={dialogRef}
        className="luna-dialog luna-confirm"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="luna-confirm-title"
        aria-describedby={pending.description ? "luna-confirm-desc" : undefined}
        onClick={(event) => event.stopPropagation()}
      >
        <header className="luna-dialog__header">
          <h3 id="luna-confirm-title">{pending.title}</h3>
          {pending.description ? <p id="luna-confirm-desc">{pending.description}</p> : null}
        </header>
        {pending.content}
        {pending.acknowledge ? (
          <label className="luna-confirm__acknowledge">
            <input
              type="checkbox"
              checked={acknowledged === pending}
              onChange={(event) => setAcknowledged(event.target.checked ? pending : null)}
            />
            <span>{pending.acknowledge}</span>
          </label>
        ) : null}
        <div className="luna-dialog__actions">
          <button
            ref={cancelRef}
            type="button"
            className="luna-btn luna-btn--secondary"
            onClick={cancel}
          >
            {pending.cancelLabel ?? t("action.cancel")}
          </button>
          {pending.alternateLabel !== "" ? (
            <button
              type="button"
              className={`luna-btn ${destructive ? "luna-btn--danger" : "luna-btn--secondary"}`}
              onClick={() => onSettle("alternate")}
            >
              {pending.alternateLabel}
            </button>
          ) : null}
          <button
            type="button"
            className={`luna-btn ${destructive ? "luna-btn--danger" : "luna-btn--primary"}`}
            disabled={pending.acknowledge !== undefined && acknowledged !== pending}
            onClick={() => onSettle("confirm")}
          >
            {pending.confirmLabel ?? t("action.confirm")}
          </button>
        </div>
      </div>
    </div>
  );
}
