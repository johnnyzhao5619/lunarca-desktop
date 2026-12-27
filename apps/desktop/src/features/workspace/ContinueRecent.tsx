/**
 * 空白新标签上的「继续上次」（PRD-07-050）：最近打开过的几篇，点一下接着写。开始打字就收起。
 */

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { commands, type SwitcherEntryDto } from "../../ipc/bindings";

const LIMIT = 3;

export function ContinueRecent({
  revision,
  onOpen,
}: {
  /** 库变更序号：改名、删除之后重取。 */
  revision: number;
  onOpen: (path: string) => void;
}) {
  const { t } = useTranslation("workspace");
  const [notes, setNotes] = useState<readonly SwitcherEntryDto[]>([]);
  useEffect(() => {
    let live = true;
    void commands.quickSwitcher().then((result) => {
      if (!live || result.status !== "ok") return;
      const byPath = new Map(result.data.entries.map((entry) => [entry.path, entry]));
      setNotes(result.data.recent.flatMap((path) => byPath.get(path) ?? []).slice(0, LIMIT));
    });
    return () => {
      live = false;
    };
  }, [revision]);
  if (notes.length === 0) return null;
  return (
    <div className="luna-continue-recent" role="group" aria-label={t("continueRecent")}>
      <span>{t("continueRecent")}</span>
      {notes.map((note) => (
        <button
          key={note.path}
          type="button"
          className="luna-btn luna-btn--secondary luna-btn--sm"
          title={note.path}
          onClick={() => onOpen(note.path)}
        >
          {note.title}
        </button>
      ))}
    </div>
  );
}
