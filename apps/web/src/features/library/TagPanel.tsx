/**
 * 标签（PRD-21-042）：全库标签与各自的笔记数，点一个列出带它（含子标签）的笔记。标签怎么读、怎么归并与桌面同一份
 * （frontmatter `tags`、`luna.ai_tags` 与正文 `#标签`，在 WASM）；要先有全文索引（同一份正文）。
 */

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeftIcon, TagsIcon } from "@lunarca/editor-core/Icon";
import { saveErrorText } from "../../lib/error-message";
import { EmptyState, Spinner } from "../../lib/empty-state";
import type { FileSummary, TagCount } from "../../worker/protocol";
import { FileList } from "./FileList";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";

export interface TagPanelProps {
  client: WorkerClient;
  selectedId: string | null;
  onSelect(file: FileSummary): void;
  /** 正在看哪个标签的笔记；`null` = 全部标签。 */
  tag: string | null;
  onTag(tag: string | null): void;
}

function codeOf(error: unknown): string {
  return error instanceof WorkerError ? error.code : "internal";
}

export function TagPanel({ client, selectedId, onSelect, tag, onTag }: TagPanelProps) {
  const { t, i18n } = useTranslation("web");
  const [tags, setTags] = useState<TagCount[] | null>(null);
  const [notes, setNotes] = useState<FileSummary[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);

  useEffect(() => {
    let active = true;
    void client.call("tags", {}).then(
      (next) => {
        if (active) setTags(next);
      },
      (error: unknown) => {
        if (active) setProblem(codeOf(error));
      },
    );
    return () => {
      active = false;
    };
  }, [client]);

  useEffect(() => {
    if (tag === null) return;
    let active = true;
    setNotes(null);
    void client.call("tag_notes", { tag }).then(
      (next) => {
        if (active) setNotes(next);
      },
      (error: unknown) => {
        if (active) setProblem(codeOf(error));
      },
    );
    return () => {
      active = false;
    };
  }, [client, tag]);

  if (problem) {
    return (
      <p className="luna-web-error" role="alert">
        {saveErrorText(t, problem, undefined, i18n.language)}
      </p>
    );
  }
  if (tag !== null) {
    return (
      <section className="luna-web-tags" data-testid="tag-notes">
        <button type="button" className="luna-web-button luna-web-button--quiet luna-web-button--sm luna-web-tags__back" onClick={() => onTag(null)}>
          <ChevronLeftIcon size={14} />
          {t("tags.all")}
        </button>
        <p className="luna-web-tags__heading">{t("tags.notesTitle", { tag })}</p>
        {notes === null ? (
          <Spinner block />
        ) : notes.length === 0 ? (
          <EmptyState compact icon={<TagsIcon size={20} />} title={t("tags.none")} />
        ) : (
          <FileList files={notes} selectedId={selectedId} onSelect={onSelect} />
        )}
      </section>
    );
  }
  if (tags === null) return <Spinner block />;
  if (tags.length === 0) return <EmptyState compact icon={<TagsIcon size={20} />} title={t("tags.empty")} />;
  return (
    <ul className="luna-web-tags" data-testid="tag-list">
      {tags.map((item) => (
        <li key={item.tag}>
          <button type="button" className="luna-web-tags__row" onClick={() => onTag(item.tag)}>
            <span className="luna-web-tags__name">#{item.tag}</span>
            {item.ai_only ? (
              <span className="luna-web-tags__badge" title={t("tags.aiOnlyHint")}>
                {t("tags.aiOnly")}
              </span>
            ) : null}
            <span className="luna-web-tags__count">{t("tags.count", { count: item.count })}</span>
          </button>
        </li>
      ))}
    </ul>
  );
}
