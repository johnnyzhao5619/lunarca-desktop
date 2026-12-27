/**
 * 本篇信息（PRD-21 §3.4）：字数、大纲、标签，以及谁指向这一篇、它指向谁。大纲与字数读编辑器里此刻的正文；
 * 双向链接要有全文索引（引用可能在任何一篇里），没建时给同一道「下载正文」的门。
 */

import { useEffect, useMemo, useState } from "react";
import { useTranslation } from "react-i18next";
import { CloseIcon, InfoIcon } from "@lunarca/editor-core/Icon";
import { noteWordCount } from "@lunarca/editor-core/editor-extensions";
import { parseOutline } from "@lunarca/editor-core/outline";
import { saveErrorText } from "../../lib/error-message";
import { Spinner } from "../../lib/empty-state";
import type { FileSummary, NoteLinks } from "../../worker/protocol";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";
import { FulltextGate } from "../library/FulltextGate";
import type { Fulltext } from "../library/use-fulltext";

export interface NoteInfoProps {
  client: WorkerClient;
  fileId: string;
  text: string;
  fulltext: Fulltext;
  /** 变一次就重取双向链接（存好了一版）。 */
  linksKey: string;
  onGoTo(line: number): void;
  onOpenPath(path: string): void;
  onOpenTag(tag: string): void;
  onClose(): void;
}

export function NoteInfo({ client, fileId, text, fulltext, linksKey, onGoTo, onOpenPath, onOpenTag, onClose }: NoteInfoProps) {
  const { t, i18n } = useTranslation("web");
  const outline = useMemo(() => parseOutline(text), [text]);
  const words = useMemo(() => noteWordCount(text), [text]);
  const [tags, setTags] = useState<string[]>([]);
  const [links, setLinks] = useState<NoteLinks | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const ready = fulltext.state.state === "ready";

  useEffect(() => {
    let current = true;
    void client.call("note_tags", { text }).then(
      (next) => current && setTags(next),
      () => {},
    );
    return () => {
      current = false;
    };
  }, [client, text]);

  useEffect(() => setLinks(null), [fileId]);
  useEffect(() => {
    if (!ready) return;
    let current = true;
    void client.call("note_links", { file_id: fileId }).then(
      (next) => {
        if (!current) return;
        setLinks(next);
        setProblem(null);
      },
      (error: unknown) => current && setProblem(error instanceof WorkerError ? error.code : "internal"),
    );
    return () => {
      current = false;
    };
  }, [client, fileId, ready, linksKey]);

  const linkList = (title: string, files: FileSummary[], testId: string) => (
    <section data-testid={testId}>
      <h3 className="luna-web-info__title">{title}</h3>
      {files.length === 0 ? (
        <p className="luna-web-hint">{t("info.none")}</p>
      ) : (
        <ul className="luna-web-list">
          {files.map((file) => (
            <li key={file.file_id}>
              <button type="button" className="luna-web-list__row" title={file.path} onClick={() => onOpenPath(file.path)}>
                {file.name}
              </button>
            </li>
          ))}
        </ul>
      )}
    </section>
  );

  return (
    <aside className="luna-web-surface luna-web-panel luna-web-info" aria-label={t("info.title")} data-testid="note-info">
      <header className="luna-web-surface__head">
        <h2 className="luna-web-surface__title">
          <InfoIcon size={16} />
          <span>{t("info.title")}</span>
        </h2>
        <button type="button" className="luna-web-icon-button" aria-label={t("common.close")} title={t("common.close")} onClick={onClose}>
          <CloseIcon size={16} />
        </button>
      </header>
      <p className="luna-web-hint">{t("info.words", { count: words })}</p>
      <section data-testid="note-outline">
        <h3 className="luna-web-info__title">{t("info.outline")}</h3>
        {outline.length === 0 ? (
          <p className="luna-web-hint">{t("info.none")}</p>
        ) : (
          <ul className="luna-web-list">
            {outline.map((heading) => (
              <li key={heading.headingIndex}>
                <button type="button" className="luna-web-list__row luna-web-info__heading" data-level={heading.level} onClick={() => onGoTo(heading.line)}>
                  {heading.text}
                </button>
              </li>
            ))}
          </ul>
        )}
      </section>
      {tags.length > 0 ? (
        <section>
          <h3 className="luna-web-info__title">{t("nav.tags")}</h3>
          <div className="luna-web-info__tags">
            {tags.map((tag) => (
              <button key={tag} type="button" className="luna-web-button luna-web-button--quiet" onClick={() => onOpenTag(tag)}>
                #{tag}
              </button>
            ))}
          </div>
        </section>
      ) : null}
      {!ready ? (
        <section>
          <h3 className="luna-web-info__title">{t("info.links")}</h3>
          <FulltextGate fulltext={fulltext} compact />
        </section>
      ) : problem ? (
        <p className="luna-web-error" role="alert">
          {saveErrorText(t, problem, undefined, i18n.language)}
        </p>
      ) : links ? (
        <>
          {linkList(t("info.backlinks"), links.backlinks, "note-backlinks")}
          {linkList(t("info.outgoing"), links.outgoing, "note-outgoing")}
        </>
      ) : (
        <Spinner block />
      )}
    </aside>
  );
}
