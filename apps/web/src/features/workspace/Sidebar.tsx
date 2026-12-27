/**
 * 侧栏（PRD-21-011 / 022 / 024 / 040 / 041 / 042）：标题与路径搜索（即时，WASM 里按名字比较键匹配）或正文搜索
 * （在浏览器里建的全文索引）、文件夹树（与桌面同一个排序函数）、「最近」（按修改时间）、标签与最近删除；树里可以多选（⌘ / Ctrl 点、⇧ 点一段，或行菜单的「选择」）成批移动与删除；「新建笔记 /
 * 新建文件夹」落在当前文件夹——最近点开的那个文件夹，或正在看的那一篇所在的文件夹，都没有就是库的根。
 */

import { useEffect, useId, useRef, useState, type KeyboardEvent, type MouseEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { EditorMenuEntry } from "@lunarca/editor-core/editor-host";
import { DRAG_GHOST_OFFSET_PX } from "@lunarca/editor-core/pointer-drag";
import { sortTreeChildren } from "@lunarca/editor-core/tree-sort";
import { ClockIcon, CloseIcon, EllipsisIcon, FileIcon, FileTextIcon, FolderIcon, FolderOpenIcon, FolderPlusIcon, PlusIcon, SearchIcon, SortIcon } from "@lunarca/editor-core/Icon";
import type { FileSummary, TreeNode, WrittenFile } from "../../worker/protocol";
import type { WorkerClient } from "../../worker/worker-client";
import { cssVariables } from "../../lib/css-variables";
import { displayName } from "../../lib/display-name";
import { EmptyState, Spinner } from "../../lib/empty-state";
import { WebMenuButton, webEditorUi } from "../editor/web-editor-ui";
import { DesktopDownload } from "../vaults/VaultPicker";
import { FileList } from "../library/FileList";
import { FulltextGate } from "../library/FulltextGate";
import { FulltextResults } from "../library/FulltextResults";
import { RecentlyDeleted } from "../library/RecentlyDeleted";
import { TagPanel } from "../library/TagPanel";
import type { Fulltext } from "../library/use-fulltext";
import { useTreeDrag } from "./tree-drag";

export interface SidebarProps {
  client: WorkerClient;
  /** 顶上的库切换。 */
  vaultSwitcher: ReactNode;
  /** 当前文件夹（「新建笔记 / 新建文件夹」落在这里）；点开文件夹或文件夹里的一篇时经 `onFolder` 换。 */
  folder: string;
  onFolder(path: string): void;
  tree: TreeNode[];
  recent: FileSummary[];
  selectedId: string | null;
  /** 打开的那一篇的路径：换篇时把它所在的文件夹一路展开（链接、搜索、最近打开的都看得到）。 */
  selectedPath: string | null;
  onSelect(file: FileSummary, line?: number): void;
  /** 写入闸关着（只读）时不能新建。 */
  canCreate: boolean;
  onNewNote(dir: string): void;
  onNewFolder(dir: string): void;
  /** 树里一行的菜单（右键与行尾的按钮同一份）。 */
  entriesFor(node: TreeNode): EditorMenuEntry[];
  /** 选中的一批能做什么。 */
  batchEntriesFor(nodes: readonly TreeNode[]): EditorMenuEntry[];
  /** 拖进某个文件夹（`dir` 为空是根）：与「移动」同一条路（只读时不会收到）。 */
  onMoveInto(nodes: readonly TreeNode[], dir: string): void;
  fulltext: Fulltext;
  /** 在正文里点了一个标签：切到标签页签、列出带它的笔记（每点一次是一个新对象），切过去就交还。 */
  openTag: { tag: string } | null;
  onTagOpened(): void;
  /** 面包屑里点了一段文件夹：切到文件页签、设成当前文件夹、树里展开到那里并让它可见，做完就交还。 */
  revealFolder: { path: string } | null;
  onFolderRevealed(): void;
  /** 从「最近删除」恢复了一个文件。 */
  onRestored(file: WrittenFile): void;
}

export const SIDEBAR_ID = "luna-web-sidebar";

type Tab = "tree" | "recent" | "tags" | "trash";
const TABS: readonly Tab[] = ["tree", "recent", "tags", "trash"];

const SORTS = ["name", "mtime"] as const;
type Sort = (typeof SORTS)[number];
const SORT_KEY = "luna:web-tree-sort";

function storedSort(): Sort {
  try {
    return window.localStorage.getItem(SORT_KEY) === "mtime" ? "mtime" : "name";
  } catch {
    return "name";
  }
}

/** 此刻看得见的行，自上而下（⇧ 点选一段按它算）。 */
function visibleRows(nodes: readonly TreeNode[], expanded: ReadonlySet<string>, sort: Sort): TreeNode[] {
  return sortTreeChildren(nodes, sort).flatMap((node) =>
    node.is_dir && expanded.has(node.path) ? [node, ...visibleRows(node.children, expanded, sort)] : [node],
  );
}

function nodesAt(nodes: readonly TreeNode[], paths: ReadonlySet<string>): TreeNode[] {
  return nodes.flatMap((node) => [...(paths.has(node.path) ? [node] : []), ...nodesAt(node.children, paths)]);
}

function summaryOf(node: TreeNode): FileSummary | null {
  return node.file_id === null
    ? null
    : { file_id: node.file_id, path: node.path, name: node.name, size: node.size ?? 0, mtime_ms: node.mtime_ms };
}

const ROW = ".luna-web-tree__row";

function nodeName(node: TreeNode): string {
  return node.is_dir ? node.name : displayName(node.name);
}

function RowIcon({ node, open }: { node: TreeNode; open: boolean }) {
  const Icon = node.is_dir ? (open ? FolderOpenIcon : FolderIcon) : /\.md$/i.test(node.name) ? FileTextIcon : FileIcon;
  return <Icon size={16} className="luna-web-tree__icon" />;
}

export function hasFolder(nodes: readonly TreeNode[], path: string): boolean {
  return nodes.some((node) => node.is_dir && (node.path === path || (path.startsWith(`${node.path}/`) && hasFolder(node.children, path))));
}

/** 保留原生按钮的 Tab / Enter / 空格；方向键只移动焦点，打开笔记由用户确认。 */
function navigateFolders(event: KeyboardEvent<HTMLDivElement>) {
  const button = event.target;
  if (!(button instanceof HTMLButtonElement) || !button.matches(ROW) || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
  const buttons = Array.from(event.currentTarget.querySelectorAll<HTMLButtonElement>(ROW));
  const index = buttons.indexOf(button);
  const expanded = button.getAttribute("aria-expanded");
  switch (event.key) {
    case "ArrowDown": buttons[index + 1]?.focus(); break;
    case "ArrowUp": buttons[index - 1]?.focus(); break;
    case "Home": buttons[0]?.focus(); break;
    case "End": buttons.at(-1)?.focus(); break;
    case "ArrowRight":
      if (expanded === "false") button.click();
      else if (expanded === "true") button.closest("li")?.querySelector<HTMLButtonElement>(`:scope > ul ${ROW}`)?.focus();
      break;
    case "ArrowLeft":
      if (expanded === "true") button.click();
      else button.closest("ul")?.parentElement?.closest("li")?.querySelector<HTMLButtonElement>(ROW)?.focus();
      break;
    default: return;
  }
  event.preventDefault();
}

/** 树里的一行：名字，和行尾的菜单按钮（右键打开同一个菜单）。 */
function TreeRow({
  node,
  dir,
  entries,
  dropping,
  dragging,
  children,
}: {
  node: TreeNode;
  /** 它所在的文件夹：拖到一篇笔记上就是拖进这里。 */
  dir: string;
  entries: EditorMenuEntry[];
  /** 此刻拖着东西，落下会进这一行（文件夹）。 */
  dropping: boolean;
  dragging: boolean;
  children: ReactNode;
}) {
  const { t } = useTranslation("web");
  const label = t("nav.itemMenu", { name: node.name });
  return (
    <div
      className="luna-web-tree__item"
      data-drop-id={node.is_dir ? node.path : dir}
      data-drop-target={dropping || undefined}
      onContextMenu={(event) => {
        if (dragging) {
          event.preventDefault();
          return;
        }
        const trigger = event.currentTarget.querySelector<HTMLButtonElement>("[aria-haspopup]");
        if (!trigger) return;
        event.preventDefault();
        if (trigger.getAttribute("aria-expanded") === "false") trigger.click();
      }}
    >
      {children}
      {entries.length > 0 ? (
        <webEditorUi.MenuButton kind="icon" label={label} menuLabel={label} icon={<EllipsisIcon size={14} />} entries={entries} />
      ) : null}
    </div>
  );
}

interface TreeProps {
  expanded: ReadonlySet<string>;
  sort: Sort;
  selectedId: string | null;
  picked: ReadonlySet<string>;
  /** 点了一行（`dir` 是它所在的文件夹）。 */
  onRow(event: MouseEvent, node: TreeNode, dir: string): void;
  entriesFor(node: TreeNode): EditorMenuEntry[];
  /** 拖着东西时落下会进哪个文件夹（空串是根；`null` 是没有可落的）。 */
  dropDir: string | null;
  dragging: boolean;
  /** 在一行上按下：可能是拖拽的开头。 */
  onPress(event: React.PointerEvent, node: TreeNode): void;
}

function TreeLevel({ nodes, dir, ...tree }: TreeProps & { nodes: TreeNode[]; dir: string }) {
  return (
    // 行与行之间的缝隙也算落进这一层所在的文件夹。
    <ul className="luna-web-tree__level" data-drop-id={dir}>
      {sortTreeChildren(nodes, tree.sort).map((node) => {
        const open = node.is_dir && tree.expanded.has(node.path);
        return (
          <li key={node.path}>
            <TreeRow node={node} dir={dir} entries={tree.entriesFor(node)} dropping={node.is_dir && tree.dropDir === node.path} dragging={tree.dragging}>
              <button
                type="button"
                className={node.is_dir ? "luna-web-tree__row luna-web-tree__row--dir" : "luna-web-tree__row"}
                aria-label={node.name}
                title={node.name}
                data-tree-path={node.path}
                aria-expanded={node.is_dir ? open : undefined}
                aria-current={!node.is_dir && node.file_id === tree.selectedId ? "page" : undefined}
                aria-pressed={tree.picked.has(node.path) || undefined}
                onClick={(event) => tree.onRow(event, node, dir)}
                onPointerDown={(event) => tree.onPress(event, node)}
              >
                <RowIcon node={node} open={open} />
                <span className="luna-web-tree__label">{nodeName(node)}</span>
              </button>
            </TreeRow>
            {open ? <TreeLevel {...tree} nodes={node.children} dir={node.path} /> : null}
          </li>
        );
      })}
    </ul>
  );
}

export function Sidebar(props: SidebarProps) {
  const { client, tree, recent, selectedId, selectedPath, onSelect, canCreate, onNewNote, onNewFolder, entriesFor, onRestored, fulltext, openTag, folder, revealFolder } = props;
  const { t } = useTranslation("web");
  const [tab, setTab] = useState<Tab>("tree");
  const [focusTab, setFocusTab] = useState<Tab>("tree");
  const tabGroup = useId();
  const navRef = useRef<HTMLElement>(null);
  const [fulltextMode, setFulltextMode] = useState(false);
  const indexReady = fulltext.state.state === "ready";
  const [query, setQuery] = useState("");
  const searchBox = useRef<HTMLInputElement>(null);
  /** 标题没找到：带着搜的词改搜正文，没有索引就直接开始下载（能取消）。按钮随即消失，焦点还给搜索框。 */
  function searchText() {
    setFulltextMode(true);
    if (fulltext.state.state === "none") fulltext.start();
    searchBox.current?.focus();
  }
  const [results, setResults] = useState<FileSummary[] | null>(null);
  const [titlesFailed, setTitlesFailed] = useState(false);
  const [retry, setRetry] = useState(0);
  const [expanded, setExpanded] = useState<ReadonlySet<string>>(() => new Set());
  const [sort, setSort] = useState(storedSort);
  const [tag, setTag] = useState<string | null>(null);
  const [pickedPaths, setPickedPaths] = useState<ReadonlySet<string>>(() => new Set());
  const [anchor, setAnchor] = useState<string | null>(null);
  /** 从行菜单的「选择」开始的：之后点笔记就是加减选（触屏没有修饰键）。 */
  const [picking, setPicking] = useState(false);
  // 搬走或删掉的不在树里了，跟着退出选中。
  const picked = nodesAt(tree, pickedPaths);
  const scrollRef = useRef<HTMLDivElement>(null);
  const drag = useTreeDrag<TreeNode>({
    scroller: scrollRef,
    expanded,
    onExpand: (path) => setExpanded((current) => new Set(current).add(path)),
    onMove: (nodes, dir) => {
      props.onMoveInto(nodes, dir);
      clearPicked();
    },
  });

  useEffect(() => {
    if (!openTag) return;
    setTab("tags");
    setFocusTab("tags");
    setTag(openTag.tag);
    setQuery("");
    setFulltextMode(false);
    props.onTagOpened();
  }, [openTag]);

  useEffect(() => {
    if (!revealFolder) return;
    const parts = revealFolder.path.split("/");
    setTab("tree");
    setFocusTab("tree");
    setQuery("");
    setFulltextMode(false);
    props.onFolder(revealFolder.path);
    setExpanded((current) => {
      const next = new Set(current);
      parts.forEach((_, index) => next.add(parts.slice(0, index + 1).join("/")));
      return next;
    });
    props.onFolderRevealed();
    // 展开后的那一帧行才在 DOM 里。
    window.requestAnimationFrame(() => {
      [...(navRef.current?.querySelectorAll<HTMLElement>("[data-tree-path]") ?? [])]
        .find((row) => row.dataset.treePath === revealFolder.path)
        ?.scrollIntoView({ block: "nearest" });
    });
  }, [revealFolder]);

  useEffect(() => {
    let active = true;
    setResults(null);
    setTitlesFailed(false);
    if (!query.trim() || fulltextMode) {
      return;
    }
    void client.call("search_titles", { query }).then(
      (hits) => {
        if (active) setResults(hits);
      },
      () => {
        if (active) setTitlesFailed(true);
      },
    );
    return () => {
      active = false;
    };
  }, [client, query, tree, fulltextMode, retry]);

  useEffect(() => {
    if (!selectedPath) return;
    const parts = selectedPath.split("/").slice(0, -1);
    setExpanded((current) => {
      const next = new Set(current);
      parts.forEach((_, index) => next.add(parts.slice(0, index + 1).join("/")));
      return next.size === current.size ? current : next;
    });
  }, [selectedPath]);

  function toggle(path: string) {
    props.onFolder(path);
    setExpanded((current) => {
      const next = new Set(current);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  }

  function togglePick(path: string) {
    setAnchor(path);
    const next = new Set(picked.map((node) => node.path));
    if (!next.delete(path)) next.add(path);
    setPickedPaths(next);
  }

  function clearPicked() {
    setPickedPaths(new Set());
    setPicking(false);
  }

  function onRow(event: MouseEvent, node: TreeNode, dir: string) {
    if (event.shiftKey) {
      const rows = visibleRows(tree, expanded, sort).map((row) => row.path);
      const to = rows.indexOf(node.path);
      const from = Math.max(rows.indexOf(anchor ?? selectedPath ?? node.path), 0);
      setPickedPaths(new Set(rows.slice(Math.min(from, to), Math.max(from, to) + 1)));
      return;
    }
    if (event.metaKey || event.ctrlKey || (picking && picked.length > 0 && !node.is_dir)) {
      togglePick(node.path);
      return;
    }
    if (!picking) clearPicked();
    setAnchor(node.path);
    if (node.is_dir) {
      toggle(node.path);
      return;
    }
    const file = summaryOf(node);
    if (!file) return;
    props.onFolder(dir);
    onSelect(file);
  }

  /** 在一行上按下：在选中的里面就整批一起拖，否则只拖这一行。只读时不拖。 */
  function onPress(event: React.PointerEvent, node: TreeNode) {
    if (!canCreate) return;
    drag.press(event, pickedPaths.has(node.path) ? picked : [node]);
  }

  function rowEntries(node: TreeNode): EditorMenuEntry[] {
    const on = picked.includes(node);
    if (on && picked.length > 1) return props.batchEntriesFor(picked);
    const entries = entriesFor(node);
    if (entries.length === 0) return entries;
    return [
      {
        kind: "action",
        id: "select",
        label: t("nav.select"),
        checked: on,
        onSelect: () => {
          if (picked.length === 0) setPicking(true);
          togglePick(node.path);
        },
      },
      ...entries,
    ];
  }

  return (
    <nav ref={navRef} id={SIDEBAR_ID} className="luna-web-sidebar" aria-label={t("nav.label")}>
      <div className="luna-web-sidebar__vault">{props.vaultSwitcher}</div>
      <div className="luna-web-sidebar__create">
        <button
          type="button"
          className="luna-web-button luna-web-button--primary luna-web-sidebar__new"
          disabled={!canCreate}
          title={folder ? t("nav.inFolder", { folder }) : t("nav.inRoot")}
          onClick={() => onNewNote(folder)}
        >
          <PlusIcon size={16} />
          {t("nav.newNote")}
        </button>
        <button
          type="button"
          className="luna-web-icon-button"
          disabled={!canCreate}
          aria-label={t("nav.newFolder")}
          title={t("nav.newFolder")}
          onClick={() => onNewFolder(folder)}
        >
          <FolderPlusIcon size={16} />
        </button>
        {tab === "tree" ? (
          <WebMenuButton
            kind="icon"
            label={t("nav.sort")}
            icon={<SortIcon size={16} />}
            entries={SORTS.map((option) => ({
              kind: "action",
              id: option,
              label: t(`nav.sortBy.${option}`),
              checked: sort === option,
              onSelect: () => {
                setSort(option);
                try {
                  window.localStorage.setItem(SORT_KEY, option);
                } catch {
                  // 存不了：这一页照常换。
                }
              },
            }))}
          />
        ) : (
          // 非文件夹页签没有排序：留着置灰的按钮，「新建笔记」不跟着变宽。
          <button type="button" className="luna-web-icon-button" disabled aria-label={t("nav.sort")} title={t("nav.sort")}>
            <SortIcon size={16} />
          </button>
        )}
      </div>
      <div className="luna-web-sidebar__search">
        <label className="luna-web-sidebar__query">
          <span className="luna-web-visually-hidden">{fulltextMode ? t("search.fulltext") : t("search.label")}</span>
          <SearchIcon size={14} className="luna-web-sidebar__query-icon" />
          <input
            ref={searchBox}
            className="luna-web-input luna-web-input--sm"
            type="search"
            placeholder={fulltextMode ? t("search.fulltextPlaceholder") : t("search.placeholder")}
            value={query}
            onChange={(event) => setQuery(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape" && query) {
                event.preventDefault();
                setQuery("");
              }
            }}
          />
          {query ? (
            <button type="button" className="luna-web-sidebar__clear" aria-label={t("search.clear")} title={t("search.clear")} onClick={() => setQuery("")}>
              <CloseIcon size={12} />
            </button>
          ) : null}
        </label>
        {/* 搜索范围开关：字写明「正文」，开着是强调色的按下态，提示说清点了会怎样。 */}
        <button
          type="button"
          className="luna-web-sidebar__scope"
          aria-pressed={fulltextMode}
          aria-label={t("search.fulltext")}
          title={fulltextMode ? t("search.fulltextOn") : t("search.fulltextOff")}
          onClick={() => setFulltextMode((on) => !on)}
        >
          <FileTextIcon size={14} />
          {t("search.scope")}
        </button>
      </div>
      {fulltextMode && (!indexReady || query.trim()) ? (
        <div className="luna-web-sidebar__scroll">{indexReady ? (
          <FulltextResults client={client} query={query} selectedId={selectedId} onSelect={onSelect} />
        ) : (
          <FulltextGate fulltext={fulltext} />
        )}</div>
      ) : query.trim() && !fulltextMode ? (
        <div className="luna-web-sidebar__scroll">{titlesFailed ? (
          <div>
            <p className="luna-web-error" role="alert">{t("search.failed")}</p>
            <button type="button" className="luna-web-button" onClick={() => setRetry((n) => n + 1)}>{t("common.retry")}</button>
          </div>
        ) : results === null ? (
          <Spinner block />
        ) : results.length > 0 ? (
          <FileList files={results} selectedId={selectedId} onSelect={onSelect} testId="search-results" />
        ) : (
          <EmptyState
            compact
            icon={<SearchIcon size={20} />}
            title={t("search.empty")}
            action={
              <button type="button" className="luna-web-button" onClick={searchText}>
                {t("search.fulltext")}
              </button>
            }
          />
        )}</div>
      ) : (
        <>
          <div className="luna-web-tabs" role="tablist" aria-label={t("nav.label")}
            onBlur={(event) => {
              if (!event.currentTarget.contains(event.relatedTarget)) setFocusTab(tab);
            }}
            onKeyDown={(event) => {
              if (event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
              const buttons = Array.from(event.currentTarget.querySelectorAll("button"));
              const index = buttons.indexOf(event.target as HTMLButtonElement);
              let next: number;
              switch (event.key) {
                case "Home": next = 0; break;
                case "End": next = buttons.length - 1; break;
                case "ArrowRight": next = (index + 1) % buttons.length; break;
                case "ArrowLeft": next = (index + buttons.length - 1) % buttons.length; break;
                default: return;
              }
              event.preventDefault();
              buttons[next]?.focus();
            }}>
            {TABS.map((option) => (
              <button
                key={option}
                type="button"
                role="tab"
                id={`${tabGroup}-tab-${option}`}
                aria-controls={`${tabGroup}-panel-${option}`}
                tabIndex={focusTab === option ? 0 : -1}
                onFocus={() => setFocusTab(option)}
                className="luna-web-tabs__tab"
                aria-selected={tab === option}
                onClick={() => { setTab(option); setFocusTab(option); }}
              >
                {t(`nav.${option}`)}
              </button>
            ))}
          </div>
          <div
            ref={scrollRef}
            className="luna-web-sidebar__scroll"
            data-drop-scope
            data-drop-id={tab === "tree" ? "" : undefined}
            data-drop-target={drag.dropDir === "" || undefined}
          >
            {TABS.map((option) => (
              <div key={option} role="tabpanel" hidden={tab !== option} tabIndex={0}
                id={`${tabGroup}-panel-${option}`} aria-labelledby={`${tabGroup}-tab-${option}`}>
                {tab !== option ? null : tab === "tags" ? (
                  indexReady ? (
                    <TagPanel client={client} selectedId={selectedId} onSelect={onSelect} tag={tag} onTag={setTag} />
                  ) : (
                    <FulltextGate fulltext={fulltext} />
                  )
                ) : tab === "trash" ? (
                  <RecentlyDeleted client={client} canRestore={canCreate} onRestored={onRestored} />
                ) : tab === "tree" ? (
                  tree.length > 0 ? (
                    <>
                      {picked.length > 0 ? (
                        <div className="luna-web-tree__batch" role="toolbar" aria-label={t("nav.selected", { count: picked.length })}>
                          <span role="status">{t("nav.selected", { count: picked.length })}</span>
                          {props.batchEntriesFor(picked).map((entry) =>
                            entry.kind === "action" ? (
                              <button key={entry.id} type="button" className="luna-web-button luna-web-button--quiet" onClick={entry.onSelect}>
                                {entry.label}
                              </button>
                            ) : null,
                          )}
                          <button type="button" className="luna-web-button luna-web-button--quiet" onClick={clearPicked}>
                            {t("nav.selectionClear")}
                          </button>
                        </div>
                      ) : null}
                      <div
                        className="luna-web-tree"
                        data-testid="note-tree"
                        onKeyDown={(event) => {
                          if (event.key === "Escape" && picked.length > 0) clearPicked();
                          else navigateFolders(event);
                        }}
                      >
                        <TreeLevel
                          nodes={tree}
                          dir=""
                          expanded={expanded}
                          sort={sort}
                          selectedId={selectedId}
                          picked={pickedPaths}
                          onRow={onRow}
                          entriesFor={rowEntries}
                          dropDir={drag.dropDir}
                          dragging={drag.active}
                          onPress={onPress}
                        />
                      </div>
                    </>
                  ) : (
                    <EmptyState compact icon={<FolderIcon size={20} />} title={t("tree.empty")} />
                  )
                ) : recent.length > 0 ? (
                  <FileList files={recent} selectedId={selectedId} onSelect={onSelect} testId="recent-list" />
                ) : (
                  <EmptyState compact icon={<ClockIcon size={20} />} title={t("tree.empty")} />
                )}
              </div>
            ))}
          </div>
        </>
      )}
      <DesktopDownload className="luna-web-sidebar__desktop" />
      {drag.payload ? (
        <div
          className="luna-web-drag-ghost"
          style={cssVariables({
            "--drag-x": `${drag.position.x + DRAG_GHOST_OFFSET_PX}px`,
            "--drag-y": `${drag.position.y + DRAG_GHOST_OFFSET_PX}px`,
          })}
        >
          {drag.payload.length === 1 ? nodeName(drag.payload[0]) : t("tree.dragCount", { count: drag.payload.length })}
        </div>
      ) : null}
    </nav>
  );
}
