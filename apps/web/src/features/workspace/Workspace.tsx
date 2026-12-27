/**
 * 已登录的工作区（PRD-21 §3.2–§3.4）：页头（品牌、快速打开、账户菜单）、侧栏（顶上换库，搜索 / 文件夹 / 最近、新建，底部下载桌面版）、主区（笔记的
 * 编辑器或附件）；空闲锁定在这里计时。小屏单栏：打开一篇时侧栏让位，「返回笔记列表」回去。
 *
 * 本页打开过、没存完的笔记都在 `SessionRegistry` 里：页面隐藏 / `pagehide` / 锁定 / 退出前一次冲刷；有没存上
 * 的改动时 `beforeunload` 拦截；会话在服务端结束时由 `App` 经 `unsavedProbe` 问到它们（PRD-21-004）。
 */

import { useEffect, useMemo, useRef, useState } from "react";
import { useTranslation } from "react-i18next";
import { classifyAssetTarget } from "@lunarca/editor-core/asset-kind";
import { isImeKeyEvent } from "@lunarca/editor-core/ime-key-event";
import { ChevronLeftIcon, NotebookIcon, PlusIcon, SearchIcon } from "@lunarca/editor-core/Icon";
import { EmptyState, Spinner } from "../../lib/empty-state";
import { formatShortcut } from "@lunarca/editor-core/shortcut-display";
import { AccountPage } from "../account/AccountPage";
import { useDialogs } from "../dialog/DialogHost";
import { DEFAULT_EDITOR_MODE, type EditorMode } from "../editor/editor-mode";
import { NotePanes } from "../editor/NotePanes";
import { cssVariables } from "../../lib/css-variables";
import { SidebarIcon } from "../../lib/sidebar-icon";
import { SessionRegistry, type UnsavedDraft } from "../editor/session-registry";
import { webEditorHost } from "../editor/web-editor-host";
import { HistoryPanel } from "../library/HistoryPanel";
import { NoteReader } from "../reader/NoteReader";
import { idleLockMs, readIdleLockSetting, type IdleLockSetting } from "../session/idle-lock";
import { useFulltext } from "../library/use-fulltext";
import { downloadFile } from "../../lib/download";
import { chooseTheme, storedTheme, type Theme } from "../../lib/theme";
import { useIdleTimer } from "../session/use-idle-timer";
import { readLastVault, writeLastVault } from "../vaults/last-vault";
import { VaultPicker, VaultSwitcher, type VaultListState } from "../vaults/VaultPicker";
import logo from "../session/lunarca-icon.svg";
import { saveErrorText } from "../../lib/error-message";
import type { FileSummary, OpenedVault, SealedDrafts, SessionSummary, TreeNode, VaultSummary, WrittenFile } from "../../worker/protocol";
import type { WorkerClient } from "../../worker/worker-client";
import { AccountMenu } from "./AccountMenu";
import { DraftCopyList } from "../session/UnsavedNotice";
import { useCompactLayout } from "./use-compact-layout";
import { QuickOpen } from "./QuickOpen";
import { hasFolder, Sidebar, SIDEBAR_ID } from "./Sidebar";
import { clampSidebar, SidebarResizer } from "./SidebarResizer";
import { DeleteReceipt } from "./DeleteReceipt";
import { codeOf, useFileActions } from "./use-file-actions";

export interface WorkspaceProps {
  client: WorkerClient;
  session: SessionSummary;
  onLock(): void;
  /** `resetEmail`：退出后直接去凭邮箱验证码设口令。 */
  onSignOut(resetEmail?: string): Promise<void>;
  /** 会话在服务端结束时，`App` 经它问「还有哪些没存上的改动」。 */
  unsavedProbe: { current: (() => UnsavedDraft[]) | null };
  /** 离线锁定时封存的改动：解锁后打开那个库、解开、接着存（TDD-17 §4）。 */
  sealed: SealedDrafts | null;
  onSealedRestored(): void;
}

/** 树里按 `file_id` 找到这个文件此刻的样子（别处改了名、移了位置）。 */
function findFile(nodes: readonly TreeNode[], fileId: string): FileSummary | null {
  for (const node of nodes) {
    if (node.is_dir) {
      const hit = findFile(node.children, fileId);
      if (hit) return hit;
    } else if (node.file_id === fileId) {
      return { file_id: fileId, path: node.path, name: node.name, size: node.size ?? 0, mtime_ms: node.mtime_ms };
    }
  }
  return null;
}

function filesIn(nodes: readonly TreeNode[]): FileSummary[] {
  return nodes.flatMap((node) =>
    node.is_dir
      ? filesIn(node.children)
      : node.file_id === null
        ? []
        : [{ file_id: node.file_id, path: node.path, name: node.name, size: node.size ?? 0, mtime_ms: node.mtime_ms }],
  );
}

type View = "notes" | "account";

const SIDEBAR_WIDTH_KEY = "luna:web-sidebar-width";
const SIDEBAR_COLLAPSED_KEY = "luna:web-sidebar-collapsed";

function storedSidebarWidth(): number | null {
  try {
    const width = parseFloat(window.localStorage.getItem(SIDEBAR_WIDTH_KEY) ?? "");
    return Number.isFinite(width) ? clampSidebar(width) : null;
  } catch {
    return null;
  }
}

function storedSidebarCollapsed(): boolean {
  try {
    return window.localStorage.getItem(SIDEBAR_COLLAPSED_KEY) === "1";
  } catch {
    return false;
  }
}

/** 页面可见时多久确认一次会话还在。 */
const SESSION_CHECK_MS = 60_000;

export function Workspace({ client, session, onLock, onSignOut, unsavedProbe, sealed, onSealedRestored }: WorkspaceProps) {
  const { t, i18n } = useTranslation("web");
  const dialogs = useDialogs();
  const compact = useCompactLayout();
  const [idleSetting, setIdleSetting] = useState<IdleLockSetting>(() => readIdleLockSetting(window.localStorage));
  const [theme, setTheme] = useState<Theme>(storedTheme);
  function changeTheme(next: Theme) {
    chooseTheme(next);
    setTheme(next);
  }

  const host = useMemo(() => webEditorHost(client), [client]);
  const registry = useMemo(
    () =>
      new SessionRegistry({
        call: (cmd, args) => client.call(cmd, args),
        conflictLabel: () => t("note.conflictLabel"),
        setTimeout: (run, ms) => window.setTimeout(run, ms),
        clearTimeout: (handle) => window.clearTimeout(handle as number),
      }),
    [client],
  );
  useEffect(() => () => registry.dispose(), [registry]);

  // 锁定由服务端执行：先冲刷没存上的改动，再锁（TDD-17 §4）。
  useIdleTimer(idleLockMs(idleSetting, session.keep_signed_in), () => {
    void registry.flushAll().finally(onLock);
  });

  // 页面开着时定期、切回来时立刻看一眼会话：被吊销的页面不留在屏幕上等下一次请求。
  useEffect(() => {
    const check = () => {
      if (document.visibilityState === "visible") void client.call("check_session", {}).catch(() => {});
    };
    const timer = window.setInterval(check, SESSION_CHECK_MS);
    window.addEventListener("focus", check);
    document.addEventListener("visibilitychange", check);
    return () => {
      window.clearInterval(timer);
      window.removeEventListener("focus", check);
      document.removeEventListener("visibilitychange", check);
    };
  }, [client]);

  const restoring = useRef(false);
  const [vaults, setVaults] = useState<VaultListState>({ kind: "loading" });
  const [opened, setOpened] = useState<(OpenedVault & { name: string | null }) | null>(null);
  const [openProblem, setOpenProblem] = useState<string | null>(null);
  const [selected, setSelected] = useState<FileSummary | null>(null);
  // 打开才发现不是文本的文件（扩展名认不出来）：记下来走附件页，切走再切回不用再试一次。
  const [notText, setNotText] = useState<ReadonlySet<string>>(() => new Set());
  const [revision, setRevision] = useState(0);
  const [view, setView] = useState<View>("notes");
  const [mode, setMode] = useState<EditorMode>(DEFAULT_EDITOR_MODE);
  const [writeGate, setWriteGate] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  /** 正在看哪一篇的版本历史（PRD-21-026）。 */
  const [historyOf, setHistoryOf] = useState<string | null>(null);
  const creatingRef = useRef(false);
  const [creating, setCreating] = useState(false);
  const [jump, setJump] = useState<{ fileId: string; line: number } | null>(null);
  /** 一批改名 / 删除正在做：关页面前拦一下。 */
  const busyRef = useRef<{ current: boolean } | null>(null);
  const fulltext = useFulltext(client, opened?.vault_id ?? null);
  const [infoOpen, setInfoOpen] = useState(false);
  const [quickOpen, setQuickOpen] = useState(false);
  const [sidebarWidth, setSidebarWidth] = useState<number | null>(storedSidebarWidth);
  function resizeSidebar(width: number | null) {
    setSidebarWidth(width);
    try {
      if (width === null) window.localStorage.removeItem(SIDEBAR_WIDTH_KEY);
      else window.localStorage.setItem(SIDEBAR_WIDTH_KEY, String(width));
    } catch {
      // 存不下就只在本页有效。
    }
  }
  const [sidebarCollapsed, setSidebarCollapsed] = useState(storedSidebarCollapsed);
  // 小屏是单栏（侧栏与笔记轮流占满），不存在「收起」。
  const sidebarHidden = sidebarCollapsed && !compact;
  function toggleSidebar() {
    setSidebarCollapsed((collapsed) => {
      try {
        window.localStorage.setItem(SIDEBAR_COLLAPSED_KEY, collapsed ? "0" : "1");
      } catch {
        // 存不下就只在本页有效。
      }
      return !collapsed;
    });
  }
  /** 正在找一条链接指向哪一篇。 */
  const [following, setFollowing] = useState(false);
  const [openTag, setOpenTag] = useState<{ tag: string } | null>(null);
  /** 面包屑里点了哪一段文件夹（每点一次是一个新对象），侧栏定位好就交还。 */
  const [revealFolder, setRevealFolder] = useState<{ path: string } | null>(null);
  /** 侧栏里最近点开的文件夹：侧栏与主区空状态的「新建笔记」都建在这里（改名、搬走、删掉了就回到库的根）。 */
  const [lastFolder, setLastFolder] = useState("");
  const folder = hasFolder(opened?.tree ?? [], lastFolder) ? lastFolder : "";
  const allFiles = useMemo(() => filesIn(opened?.tree ?? []), [opened?.tree]);
  const selectedRef = useRef(selected);
  selectedRef.current = selected;

  useEffect(() => {
    unsavedProbe.current = () => registry.unsavedDrafts();
    return () => {
      unsavedProbe.current = null;
    };
  }, [registry, unsavedProbe]);

  function gate(reason: string | null) {
    setWriteGate(reason);
    registry.setReadOnly(reason);
  }

  async function openVault(vault: VaultSummary): Promise<boolean> {
    setOpenProblem(null);
    setSelected(null);
    try {
      const result = await client.call("open_vault", { vault_id: vault.id });
      writeLastVault(window.localStorage, vault.id);
      setOpened({ ...result, name: vault.name });
      const state = await client.call("write_state", {}).catch(() => null);
      gate(state?.read_only ?? null);
      if (sealed?.vault_id === vault.id && !restoring.current) {
        restoring.current = true;
        registry.restore(await client.call("open_drafts", sealed));
        onSealedRestored();
      }
      return true;
    } catch (error) {
      setOpenProblem(codeOf(error).code);
      return false;
    }
  }

  /** 侧栏顶上换库：先存完这个库里没存上的改动；打不开就回到选库页，那里写着原因。 */
  async function switchVault(vault: VaultSummary) {
    await registry.flushAll();
    setView("notes");
    setLastFolder("");
    if (!(await openVault(vault))) setOpened(null);
  }

  /** 刚建好的库：列出来、打开、写一篇欢迎笔记并打开它（ADR-178 ③）。 */
  async function enterCreated(id: string) {
    const listed = await client.call("list_vaults", {});
    setVaults({ kind: "ready", vaults: listed });
    const vault = listed.find((item) => item.id === id);
    if (vault && (await openVault(vault))) await createNote("", t("vaults.welcomeBody"));
  }

  /** 用户点「新建笔记库」。 */
  async function createVault() {
    setVaults({ kind: "loading" });
    try {
      const { id } = await client.call("create_vault", { name: t("vaults.defaultName") });
      await enterCreated(id);
    } catch (error) {
      setVaults({ kind: "failed", code: codeOf(error).code });
    }
  }

  async function recheckPlan(): Promise<boolean> {
    const entitled = await client.call("sync_entitled", {});
    if (entitled) void loadVaults();
    return entitled;
  }

  async function loadVaults() {
    setVaults({ kind: "loading" });
    try {
      const listed = await client.call("list_vaults", {});
      if (listed.length === 0) {
        if (!(await client.call("sync_entitled", {}))) {
          setVaults({ kind: "not_entitled" });
          return;
        }
        const created = await client.call("create_default_vault", { email: session.account.email, name: t("vaults.defaultName") });
        if (created) {
          await enterCreated(created.id);
          return;
        }
        setVaults({ kind: "ready", vaults: await client.call("list_vaults", {}) });
        return;
      }
      const last = sealed?.vault_id ?? readLastVault(window.localStorage);
      const openable = listed.filter((vault) => !vault.locked_reason);
      // 记住的那个，或者（没有锁住的、也没有别的）唯一的一个：直接进去。
      const remembered = listed.find((vault) => vault.id === last && !vault.locked_reason) ?? (listed.length === 1 ? openable[0] : undefined);
      // 先打开再列出：直接进去时不闪一下选库页；打不开则回到选库页，那里写着原因。
      if (remembered) await openVault(remembered);
      setVaults({ kind: "ready", vaults: listed });
    } catch (error) {
      setVaults({ kind: "failed", code: codeOf(error).code });
    }
  }

  useEffect(() => {
    void loadVaults();
    return client.onEvent((event) => {
      if (event.event === "vault_read_only") {
        gate(event.reason);
        return;
      }
      if (event.event !== "vault_changed") return;
      setOpened((current) => (current && current.vault_id === event.vault_id ? { ...current, tree: event.tree, recent: event.recent } : current));
      registry.remoteChanged(event.changed);
      const current = selectedRef.current;
      if (current) {
        // 别处改了名、移了位置：跟着新路径走（同一个 file_id）。
        const moved = findFile(event.tree, current.file_id);
        if (moved && moved.path !== current.path) setSelected(moved);
        if (event.changed.includes("*") || event.changed.includes(current.file_id)) setRevision((n) => n + 1);
      }
    });
  }, [client]);

  // 页面隐藏 / 关闭时立即保存；有没存上的改动时拦住关闭（TDD-17 §5.2）；联网后立刻重发。
  useEffect(() => {
    const flush = () => void registry.flushAll();
    const onVisibility = () => {
      if (document.visibilityState === "hidden") flush();
    };
    const onBeforeUnload = (event: BeforeUnloadEvent) => {
      if (!registry.hasUnsaved() && !busyRef.current?.current) return;
      event.preventDefault();
      event.returnValue = "";
    };
    const onOnline = () => registry.retryAll();
    document.addEventListener("visibilitychange", onVisibility);
    window.addEventListener("pagehide", flush);
    window.addEventListener("beforeunload", onBeforeUnload);
    window.addEventListener("online", onOnline);
    return () => {
      document.removeEventListener("visibilitychange", onVisibility);
      window.removeEventListener("pagehide", flush);
      window.removeEventListener("beforeunload", onBeforeUnload);
      window.removeEventListener("online", onOnline);
    };
  }, [registry]);

  /** 从「最近删除」恢复了一个文件：打开它。 */
  async function restored(file: WrittenFile) {
    const summary = await client.call("file_by_path", { path: file.path }).catch(() => null);
    if (summary) {
      setHistoryOf(null);
      setSelected(summary);
    }
  }

  async function openPath(path: string) {
    const file = await client.call("file_by_path", { path }).catch(() => null);
    if (file) setSelected(file);
  }

  function openFile(file: FileSummary, line?: number) {
    setHistoryOf(null);
    setSelected(file);
    setJump(line === undefined ? null : { fileId: file.file_id, line });
    if (line !== undefined && mode === "reading") setMode("live");
  }

  /**
   * 打开 `[[target]]`：指得到就打开（写了 `#标题` / `#^块` 就到那一处）；还没有这一篇时按写的名字新建。
   * 认别名要全部正文，第一次会等一会儿；等的时候换了笔记就不再跳走。
   */
  async function openWikiLink(from: string, target: string, create: boolean) {
    setNotice(null);
    setFollowing(true);
    const origin = selectedRef.current?.file_id;
    try {
      const { path, missing } = await client.call("locate_wikilink", { note_path: from, target });
      if (selectedRef.current?.file_id !== origin) return;
      if (missing) {
        if (create && writeGate === null) await createAt(path, "");
        return;
      }
      const file = await client.call("file_by_path", { path });
      if (!file) return;
      let line: number | null = null;
      if (target.includes("#")) {
        const text = registry.get(file.file_id)?.text() ?? (await client.call("read", { file_id: file.file_id })).text;
        line = await client.call("fragment_line", { text, target });
      }
      setHistoryOf(null);
      setSelected(file);
      setJump(line === null ? null : { fileId: file.file_id, line });
    } catch (error) {
      fail(error);
    } finally {
      setFollowing(false);
    }
  }

  // ⌘\ / Ctrl+\：收起 / 展开侧栏（编辑器里有焦点也生效；输入法组字中的那一下不碰）。
  useEffect(() => {
    if (!opened || view !== "notes" || compact) return;
    const onKey = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey || event.key !== "\\" || isImeKeyEvent(event)) return;
      event.preventDefault();
      toggleSidebar();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [opened !== null, view, compact]);

  // ⌘O / Ctrl+O：快速打开（与桌面同一个键）。
  useEffect(() => {
    if (!opened || view !== "notes") return;
    const onKey = (event: KeyboardEvent) => {
      if (!(event.metaKey || event.ctrlKey) || event.shiftKey || event.altKey || event.key.toLowerCase() !== "o") return;
      event.preventDefault();
      if (!document.querySelector("dialog[open]")) setQuickOpen(true);
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [opened !== null, view]);

  async function download(file: FileSummary) {
    setNotice(null);
    try {
      await registry.get(file.file_id)?.flush();
      await downloadFile(client, file.file_id);
    } catch (error) {
      fail(error);
    }
  }

  function fail(error: unknown) {
    const { code, param } = codeOf(error);
    setNotice(saveErrorText(t, code, param, i18n.language));
  }

  /** 新建（PRD-21-022）：默认路径与桌面同一套命名，交给 Worker。 */
  function newNote(dir: string) {
    return createNote(dir, "");
  }

  async function createNote(dir: string, text: string) {
    if (creatingRef.current) return;
    creatingRef.current = true;
    setCreating(true);
    setNotice(null);
    try {
      await createAt(await client.call("new_note_path", { dir, text, fallback_prefix: t("note.untitled") }), text);
    } catch (error) {
      fail(error);
    } finally {
      creatingRef.current = false;
      setCreating(false);
    }
  }

  async function createAt(path: string, text: string) {
    const created = await client.call("create", { path, text });
    const summary = await client.call("file_by_path", { path: created.path });
    setHistoryOf(null);
    const file = summary ?? { file_id: created.file_id, path: created.path, name: created.path, size: 0, mtime_ms: null };
    setSelected(file);
    // 光标落在正文末尾，新建完直接能打字。
    setJump({ fileId: file.file_id, line: text.split("\n").length });
    if (mode === "reading") setMode("live");
    setView("notes");
  }

  /** 新建文件夹：空文件夹不同步，所以在里面新建第一篇笔记时它才出现（PRD-21-011）。 */
  async function newFolder(dir: string) {
    setNotice(null);
    const name = await dialogs.prompt({
      title: t("note.folder.title"),
      description: t("note.folder.hint"),
      label: t("note.folder.label"),
      value: "",
      confirmLabel: t("note.folder.confirm"),
    });
    if (name === null) return;
    try {
      await newNote(await client.call("child_path", { dir, name }));
    } catch (error) {
      fail(error);
    }
  }

  const files = useFileActions({
    client,
    registry,
    vaultId: opened?.vault_id ?? null,
    tree: opened?.tree ?? [],
    readOnly: writeGate,
    onNotice: setNotice,
    onOpen: setSelected,
    onNewNote: (dir) => void newNote(dir),
    onDeleted: (fileIds) => {
      for (const fileId of fileIds) registry.discard(fileId);
      const current = selectedRef.current;
      if (!current || !fileIds.includes(current.file_id)) return null;
      setSelected(null);
      return current.file_id;
    },
    // 等的这一会儿里已经打开了别的：不抢过来。
    onRestored: (file) => {
      if (selectedRef.current === null) void restored(file);
    },
  });
  busyRef.current = files.busy;

  const shell = useRef<HTMLDivElement>(null);
  const endingSession = useRef(false);
  async function signOut(beforeEnd?: () => Promise<unknown>, resetEmail?: string) {
    if (endingSession.current) return;
    endingSession.current = true;
    try {
      await registry.flushAll();
      if (!shell.current) return;
      const drafts = registry.unsavedDrafts();
      if (drafts.length && !await dialogs.confirm({
        title: t("note.signOutUnsaved.title"),
        description: t("note.signOutUnsaved.body", { count: drafts.length }),
        content: <DraftCopyList drafts={drafts} />,
        confirmLabel: t("note.signOutUnsaved.confirm"),
      })) return;
      if (!shell.current) return;
      shell.current.inert = true;
      await beforeEnd?.();
      if (shell.current) await onSignOut(resetEmail);
    } finally {
      if (shell.current) shell.current.inert = false;
      endingSession.current = false;
    }
  }

  const isNote = selected !== null && classifyAssetTarget(selected.path) === null && !notText.has(selected.file_id);

  return (
    <div ref={shell} className="luna-web-shell" data-note-open={selected ? "true" : undefined}>
      <header className="luna-web-header">
        {opened && view === "notes" && !compact ? (
          <button
            type="button"
            className="luna-web-icon-button"
            aria-label={t("nav.sidebar")}
            title={t(sidebarHidden ? "nav.sidebarShow" : "nav.sidebarHide", { shortcut: formatShortcut("cmd_or_ctrl+backslash") })}
            aria-expanded={!sidebarHidden}
            aria-controls={SIDEBAR_ID}
            aria-keyshortcuts={"Meta+\\ Control+\\"}
            onClick={toggleSidebar}
          >
            <SidebarIcon />
          </button>
        ) : null}
        <span className="luna-web-header__brand">
          <img className="luna-web-header__logo" src={logo} alt="" />
          {t("app.name")}
        </span>
        <div className="luna-web-header__end">
          {opened && view === "notes" && !compact ? (
            <button
              type="button"
              className="luna-web-icon-button"
              aria-label={t("quickOpen.title")}
              title={t("quickOpen.hint", { shortcut: formatShortcut("cmd_or_ctrl+o") })}
              aria-keyshortcuts="Meta+O Control+O"
              onClick={() => setQuickOpen(true)}
            >
              <SearchIcon size={16} />
            </button>
          ) : null}
          <AccountMenu
            email={session.account.email}
            theme={theme}
            onTheme={changeTheme}
            onAccount={() => setView("account")}
            onSignOut={() => void signOut()}
          />
        </div>
      </header>
      {view === "account" ? (
        <main className="luna-web-main">
          <AccountPage
            client={client}
            session={session}
            idleSetting={idleSetting}
            onIdleSettingChange={setIdleSetting}
            theme={theme}
            onThemeChange={changeTheme}
            onBack={() => setView("notes")}
            onSignOut={signOut}
          />
        </main>
      ) : opened ? (
        <div
          className="luna-web-body"
          data-sidebar-collapsed={sidebarHidden || undefined}
          style={sidebarWidth === null ? undefined : cssVariables({ "--web-sidebar-inline": `${sidebarWidth}rem` })}
        >
          <Sidebar
            key={opened.vault_id}
            vaultSwitcher={
              <VaultSwitcher
                vaults={vaults.kind === "ready" ? vaults.vaults : []}
                currentId={opened.vault_id}
                currentName={opened.name}
                onSwitch={(vault) => void switchVault(vault)}
              />
            }
            folder={folder}
            onFolder={setLastFolder}
            client={client}
            tree={opened.tree}
            recent={opened.recent}
            selectedId={selected?.file_id ?? null}
            selectedPath={selected?.path ?? null}
            onSelect={openFile}
            canCreate={writeGate === null && !creating}
            onNewNote={(dir) => void newNote(dir)}
            onNewFolder={(dir) => void newFolder(dir)}
            entriesFor={files.entries}
            batchEntriesFor={files.batchEntries}
            onMoveInto={(nodes, dir) => void files.moveInto(nodes, dir)}
            fulltext={fulltext}
            openTag={openTag}
            onTagOpened={() => setOpenTag(null)}
            revealFolder={revealFolder}
            onFolderRevealed={() => setRevealFolder(null)}
            onRestored={(file) => void restored(file)}
          />
          {compact || sidebarHidden ? null : <SidebarResizer width={sidebarWidth} onChange={resizeSidebar} />}
          <main className="luna-web-main luna-web-reader">
            {following ? <Spinner block /> : null}
            {notice ? (
              <p className="luna-web-error" role="alert" data-testid="workspace-notice">
                {notice}
              </p>
            ) : null}
            {selected ? (
              <>
                <div className="luna-web-reader__toolbar">
                  <button type="button" className="luna-web-button luna-web-button--quiet luna-web-reader__back" onClick={() => setSelected(null)}>
                    <ChevronLeftIcon size={16} />
                    {t("reader.back")}
                  </button>
                  {/* 笔记的版本历史在笔记页头的「文件操作」菜单里。 */}
                  {historyOf !== selected.file_id && !isNote ? (
                    <button type="button" className="luna-web-button luna-web-button--quiet" onClick={() => setHistoryOf(selected.file_id)}>
                      {t("history.open")}
                    </button>
                  ) : null}
                </div>
                {historyOf === selected.file_id ? (
                  <HistoryPanel
                    client={client}
                    file={selected}
                    readOnly={writeGate}
                    beforeRestore={async () => {
                      await registry.get(selected.file_id)?.flush();
                    }}
                    onBack={() => setHistoryOf(null)}
                    onOpenPath={(path) => void openPath(path)}
                    onRestored={() => setRevision((n) => n + 1)}
                  />
                ) : isNote ? (
                  <NotePanes
                    client={client}
                    host={host}
                    registry={registry}
                    compact={compact}
                    jump={jump}
                    onJumpHandled={() => setJump(null)}
                    onHistory={(file) => {
                      setSelected(file);
                      setHistoryOf(file.file_id);
                    }}
                    file={selected}
                    mode={mode}
                    onModeChange={setMode}
                    readOnly={writeGate}
                    onOpenPath={(path) => void openPath(path)}
                    onOpenWikiLink={(from, target, create) => void openWikiLink(from, target, create)}
                    onOpenTag={(tag) => {
                      setOpenTag({ tag });
                      if (compact) setSelected(null);
                    }}
                    onOpenFolder={(path) => {
                      setRevealFolder({ path });
                      if (compact) setSelected(null);
                    }}
                    fulltext={fulltext}
                    infoOpen={infoOpen}
                    onToggleInfo={() => setInfoOpen((open) => !open)}
                    onDownload={(file) => void download(file)}
                    onNotText={(fileId) => setNotText((known) => new Set(known).add(fileId))}
                    onNotice={setNotice}
                    onRename={(file) => void files.rename(file)}
                    onRenameTo={files.renameTo}
                    onMove={(file) => void files.move(file)}
                    onDelete={(file) => void files.remove(file)}
                  />
                ) : (
                  <NoteReader client={client} file={selected} revision={revision} />
                )}
              </>
            ) : following ? null : (
              <EmptyState
                icon={<NotebookIcon size={24} />}
                title={t("reader.empty")}
                action={
                  <>
                    {writeGate === null ? (
                      <button
                        type="button"
                        className="luna-web-button luna-web-button--primary"
                        disabled={creating}
                        title={folder ? t("nav.inFolder", { folder }) : t("nav.inRoot")}
                        onClick={() => void newNote(folder)}
                      >
                        <PlusIcon size={16} />
                        {t("nav.newNote")}
                      </button>
                    ) : null}
                    <button
                      type="button"
                      className="luna-web-button luna-web-button--quiet"
                      aria-keyshortcuts="Meta+O Control+O"
                      onClick={() => setQuickOpen(true)}
                    >
                      {t("quickOpen.title")}
                      <kbd className="luna-web-kbd">{formatShortcut("cmd_or_ctrl+o")}</kbd>
                    </button>
                  </>
                }
              />
            )}
          </main>
        </div>
      ) : (
        <main className="luna-web-main">
          {openProblem ? (
            <p className="luna-web-error" role="alert" data-testid="vault-open-error">
              {t(`error.${openProblem}`, { defaultValue: t("error.generic", { code: openProblem }) })}
            </p>
          ) : null}
          <VaultPicker onCreate={() => void createVault()} state={vaults} onOpen={(vault) => void openVault(vault)} onRetry={() => void loadVaults()} onRecheck={recheckPlan} />
        </main>
      )}
      {quickOpen && opened ? (
        <QuickOpen
          files={allFiles}
          recent={opened.recent}
          onOpen={(file) => {
            setQuickOpen(false);
            openFile(file);
          }}
          onCreate={
            writeGate === null && !creating
              ? (title) => {
                  setQuickOpen(false);
                  void createNote(folder, `# ${title}\n\n`);
                }
              : undefined
          }
          onClose={() => setQuickOpen(false)}
        />
      ) : null}
      <DeleteReceipt receipt={files.receipt} onDismiss={files.dismissReceipt} />
    </div>
  );
}
