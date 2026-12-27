/**
 * 侧栏上下两端的去处，都在滚动区之外，列表再长也看得见。
 *
 * 「笔记」（PRD-07-066 / PRD-07-002b）：速记在标题与文件树之间、带未处理数，回收站在文件树下面；站在
 * 速记或搜索里时，最上面一行是回去的路。知识库：站在标签或图谱里时，那一行回主题页。
 */

import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { ChevronLeftIcon, StickyNoteIcon, TrashIcon } from "@lunarca/editor-core/Icon";
import type { WorkspaceLocation, WorkspaceSpace } from "./workspace-ia";

interface SidebarLinksProps {
  location: WorkspaceLocation;
  onGo: (space: WorkspaceSpace) => void;
}

/** 回去的路（没有可回的地方就不出现）。 */
export function SidebarTop({ location, onGo }: SidebarLinksProps) {
  const { t } = useTranslation("workspace");
  const { space, section } = location;
  if (space === "knowledge" && section !== "topics") {
    return (
      <SidebarLink
        icon={<ChevronLeftIcon size={14} />}
        label={t("nav.section.topics")}
        onClick={() => onGo("knowledge")}
      />
    );
  }
  if (space === "quick_notes" || space === "search") {
    return <SidebarLink icon={<ChevronLeftIcon size={14} />} label={t("nav.notes")} onClick={() => onGo("notes")} />;
  }
  return null;
}

/** 文件树标题下面那一行「速记」。 */
export function QuickNotesLink({ drafts, onOpen }: { drafts: number; onOpen: () => void }) {
  const { t } = useTranslation("workspace");
  const label = t("nav.quickNotes");
  return (
    <SidebarLink
      icon={<StickyNoteIcon size={14} />}
      label={label}
      accessibleLabel={drafts > 0 ? t("draft.navPending", { label, count: drafts }) : undefined}
      count={drafts}
      onClick={onOpen}
    />
  );
}

export function SidebarBottom({ location: { space }, onGo }: SidebarLinksProps) {
  const { t } = useTranslation("workspace");
  if (space !== "notes" && space !== "trash") return null;
  return (
    <SidebarLink
      icon={<TrashIcon size={14} />}
      label={t("nav.trash")}
      current={space === "trash"}
      onClick={() => onGo(space === "trash" ? "notes" : "trash")}
    />
  );
}

function SidebarLink({
  icon,
  label,
  accessibleLabel,
  count = 0,
  current = false,
  onClick,
}: {
  icon: ReactNode;
  label: string;
  accessibleLabel?: string;
  count?: number;
  current?: boolean;
  onClick: () => void;
}) {
  return (
    <button
      type="button"
      className="luna-workspace__sidebar-link"
      aria-label={accessibleLabel}
      aria-current={current ? "true" : undefined}
      onClick={onClick}
    >
      {icon}
      <span>{label}</span>
      {count > 0 ? <span className="luna-count-badge">{count}</span> : null}
    </button>
  );
}
