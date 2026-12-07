import { useRef } from "react";
import { useTranslation } from "react-i18next";
import type { EditorMenuEntry } from "@lunarca/editor-core/editor-host";
import type { FileSummary } from "../../worker/protocol";
import { EDITOR_MODES, type EditorMode } from "./editor-mode";
import { webEditorUi } from "./web-editor-ui";

interface NoteHeaderProps {
  file: FileSummary;
  path: string;
  status: string;
  statusText: string;
  mode: EditorMode;
  compact: boolean;
  canRename: boolean;
  canDelete: boolean;
  showDelete: boolean;
  onModeChange(mode: EditorMode): void;
  onHistory(): void;
  onRename(): void;
  onMove(): void;
  onDelete(): void;
}

export function NoteHeader(props: NoteHeaderProps) {
  const { t } = useTranslation("web");
  const { file } = props;
  const { MenuButton } = webEditorUi;
  const source = props.mode === "source";
  const previousEditMode = useRef<"live" | "source">("live");
  function toggleReading() {
    if (props.mode === "reading") {
      props.onModeChange(previousEditMode.current);
    } else {
      previousEditMode.current = props.mode;
      props.onModeChange("reading");
    }
  }
  const entries: EditorMenuEntry[] = [
    { kind: "action", id: "source", label: source ? t("note.mode.live") : t("note.mode.source"), onSelect: () => props.onModeChange(source ? "live" : "source") },
    { kind: "action", id: "history", label: t("history.open"), onSelect: props.onHistory },
  ];
  if (props.canRename) {
    entries.push(
      { kind: "action", id: "rename", label: t("note.actions.rename"), onSelect: props.onRename },
      { kind: "action", id: "move", label: t("note.actions.move"), onSelect: props.onMove },
    );
  }
  if (props.canDelete) entries.push({ kind: "action", id: "delete", label: t("note.actions.delete"), onSelect: props.onDelete });

  return (
    <header className="luna-web-note__head">
      <h2 className="luna-web-note__title" title={props.path}>
        {file.name}
      </h2>
      {props.compact ? (
        <button type="button" className="luna-web-button" onClick={toggleReading}>
          {props.mode === "reading" ? t("note.mode.edit") : t("note.mode.read")}
        </button>
      ) : (
        <div className="luna-web-note__modes" role="group" aria-label={t("editor-core:editor.mode.label")}>
          {EDITOR_MODES.map((option) => (
            <button
              key={option}
              type="button"
              className="luna-web-note__mode"
              aria-pressed={props.mode === option}
              onClick={() => props.onModeChange(option)}
            >
              {t(`editor-core:editor.mode.${option}`)}
            </button>
          ))}
        </div>
      )}
      <span className="luna-web-note__status" data-testid="save-status" data-status={props.status} role="status" aria-live="polite">
        {props.statusText}
      </span>
      {props.compact ? (
        <MenuButton kind="text" title={t("note.actions.menu")} menuLabel={t("note.actions.menu")} className="luna-web-button" entries={entries}>
          {t("note.actions.menu")}
        </MenuButton>
      ) : (
        <div className="luna-web-note__actions">
          <button type="button" className="luna-web-button luna-web-button--quiet" disabled={!props.canRename} onClick={props.onRename}>
            {t("note.actions.rename")}
          </button>
          <button type="button" className="luna-web-button luna-web-button--quiet" disabled={!props.canRename} onClick={props.onMove}>
            {t("note.actions.move")}
          </button>
          {props.showDelete ? (
            <button type="button" className="luna-web-button luna-web-button--quiet" disabled={!props.canDelete} onClick={props.onDelete}>
              {t("note.actions.delete")}
            </button>
          ) : null}
        </div>
      )}
    </header>
  );
}
