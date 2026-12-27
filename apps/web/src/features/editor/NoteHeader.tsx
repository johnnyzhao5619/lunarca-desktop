import { useRef } from "react";
import { useTranslation } from "react-i18next";
import type { EditorMenuEntry } from "@lunarca/editor-core/editor-host";
import { BookOpenIcon, CodeIcon, EllipsisIcon, PencilIcon } from "@lunarca/editor-core/Icon";
import { displayName } from "../../lib/display-name";
import { EDITOR_MODES, type EditorMode } from "./editor-mode";
import { WebMenuButton } from "./web-editor-ui";

/** 三种模式各一枚图标。 */
const MODE_ICONS = { live: PencilIcon, source: CodeIcon, reading: BookOpenIcon } as const;

interface NoteHeaderProps {
  path: string;
  status: string;
  statusText: string;
  mode: EditorMode;
  compact: boolean;
  /** 正文已经载入。 */
  ready: boolean;
  canRename: boolean;
  canDelete: boolean;
  onModeChange(mode: EditorMode): void;
  onHistory(): void;
  onRename(): void;
  onMove(): void;
  onDelete(): void;
  infoOpen: boolean;
  onToggleInfo(): void;
  /** 点了面包屑里的一段文件夹：侧栏切到文件页签并把它展开。 */
  onOpenFolder(path: string): void;
  onDownload(): void;
  onPrint(): void;
}

/**
 * 一篇笔记的页头：左边是所在位置（文件夹一级级到这一篇，文件夹那几段点了在侧栏里定位），右边是保存状态、模式段控（窄屏是「阅读 / 编辑」一颗）
 * 和唯一的「文件操作」菜单。大标题在正文列里（`NoteEditor`）。
 */
export function NoteHeader(props: NoteHeaderProps) {
  const { t } = useTranslation("web");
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
  const segments = props.path.split("/");
  const entries: EditorMenuEntry[] = [
    // 窄屏没有段控：源码与实时预览的切换在菜单里。
    ...(props.compact
      ? [{ kind: "action" as const, id: "source", label: source ? t("note.mode.live") : t("note.mode.source"), onSelect: () => props.onModeChange(source ? "live" : "source") }]
      : []),
    { kind: "action", id: "history", label: t("history.open"), onSelect: props.onHistory },
    { kind: "action", id: "info", label: t("note.actions.info"), checked: props.infoOpen, onSelect: props.onToggleInfo },
  ];
  if (props.ready) {
    entries.push(
      { kind: "separator", id: "output" },
      { kind: "action", id: "download", label: t("note.actions.download"), onSelect: props.onDownload },
      { kind: "action", id: "print", label: t("note.actions.print"), onSelect: props.onPrint },
    );
  }
  if (props.canRename) {
    entries.push(
      { kind: "separator", id: "file" },
      { kind: "action", id: "rename", label: t("note.actions.rename"), onSelect: props.onRename },
      { kind: "action", id: "move", label: t("note.actions.move"), onSelect: props.onMove },
    );
  }
  if (props.canDelete) {
    entries.push({ kind: "separator", id: "delete" }, { kind: "action", id: "delete", label: t("note.actions.delete"), onSelect: props.onDelete });
  }

  return (
    <header className="luna-web-note__head">
      <nav className="luna-web-note__crumbs" aria-label={t("note.location")} title={props.path}>
        <ol className="luna-web-note__crumb-list">
          {segments.map((segment, index) => {
            const last = index === segments.length - 1;
            return (
              <li key={index} className="luna-web-note__crumb" aria-current={last ? "page" : undefined}>
                {last ? (
                  displayName(segment)
                ) : (
                  <button
                    type="button"
                    className="luna-web-note__crumb-link"
                    title={segments.slice(0, index + 1).join("/")}
                    onClick={() => props.onOpenFolder(segments.slice(0, index + 1).join("/"))}
                  >
                    {segment}
                  </button>
                )}
              </li>
            );
          })}
        </ol>
      </nav>
      <div className="luna-web-note__head-end">
        <span className="luna-web-note__status" data-testid="save-status" data-status={props.status} role="status" aria-live="polite">
          {props.statusText}
        </span>
        {props.compact ? (
          <button type="button" className="luna-web-button luna-web-button--quiet luna-web-note__read-toggle" onClick={toggleReading}>
            {props.mode === "reading" ? t("note.mode.edit") : t("note.mode.read")}
          </button>
        ) : (
          <div className="luna-web-note__modes" role="group" aria-label={t("editor-core:editor.mode.label")}>
            {EDITOR_MODES.map((option) => {
              const Icon = MODE_ICONS[option];
              const label = t(`editor-core:editor.mode.${option}`);
              return (
                <button
                  key={option}
                  type="button"
                  className="luna-web-note__mode"
                  aria-pressed={props.mode === option}
                  aria-label={label}
                  title={label}
                  onClick={() => props.onModeChange(option)}
                >
                  <Icon size={14} />
                </button>
              );
            })}
          </div>
        )}
        <WebMenuButton
          kind="icon"
          label={t("note.actions.menu")}
          menuLabel={t("note.actions.menu")}
          icon={<EllipsisIcon size={16} />}
          entries={entries}
        />
      </div>
    </header>
  );
}
