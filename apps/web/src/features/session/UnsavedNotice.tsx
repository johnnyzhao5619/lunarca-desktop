/**
 * 会话结束（吊销、挤掉）或被锁定时，本页还有没存上的改动（PRD-21-004「未保存的内容先提示」）：这时已经存不
 * 上了，能做的是告诉用户是哪几篇、让他把内容复制走，再去登录或解锁。正文不显示在屏幕上，只经剪贴板带走。
 */

import { useLayoutEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { useDialogs } from "../dialog/DialogHost";
import type { UnsavedDraft } from "../editor/session-registry";

export interface UnsavedNoticeProps {
  drafts: UnsavedDraft[];
  /** 是被锁定（之后去解锁），不是被退出（之后去登录）。 */
  locked: boolean;
  onContinue(): void;
}

export function DraftCopyList({ drafts, onCopied }: { drafts: UnsavedDraft[]; onCopied?(count: number): void }) {
  const { t } = useTranslation("web");
  const [copied, setCopied] = useState<Set<string>>(() => new Set());
  const [failed, setFailed] = useState<string | null>(null);
  // 与「已复制」同一帧交出计数：用 useEffect 会晚一拍，用户立刻点「继续」就被多问一次。
  useLayoutEffect(() => { onCopied?.(copied.size); }, [copied, onCopied]);

  async function copy(draft: UnsavedDraft) {
    try {
      await navigator.clipboard.writeText(draft.text);
      setCopied((previous) => new Set(previous).add(draft.file_id));
      setFailed(null);
    } catch {
      setFailed(draft.file_id);
    }
  }

  return (
    <ul className="luna-web-unsaved">
      {drafts.map((draft) => (
        <li key={draft.file_id} className="luna-web-unsaved__item">
          <span className="luna-web-unsaved__path">{draft.path}</span>
          <button type="button" className="luna-web-button" onClick={() => void copy(draft)}>
            {copied.has(draft.file_id) ? t("unsaved.copied") : t("unsaved.copy")}
          </button>
          {failed === draft.file_id ? <span className="luna-web-error" role="alert">{t("unsaved.copyFailed")}</span> : null}
        </li>
      ))}
    </ul>
  );
}

export function UnsavedNotice({ drafts, locked, onContinue }: UnsavedNoticeProps) {
  const { t } = useTranslation("web");
  const dialogs = useDialogs();
  const [copiedCount, setCopiedCount] = useState(0);

  async function leave() {
    if (copiedCount < drafts.length && !await dialogs.confirm({
      title: t("note.signOutUnsaved.title"),
      description: t("unsaved.discardHint"),
      confirmLabel: t("unsaved.discard"),
    })) return;
    onContinue();
  }

  return (
    <main className="luna-web-auth" aria-labelledby="web-unsaved-title" data-testid="unsaved-notice">
      <section className="luna-web-auth__card">
        <h1 id="web-unsaved-title" className="luna-web-auth__title">
          {locked ? t("unsaved.lockedTitle") : t("unsaved.title")}
        </h1>
        <p className="luna-web-auth__subtitle">{t("unsaved.body")}</p>
        <DraftCopyList drafts={drafts} onCopied={setCopiedCount} />
        <button type="button" className="luna-web-button luna-web-button--primary" onClick={() => void leave()}>
          {locked ? t("unsaved.continueLocked") : t("unsaved.continue")}
        </button>
      </section>
    </main>
  );
}
