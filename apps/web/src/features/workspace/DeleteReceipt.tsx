import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import type { Progress } from "../../lib/progress";

/** 提示挂多久（毫秒，与桌面版的撤销提示一样）。 */
export const DELETE_RECEIPT_MS = 8_000;

export interface DeletionReceipt {
  text: string;
  /** 还在做：转圈，文件多时是进度条。 */
  busy: boolean;
  progress: Progress | null;
  /** 撤得回来才有。 */
  onUndo: (() => void) | null;
}

/** 删完在窗口底部留一会儿的那一条（PRD-21-023）。指针或焦点停在上面时不走；错过了，东西还在回收站。 */
export function DeleteReceipt({ receipt, onDismiss }: { receipt: DeletionReceipt | null; onDismiss(): void }) {
  const { t } = useTranslation("web");
  const [held, setHeld] = useState(false);
  const undoable = receipt?.onUndo != null;

  // 指针还停在那颗按钮上时它消失了，浏览器不再报「离开」：不清掉，这一条就永远留在屏幕上。
  useEffect(() => {
    if (!undoable) setHeld(false);
  }, [undoable]);

  useEffect(() => {
    if (receipt === null || receipt.busy || held) return;
    const timer = window.setTimeout(onDismiss, DELETE_RECEIPT_MS);
    return () => window.clearTimeout(timer);
  }, [receipt, held, onDismiss]);

  const progress = receipt?.progress ?? null;
  return (
    <div role="status" data-testid="delete-receipt">
      {receipt === null ? null : (
        <div
          className="luna-web-toast"
          aria-busy={receipt.busy}
          onPointerEnter={() => setHeld(true)}
          onPointerLeave={() => setHeld(false)}
          onFocus={() => setHeld(true)}
          onBlur={() => setHeld(false)}
        >
          {receipt.busy && !progress ? <span className="luna-floating-menu__spinner" aria-hidden="true" /> : null}
          <span className="luna-web-toast__text">{progress?.label ?? receipt.text}</span>
          {progress ? <progress max={progress.total} value={progress.done} aria-hidden="true" /> : null}
          {receipt.onUndo ? (
            <button type="button" className="luna-web-button" disabled={receipt.busy} onClick={receipt.onUndo}>
              {t("note.delete.undo")}
            </button>
          ) : null}
        </div>
      )}
    </div>
  );
}
