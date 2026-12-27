/** 快速打开（⌘O）：按标题与路径模糊匹配库里的文件（与桌面同一个匹配函数）；没输入时列最近修改的。 */

import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useTranslation } from "react-i18next";
import { fuzzyMatch } from "@lunarca/editor-core/fuzzy";
import { FileIcon, FileTextIcon, PlusIcon, SearchIcon } from "@lunarca/editor-core/Icon";
import { isImeCompositionKey } from "@lunarca/editor-core/ime-composition";
import { displayName } from "../../lib/display-name";
import type { FileSummary } from "../../worker/protocol";

const MAX_RESULTS = 50;

export function matchFiles(files: readonly FileSummary[], query: string): FileSummary[] {
  return files
    .flatMap((file) => {
      const match = fuzzyMatch(query, `${file.name.replace(/\.md$/i, "")} ${file.path}`);
      return match ? [{ file, score: match.score }] : [];
    })
    .sort((a, b) => b.score - a.score || a.file.path.localeCompare(b.file.path))
    .slice(0, MAX_RESULTS)
    .map((hit) => hit.file);
}

export interface QuickOpenProps {
  files: readonly FileSummary[];
  recent: readonly FileSummary[];
  onOpen(file: FileSummary): void;
  /** 搜不到时的「新建「…」」：只在能写的时候给。 */
  onCreate?(title: string): void;
  onClose(): void;
}

export function QuickOpen({ files, recent, onOpen, onCreate, onClose }: QuickOpenProps) {
  const { t } = useTranslation("web");
  const ref = useRef<HTMLDialogElement>(null);
  const [query, setQuery] = useState("");
  const [active, setActive] = useState(0);
  const listId = useId();
  const hits = useMemo(() => (query.trim() ? matchFiles(files, query) : recent.slice(0, MAX_RESULTS)), [files, recent, query]);
  const at = Math.min(active, hits.length - 1);
  const title = query.trim();
  const offerCreate = hits.length === 0 && title !== "" && onCreate !== undefined;

  useEffect(() => {
    const dialog = ref.current;
    dialog?.showModal();
    return () => dialog?.close();
  }, []);

  useEffect(() => {
    document.getElementById(`${listId}-${at}`)?.scrollIntoView({ block: "nearest" });
  }, [at, listId]);

  function onKeyDown(event: KeyboardEvent<HTMLInputElement>) {
    if (isImeCompositionKey(event.nativeEvent)) return;
    if (event.key === "ArrowDown" || event.key === "ArrowUp") {
      event.preventDefault();
      if (hits.length > 0) setActive((at + (event.key === "ArrowDown" ? 1 : hits.length - 1)) % hits.length);
    } else if (event.key === "Enter") {
      event.preventDefault();
      if (hits[at]) onOpen(hits[at]);
      else if (offerCreate) onCreate(title);
    }
  }

  return (
    <dialog
      ref={ref}
      className="luna-web-dialog luna-web-surface luna-web-quick"
      aria-label={t("quickOpen.title")}
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onClick={(event) => {
        if (event.target === event.currentTarget) onClose();
      }}
    >
      <div className="luna-web-quick__field">
        <SearchIcon size={16} />
        <input
          className="luna-web-quick__input"
          type="text"
          role="combobox"
          aria-expanded="true"
          aria-controls={listId}
          aria-activedescendant={hits[at] ? `${listId}-${at}` : offerCreate ? `${listId}-new` : undefined}
          aria-label={t("quickOpen.title")}
          placeholder={t("search.placeholder")}
          autoFocus
          value={query}
          onChange={(event) => {
            setQuery(event.target.value);
            setActive(0);
          }}
          onKeyDown={onKeyDown}
        />
      </div>
      <div id={listId} role="listbox" aria-label={t("quickOpen.title")} className="luna-web-quick__list">
        {offerCreate ? (
          <div
            id={`${listId}-new`}
            role="option"
            aria-selected="true"
            className="luna-web-quick__row"
            data-testid="quick-create"
            onClick={() => onCreate(title)}
          >
            <PlusIcon size={16} className="luna-web-quick__icon" />
            <span className="luna-web-quick__name">{t("quickOpen.create", { name: title })}</span>
          </div>
        ) : null}
        {hits.map((file, index) => {
          const Icon = /\.md$/i.test(file.name) ? FileTextIcon : FileIcon;
          const folder = file.path.slice(0, Math.max(0, file.path.lastIndexOf("/")));
          return (
            <div
              key={file.file_id}
              id={`${listId}-${index}`}
              role="option"
              aria-selected={index === at}
              className="luna-web-quick__row"
              title={file.path}
              onMouseMove={() => setActive(index)}
              onClick={() => onOpen(file)}
            >
              <Icon size={16} className="luna-web-quick__icon" />
              <span className="luna-web-quick__name">{displayName(file.name)}</span>
              {folder ? <span className="luna-web-quick__path">{folder}</span> : null}
            </div>
          );
        })}
      </div>
      {hits.length === 0 && !offerCreate ? <p className="luna-web-quick__empty">{t("quickOpen.empty")}</p> : null}
      {hits.length > 0 ? (
        <footer className="luna-web-quick__keys" aria-hidden="true">
          <span className="luna-web-quick__key">
            <kbd className="luna-web-kbd">↑</kbd>
            <kbd className="luna-web-kbd">↓</kbd>
            {t("quickOpen.keys.select")}
          </span>
          <span className="luna-web-quick__key">
            <kbd className="luna-web-kbd">↵</kbd>
            {t("quickOpen.keys.open")}
          </span>
          <span className="luna-web-quick__key">
            <kbd className="luna-web-kbd">{t("quickOpen.keys.esc")}</kbd>
            {t("quickOpen.keys.close")}
          </span>
        </footer>
      ) : null}
    </dialog>
  );
}
