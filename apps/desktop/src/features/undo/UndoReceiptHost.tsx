/**
 * 撤销提示的唯一宿主：浮在窗口底部居中，与确认框、右键菜单同层挂在所有窗口上。
 *
 * 条子挂一会儿就走；错过了也不丢东西——删掉的还在回收站，搬走的可以再搬回来。指针停在上面时
 * 不走。同一时刻只有最近那一步。
 */

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { UNDO_RECEIPT_EVENT, type UndoReceipt } from "./undo-receipt";

/** 提示挂多久（毫秒）。 */
export const UNDO_RECEIPT_WINDOW_MS = 8_000;

type Shown =
  | { kind: "receipt"; receipt: UndoReceipt; busy: boolean }
  | { kind: "done"; text: string };

export function UndoReceiptHost() {
  const { t } = useTranslation("workspace");
  const [shown, setShown] = useState<Shown | null>(null);
  const [held, setHeld] = useState(false);
  const busy = shown?.kind === "receipt" && shown.busy;

  useEffect(() => {
    const onReceipt = (event: Event) => {
      setShown({ kind: "receipt", receipt: (event as CustomEvent<UndoReceipt>).detail, busy: false });
    };
    window.addEventListener(UNDO_RECEIPT_EVENT, onReceipt);
    return () => window.removeEventListener(UNDO_RECEIPT_EVENT, onReceipt);
  }, []);

  useEffect(() => {
    if (shown === null || held || busy) return;
    const timer = window.setTimeout(() => setShown(null), UNDO_RECEIPT_WINDOW_MS);
    return () => window.clearTimeout(timer);
  }, [shown, held, busy]);

  async function undo(receipt: UndoReceipt) {
    setShown({ kind: "receipt", receipt, busy: true });
    const text = await receipt.undo();
    // 指针还在的那颗按钮随结果一起消失，浏览器不再报「离开」；不清掉这条就永远停在屏幕上。
    setHeld(false);
    // 等的这一会儿里又做了别的可撤销动作：那一条更新，这句结果让位。
    setShown((current) =>
      current?.kind === "receipt" && current.receipt === receipt ? { kind: "done", text } : current,
    );
  }

  return (
    <div className="luna-undo-receipt-host" role="status">
      {shown !== null && (
        <div
          className="luna-undo-receipt"
          onPointerEnter={() => setHeld(true)}
          onPointerLeave={() => setHeld(false)}
        >
          <span className="luna-undo-receipt__text">
            {shown.kind === "receipt" ? shown.receipt.summary : shown.text}
          </span>
          {shown.kind === "receipt" && (
            <button
              type="button"
              className="luna-btn luna-btn--secondary luna-btn--sm"
              disabled={busy}
              onClick={() => void undo(shown.receipt)}
            >
              {t("undo.action")}
            </button>
          )}
        </div>
      )}
    </div>
  );
}
