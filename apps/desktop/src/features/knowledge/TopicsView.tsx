/**
 * 「知识库 → 主题页」的侧栏目录（ADR-088 / TDD-07 §4.1d）。标题「主题页」同时是回首页的路；
 * 图谱与其余不常用的动作收在标题右边。行只有页名与「有新内容」圆点，摘要在首页卡片上。
 *
 * 页名、分组与顺序全部由 Rust `topic_directory` 下发，前端不判定、不另存一份。
 * 行菜单与目的地由工作区壳注入：`features/` 之间不许成环（`workspace → knowledge` 是现有方向）。
 */

import { Fragment, useEffect, useState, type MouseEvent as ReactMouseEvent } from "react";
import { useTranslation } from "react-i18next";
import {
  commands,
  type TopicDirectoryGroupDto,
  type TopicDirectoryRowDto,
} from "../../ipc/bindings";
import { EmptyState } from "../../components/ui/EmptyState";
import { QueryBox } from "../../components/ui/QueryBox";
import { IconButton } from "../../components/ui/IconButton";
import { SpaceBadge } from "../../components/ui/SpaceBadge";
import {
  ArrowClockwiseIcon,
  BookOpenIcon,
  EllipsisIcon,
  ExternalWindowIcon,
  FolderIcon,
  GraphIcon,
  SparklesIcon,
  StethoscopeIcon,
  TagsIcon,
} from "@lunarca/editor-core/Icon";
import { useContextMenu } from "../../components/ContextMenuHost";
import { buildMenu, separator } from "../../lib/context-menu";
import { requestKnowledgeCheckup } from "../../lib/app-events";
import { requestDistillBatch } from "../distill/distill-actions";
import { requestGraphRescan } from "./graph-scope-menu";
import { NewContentDot } from "./NewContentDot";
import { TopicUpgradeDialog } from "./TopicUpgradeDialog";
import { hasNewContent, type TopicDirectoryController } from "./use-topic-directory";
import { inListScope, ListScopeChip, ShowWholeLibrary, type ListScope } from "../../components/ListScope";

export interface TopicsViewProps {
  topics: TopicDirectoryController;
  /** 列当前空间还是整个库（PRD-06-066）。 */
  scope: ListScope;
  /** 打开这一页（经壳层路由闸口落回本分区并选中，ADR-096 ③）。 */
  onOpen: (path: string) => void;
  /** 当前选中的产物路径；`null` = 正在首页。 */
  selectedPath: string | null;
  /** 行菜单：由工作区壳用唯一构建器装配（PRD-07-059a）。 */
  onRowMenu: (event: ReactMouseEvent, row: TopicDirectoryRowDto) => void;
  onOpenHome: () => void;
  onGo: (section: "tags" | "network") => void;
}

export function TopicsView({
  topics,
  scope,
  onOpen,
  selectedPath,
  onRowMenu,
  onOpenHome,
  onGo,
}: TopicsViewProps) {
  const { t } = useTranslation("workspace");
  const contextMenu = useContextMenu();
  const { directory, reload } = topics;
  /** 知识地图文件；没有或有多份时 Rust 回 `null`，菜单里就没有这两项。 */
  const [mapPath, setMapPath] = useState<string | null>(null);
  const [mapError, setMapError] = useState(false);
  const [filterText, setFilterText] = useState("");
  /** 仍是旧格式的主题页数（Rust 列出，含超出一批上限的部分）；0 = 菜单里没有批量升级。 */
  const [legacyCount, setLegacyCount] = useState(0);
  const [upgradeOpen, setUpgradeOpen] = useState(false);

  // 菜单里的两项随目录一起重取。
  useEffect(() => {
    if (directory === null) return;
    let live = true;
    void commands.topicUpgradeCandidates().then((result) => {
      if (live) {
        setLegacyCount(result.status === "ok" ? result.data.pages.length + result.data.omitted : 0);
      }
    });
    void commands.knowledgeMapEntry().then((result) => {
      if (live) setMapPath(result.status === "ok" ? result.data : null);
    });
    return () => {
      live = false;
    };
  }, [directory]);

  const allRows = directory?.rows ?? [];
  const rows = allRows.filter((row) => inListScope(scope, row.space));
  const needle = filterText.trim().toLowerCase();
  const visible = needle
    ? rows.filter((row) => `${row.title}\n${row.summary}`.toLowerCase().includes(needle))
    : rows;

  function openMenu(event: ReactMouseEvent) {
    const report = (result: { status: string }) => setMapError(result.status === "error");
    contextMenu.open(
      event,
      buildMenu([
        {
          kind: "action",
          id: "tags",
          label: t("nav.section.tags"),
          icon: <TagsIcon size={13} />,
          onSelect: () => onGo("tags"),
        },
        separator("maintenance"),
        {
          kind: "action",
          id: "checkup",
          label: t("topics.menuCheckup"),
          icon: <StethoscopeIcon size={13} />,
          onSelect: () => requestKnowledgeCheckup(),
        },
        {
          kind: "action",
          id: "distill",
          label: t("topics.menuDistill"),
          icon: <SparklesIcon size={13} />,
          onSelect: () => requestDistillBatch(null),
        },
        {
          kind: "action",
          id: "rescan",
          label: t("topics.menuRescan"),
          icon: <TagsIcon size={13} />,
          onSelect: () => requestGraphRescan(null),
        },
        legacyCount > 0 && {
          kind: "action",
          id: "upgrade",
          label: t("topicUpgrade.open", { count: legacyCount }),
          icon: <ArrowClockwiseIcon size={13} />,
          onSelect: () => setUpgradeOpen(true),
        },
        mapPath !== null && separator("map"),
        mapPath !== null && {
          kind: "action",
          id: "openMap",
          label: t("topics.menuOpenMap"),
          icon: <ExternalWindowIcon size={13} />,
          onSelect: () => void commands.openVaultPath(mapPath).then(report),
        },
        mapPath !== null && {
          kind: "action",
          id: "revealMap",
          label: t("topics.menuRevealMap"),
          icon: <FolderIcon size={13} />,
          onSelect: () => void commands.revealVaultPath(mapPath).then(report),
        },
      ]),
      { highlight: null, label: t("common:action.more") },
    );
  }

  return (
    <section className="luna-topics">
      <header className="luna-topics__header luna-sidebar-header">
        <button
          type="button"
          className="luna-topics__home"
          aria-current={selectedPath === null ? "true" : undefined}
          onClick={onOpenHome}
        >
          <span>{t("nav.section.topics")}</span>
          {rows.length > 0 && <span className="luna-count-badge">{rows.length}</span>}
        </button>
        <IconButton
          label={t("nav.section.network")}
          icon={<GraphIcon size={14} />}
          onClick={() => onGo("network")}
        />
        <IconButton
          label={t("common:action.more")}
          icon={<EllipsisIcon size={14} />}
          onClick={openMenu}
        />
      </header>
      {allRows.length > 0 && <ListScopeChip scope={scope} />}
      {mapError && (
        <p className="luna-field-error" role="alert">
          {t("topics.mapActionFailed")}
        </p>
      )}
      {upgradeOpen && (
        <TopicUpgradeDialog
          onClose={() => {
            setUpgradeOpen(false);
            reload();
          }}
        />
      )}
      {/* 加载中、失败与「还没有主题页」都由首页说；只有正在读某一页时，失败才在这里给重试。 */}
      {topics.failed && selectedPath !== null ? (
        <EmptyState
          title={t("topics.loadError")}
          action={
            <button type="button" className="luna-btn luna-btn--secondary" onClick={reload}>
              {t("common:action.retry")}
            </button>
          }
        />
      ) : rows.length === 0 ? (
        <ShowWholeLibrary scope={scope} hidden={allRows.length} />
      ) : (
        <>
          <QueryBox
            value={filterText}
            onChange={setFilterText}
            placeholder={t("topics.filterPlaceholder")}
            ariaLabel={t("topics.filterPlaceholder")}
          />
          {visible.length === 0 ? (
            <EmptyState
              icon={<BookOpenIcon size={24} />}
              title={t("topics.noMatch")}
              action={
                <button
                  type="button"
                  className="luna-btn luna-btn--secondary"
                  onClick={() => setFilterText("")}
                >
                  {t("common:action.reset")}
                </button>
              }
            />
          ) : (
            <ul className="luna-topics__list">
              {/* 只有「其他主题」一组时不摆一个孤零零的标题。一页可在多组出现，计数按页去重。 */}
              {groupedRows(directory?.groups ?? [], visible).map(
                ({ name, rows: members }, _index, all) => (
                  <Fragment key={name ?? ""}>
                    {(all.length > 1 || name !== null) && (
                      <li className="luna-topics__group">
                        <h3 className="luna-topics__group-title">
                          {name ?? t("topics.otherGroup")}
                        </h3>
                      </li>
                    )}
                    {members.map((row) => (
                      <li
                        key={row.path}
                        className="luna-topics__row"
                        aria-current={selectedPath === row.path || undefined}
                        onContextMenu={(event) => onRowMenu(event, row)}
                      >
                        <button
                          type="button"
                          className="luna-topics__main"
                          title={row.title}
                          onClick={() => onOpen(row.path)}
                        >
                          <span className="luna-topics__title">{row.title}</span>
                          <SpaceBadge space={row.space} />
                          {hasNewContent(row) && <NewContentDot />}
                        </button>
                        {/* 右键之外再给一个可聚焦的入口：只留右键等于对键盘用户不存在。 */}
                        <IconButton
                          className="luna-topics__menu"
                          density="sm"
                          label={t("topics.rowMenu", { title: row.title })}
                          icon={<EllipsisIcon size={14} />}
                          onClick={(event) => onRowMenu(event, row)}
                        />
                      </li>
                    ))}
                  </Fragment>
                ),
              )}
            </ul>
          )}
        </>
      )}
    </section>
  );
}

/** 按 Rust 下发的分组取出当前可见的行；过滤后变空的组不出现。 */
function groupedRows(
  groups: TopicDirectoryGroupDto[],
  visible: TopicDirectoryRowDto[],
): { name: string | null; rows: TopicDirectoryRowDto[] }[] {
  const byPath = new Map(visible.map((row) => [row.path, row]));
  return groups
    .map((group) => ({
      name: group.name,
      rows: group.paths.flatMap((path) => {
        const row = byPath.get(path);
        return row ? [row] : [];
      }),
    }))
    .filter((group) => group.rows.length > 0);
}
