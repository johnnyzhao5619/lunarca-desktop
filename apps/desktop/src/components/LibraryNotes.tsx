/**
 * 这一次参考了笔记库里哪几篇（ADR-026 ⑤）：笔记 AI 面板与创作的选题、脚本共用。
 *
 * 写进笔记的内容不标出处，用了什么只在这里列出来。外形与对话的检索透明行同一套类名。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { BookOpenIcon, ChevronDownIcon } from "@lunarca/editor-core/Icon";
import type { FloatingMenuLibrary } from "@lunarca/editor-core/floating-menu-state";
import { onePerNote } from "../lib/one-per-note";

export function LibraryNotes({ library }: { library: FloatingMenuLibrary }) {
  const { t } = useTranslation("chat");
  const [expanded, setExpanded] = useState(false);
  const notes = onePerNote(library.sources);
  const count = notes.length;
  return (
    <div className="luna-chat-sources">
      <div className="luna-chat-sources__transparency">
        <button
          type="button"
          className="luna-chat-sources__toggle"
          aria-expanded={expanded}
          disabled={count === 0}
          onClick={() => setExpanded((open) => !open)}
        >
          <BookOpenIcon size={12} />
          <span>
            {library.failed
              ? t("sources.failed")
              : count > 0
                ? t("library.summary", { count })
                : t("library.none")}
          </span>
          {count > 0 ? <ChevronDownIcon size={12} data-open={expanded || undefined} /> : null}
        </button>
      </div>
      {expanded && count > 0 ? (
        <div className="luna-chat-sources__panel">
          <ul className="luna-chat-sources__candidates">
            {notes.map((note) => (
              <li key={note.path}>
                <span className="luna-chat-sources__candidate-title" title={note.path}>
                  {note.title}
                </span>
              </li>
            ))}
          </ul>
        </div>
      ) : null}
    </div>
  );
}
