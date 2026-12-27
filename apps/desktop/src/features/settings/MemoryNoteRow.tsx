/** AI 页「关于我」一行：打开库里那篇笔记（ADR-185）；还没有时由 Rust 建一篇空的。 */
import { useState } from "react";
import { useTranslation } from "react-i18next";
import { commands } from "../../ipc/bindings";
import { openNote } from "../../lib/navigate";
import { vaultErrorText } from "../../lib/vault-error";
import { ActionRow } from "./ActionRow";

export function MemoryNoteRow() {
  const { t } = useTranslation("settings");
  const [error, setError] = useState<string | null>(null);

  async function open() {
    const result = await commands.memoryOpenPage();
    if (result.status === "ok") openNote(result.data);
    else setError(vaultErrorText(result.error));
  }

  return (
    <ActionRow
      title={t("memory.note_title")}
      desc={t("memory.note_desc")}
      below={error ? <p className="luna-field-error" role="alert">{error}</p> : null}
    >
      <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={() => void open()}>
        {t("action.open")}
      </button>
    </ActionRow>
  );
}
