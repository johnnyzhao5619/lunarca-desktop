/**
 * 「录音」这一格的侧栏（PRD-07-012）：一份清单收录下来的与导入的。
 *
 * 两种来源打开的是同一份带时间轴的文稿，差别只有来源，故用筛选区分、不拆成两格。
 * 筛选、排序都在 Rust 施加（TDD-07 §4.1a）：这里收到的条目已经筛过、排过、分好页。
 *
 * 标题行只有「导入」与「⋯」（来源、排序、从链接导入、新建文件夹、批量导出）；开始录音在主区，
 * 按标题或内容找走顶栏的搜索。
 */

import type { MouseEvent as ReactMouseEvent, ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { EllipsisIcon, PlusIcon, SearchIcon } from "@lunarca/editor-core/Icon";
import type { ListSortDto, NoteTypeDto, SearchHitDto } from "../ipc/bindings";
import { useContextMenu } from "../components/ContextMenuHost";
import { EmptyState } from "../components/ui/EmptyState";
import { IconButton } from "../components/ui/IconButton";
import { batchExportMenu } from "../features/transcribe/export-menu";
import { RECORDING_SORTS, rowTimeFor, timeGroupingFor } from "../features/transcribe/transcribe-list";
import { ActiveFilter } from "../features/workspace/ActiveFilter";
import { FilteredNoteList } from "../features/workspace/FilteredNoteList";
import { ListScopeChip, type ListScope } from "../components/ListScope";
import type { ListLoadState } from "../features/workspace/ListLoadMore";
import type { NoteFolders } from "../features/workspace/use-note-folders";
import type { NoteSelection } from "../features/workspace/use-note-selection";
import { buildMenu, heading, separator } from "../lib/context-menu";
import { ArchiveRowMeta } from "./ArchiveRowMeta";

/** 来源筛选：全部 / 录下来的 / 导入的。 */
export type RecordingFilter = "all" | "recording" | "transcript";

const FILTERS: readonly RecordingFilter[] = ["all", "recording", "transcript"];

/** 这一档要向 Rust 取哪几种类型。 */
export function recordingNoteTypes(filter: RecordingFilter): NoteTypeDto[] {
  return filter === "all" ? ["recording", "transcript"] : [filter];
}

export interface RecordingsListProps {
  items: SearchHitDto[];
  loadState: ListLoadState;
  /** 分页列尾（「加载更多」/ 重试）。 */
  footer: ReactNode;
  /** 列当前空间还是整个库（PRD-06-066）。 */
  scope: ListScope;
  filter: RecordingFilter;
  onFilterChange: (filter: RecordingFilter) => void;
  sort: ListSortDto;
  onSortChange: (sort: ListSortDto) => void;
  selectedPath: string | null;
  onSelect: (path: string) => void;
  selection: NoteSelection;
  onVisibleRows: (paths: string[]) => void;
  folders: NoteFolders;
  onItemContextMenu: (event: ReactMouseEvent, item: SearchHitDto, paths: readonly string[]) => void;
  importing: boolean;
  onImport: () => void;
  /** 「从链接导入」应用没启用时不给（ADR-167 ⑤）。 */
  onImportUrl?: () => void;
  onStatus: (message: string) => void;
}

export function RecordingsList({
  items,
  loadState,
  footer,
  scope,
  filter,
  onFilterChange,
  sort,
  onSortChange,
  selectedPath,
  onSelect,
  selection,
  onVisibleRows,
  folders,
  onItemContextMenu,
  importing,
  onImport,
  onImportUrl,
  onStatus,
}: RecordingsListProps) {
  const { t } = useTranslation(["workspace", "transcribe"]);
  const menu = useContextMenu();
  const filtering = filter !== "all";

  const openMenu = (event: ReactMouseEvent, startNewFolder: () => void) =>
    menu.open(
      event,
      buildMenu([
        heading("recordings_source", t("archive.source.label")),
        ...FILTERS.map((id) => ({
          kind: "action" as const,
          id: `recordings_source_${id}`,
          label: t(`archive.source.${id}`),
          checked: filter === id,
          onSelect: () => onFilterChange(id),
        })),
        heading("recordings_sort", t("transcribe:sortLabel")),
        ...RECORDING_SORTS.map(([id, labelKey]) => ({
          kind: "action" as const,
          id: `recordings_sort_${id}`,
          label: t(labelKey),
          checked: sort === id,
          onSelect: () => onSortChange(id),
        })),
        separator("recordings_actions"),
        onImportUrl && {
          kind: "action",
          id: "recordings_import_url",
          label: t("transcribe:fetch.entry"),
          onSelect: onImportUrl,
        },
        {
          kind: "action",
          id: "recordings_new_folder",
          label: t("tree.newFolder"),
          onSelect: startNewFolder,
        },
        items.length > 0 &&
          batchExportMenu(
            selection.multiple ? [...selection.ordered] : items.map((item) => item.path),
            selection.multiple,
            t,
            onStatus,
          ),
      ]),
    );

  return (
    <FilteredNoteList
      title={t("nav.recording")}
      items={items}
      loadState={loadState}
      footer={footer}
      action={scope.current !== null && <ListScopeChip scope={scope} />}
      selectedPath={selectedPath}
      onSelect={onSelect}
      selection={selection}
      onVisibleRows={onVisibleRows}
      rootDir={folders.rootDir}
      extraRoots={folders.extraRoots}
      dirs={folders.dirs}
      onCreateFolder={folders.createFolder}
      onRenameFolder={folders.renameFolder}
      onDeleteFolder={folders.deleteFolder}
      onMoveInto={folders.moveInto}
      onItemContextMenu={onItemContextMenu}
      itemMeta={(item) => <ArchiveRowMeta item={item} timeOf={rowTimeFor(sort)} />}
      groupTime={timeGroupingFor(sort)}
      filtering={filtering}
      notice={filtering && <ActiveFilter label={t(`archive.source.${filter}`)} onClear={() => onFilterChange("all")} />}
      tools={(startNewFolder) => (
        <>
          <IconButton
            label={importing ? t("transcribe:importing") : t("capture.importMedia")}
            icon={<PlusIcon size={14} />}
            disabled={importing}
            onClick={onImport}
          />
          <IconButton
            label={t("archive.more")}
            icon={<EllipsisIcon size={14} />}
            aria-haspopup="menu"
            onClick={(event) => openMenu(event, startNewFolder)}
          />
        </>
      )}
      emptyState={
        filtering ? (
          <EmptyState
            icon={<SearchIcon size={24} />}
            title={t("capture.recordingNoMatchTitle")}
            action={
              <button
                type="button"
                className="luna-btn luna-btn--secondary"
                onClick={() => onFilterChange("all")}
              >
                {t("transcribe:clearFilter")}
              </button>
            }
          />
        ) : (
          // 一条都没有时主区就是「开始录音」，侧栏不再说一遍。
          <></>
        )
      }
    />
  );
}
