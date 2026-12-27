/**
 * 网页上的一篇笔记（PRD-21-020 / 021 / 030 / 031）：与桌面同一套编辑器（`@lunarca/editor-core/markdown-editor`），
 * 三种模式与桌面同名同序（实时预览 / 源码 / 阅读，默认实时预览），与桌面同一条格式工具条与斜杠菜单（桌面专属的
 * 模板条目不出现），自动保存与四种保存状态、别处改了的横幅（「查看对比」是逐行差异，算法在 WASM，
 * 与桌面同一份）、已合并的提示（可撤回）、冲突副本、只读（写入闸）。保存与合并的编排在 `NoteSession`，这里只渲染。
 * 笔记 AI（PRD-21-060 / 061）：工具条上的「AI」、斜杠菜单的 AI 与 ⌘J 打开面板；有选区作用于选区，否则作用于光标处；
 * 落地是一笔进撤销栈的编辑，横条上「撤销」一键回到落地前。标了只在本机处理的笔记没有 AI 入口。
 *
 * 一个编辑器实例跨笔记复用：换篇时把上一篇的状态收回它的 `NoteSession`（没存上的改动、撤销历史、光标都
 * 跟着它），换上这一篇的。
 */

import { chooseFiles } from "../media/choose-files";
import { UploadNotice } from "../media/UploadNotice";
import { Suspense, useCallback, useEffect, useMemo, useRef, useState, useSyncExternalStore } from "react";
import { useTranslation } from "react-i18next";
import { history, undo } from "@codemirror/commands";
import { Compartment, EditorState, Transaction, type Extension } from "@codemirror/state";
import { NoteHeader } from "./NoteHeader";
import { NoteTitle } from "./NoteTitle";
import type { Progress, ReportProgress } from "../../lib/progress";
import { EditorView, keymap, placeholder } from "@codemirror/view";
import { AiLandedToast } from "@lunarca/editor-core/AiLandedToast";
import { landingTransaction, type FloatingMenuLanding } from "@lunarca/editor-core/ai-landing";
import {
  aiRangeOf,
  aiSessionExtension,
  aiSessionKeymap,
  contextAround,
  flashLandedRange,
  setAiRange,
  textBeforeCursor,
} from "@lunarca/editor-core/ai-session";
import { SparklesIcon } from "@lunarca/editor-core/Icon";
import { formatShortcut } from "@lunarca/editor-core/shortcut-display";
import { parseOutline } from "@lunarca/editor-core/outline";
import { readingHeadings } from "@lunarca/editor-core/reading-view";
import { ReadingView } from "@lunarca/editor-core/ReadingView";
import { DiffView, type LineDiff } from "@lunarca/editor-core/DiffView";
import { runEditorFormatAction, type EditorActionDeps, type EditorFormatAction } from "@lunarca/editor-core/editor-actions";
import { formatStateAt, type FormatState } from "@lunarca/editor-core/format-commands";
import { FormatToolbar } from "@lunarca/editor-core/FormatToolbar";
import { editorPhrases, livePreviewExtensions, markdownEditorExtensions } from "@lunarca/editor-core/markdown-editor";
import type { SlashCommand } from "@lunarca/editor-core/slash-commands";
import { webMarkdownHost } from "../../lib/markdown-host";
import { saveErrorText } from "../../lib/error-message";
import { startsWithH1 } from "../../lib/note-title";
import { Spinner } from "../../lib/empty-state";
import type { FileSummary, WrittenFile } from "../../worker/protocol";
import { WorkerError, type WorkerClient } from "../../worker/worker-client";
import { webReadingVault } from "../reader/web-reading-vault";
import { deleteAllowed, type EditorMode } from "./editor-mode";
import type { Fulltext } from "../library/use-fulltext";
import { NoteInfo } from "./NoteInfo";
import type { NoteSession, SessionSnapshot } from "./note-session";
import type { SessionRegistry } from "./session-registry";
import { subscribeTabFocusMode, tabFocusModeEnabled } from "@lunarca/editor-core/tab-focus-mode";
import type { WebEditorHost } from "./web-editor-host";
import { webEditorUi } from "./web-editor-ui";
import { AI_TOGGLE_SHORTCUT, NoteAiPanel, type NoteAiControls, type NoteAiScope } from "./NoteAiPanel";
import type { NoteAiInput } from "../../worker/protocol";
import { voiceCloneEditor } from "../../app/voice-clone-slot";

/** 「已合并别处的改动」提示停留多久（之后撤回就不再提供）。 */
const MERGED_NOTICE_MS = 10_000;
/** AI 落地的渐隐高亮停多久（与桌面同一档）。 */
const LANDED_HIGHLIGHT_MS = 2_600;
/** 改完多久再核一次「只在本机处理」（frontmatter 可能刚被改）。 */
const LOCAL_ONLY_RECHECK_MS = 400;

const IDLE_SNAPSHOT: SessionSnapshot = { status: { kind: "saved" }, remoteRev: null, gone: false, merged: null, conflictCopy: null };
const NO_SUBSCRIPTION = () => () => {};
const NO_FORMAT: FormatState = { strong: false, em: false, del: false, code: false, heading: 0, bullet: false, ordered: false, task: false, quote: false };

/** 等阅读面画完：图片都载完、连续几次看都没有变化；最多等一会儿就照现在的样子来。 */
async function settled(article: HTMLElement): Promise<void> {
  let before = "";
  let still = 0;
  for (let tries = 0; tries < 50 && still < 3; tries += 1) {
    await new Promise((resolve) => window.setTimeout(resolve, 100));
    const loaded = [...article.querySelectorAll("img")].every((image) => image.complete);
    still = loaded && article.innerHTML === before ? still + 1 : 0;
    before = article.innerHTML;
  }
}

/** 桌面专属的斜杠条目：模板（模板库只在桌面）。插入附件网页也有（选文件即上传，PRD-21-025）。 */
function desktopOnly(command: SlashCommand): boolean {
  return command.action.kind === "template";
}

export interface NoteEditorProps {
  client: WorkerClient;
  host: WebEditorHost;
  registry: SessionRegistry;
  file: FileSummary;
  mode: EditorMode;
  compact: boolean;
  jump?: { fileId: string; line: number } | null;
  onJumpHandled?(): void;
  onHistory(file: FileSummary): void;
  onModeChange(mode: EditorMode): void;
  /** 写入闸的原因码；`null` = 可写。 */
  readOnly: string | null;
  onOpenPath(path: string): void;
  /** 打开 `[[target]]` 指向的那一篇并跳到片段；还没有这一篇时，`create` 决定要不要新建。 */
  onOpenWikiLink(from: string, target: string, create: boolean): void;
  onOpenTag(tag: string): void;
  /** 面包屑里点了一段文件夹。 */
  onOpenFolder(path: string): void;
  fulltext: Fulltext;
  infoOpen: boolean;
  onToggleInfo(): void;
  /** 下载这一篇的 `.md`。 */
  onDownload(file: FileSummary): void;
  /** 打开后才知道这个文件不是文本（扩展名认不出来的附件）：交回工作区，换成能下载的附件页。 */
  onNotText(fileId: string): void;
  /** 两边改了同一段 / 另存了我的这份：把副本并排打开。 */
  onConflictCopy(copy: WrittenFile): void;
  /** 弹窗改名：没有大标题可以就地改的时候（阅读面，或正文自己以一级标题开头）。 */
  onRename(file: FileSummary): void;
  /** 就地改名：回输入框下写的原因，成了回 `null`。 */
  onRenameTo(file: FileSummary, name: string, report: ReportProgress): Promise<string | null>;
  /** 写在页面提示里的一句话。 */
  onNotice(text: string): void;
  onMove(file: FileSummary): void;
  onDelete(file: FileSummary): void;
}

export function NoteEditor(props: NoteEditorProps) {
  const { client, host, registry, file, mode, readOnly } = props;
  const { t, i18n } = useTranslation("web");
  const surfaceRef = useRef<HTMLDivElement>(null);
  const articleRef = useRef<HTMLElement>(null);
  const viewRef = useRef<EditorView | null>(null);
  const extensionsRef = useRef<Extension[]>([]);
  const [compartments] = useState(() => ({
    history: new Compartment(),
    readOnly: new Compartment(),
    locale: new Compartment(),
    presentation: new Compartment(),
  }));
  const [session, setSession] = useState<NoteSession | null>(null);
  const sessionRef = useRef<NoteSession | null>(null);
  const [loadProblem, setLoadProblem] = useState<string | null>(null);
  const [docVersion, setDocVersion] = useState(0);
  const [formatState, setFormatState] = useState<FormatState>(NO_FORMAT);
  /** 「查看对比」打开时的逐行差异（旧 = 别处那一版，新 = 编辑器里的）。 */
  const [comparison, setComparison] = useState<LineDiff | null>(null);
  const readingVault = useMemo(() => webReadingVault(client), [client]);
  /** 能不能在网页上用 AI（`compute.cloud_modes`）；`null` = 还没读到。读不到按能用：闸在服务端。 */
  const [aiEntitled, setAiEntitled] = useState<boolean | null>(null);
  /** 这篇标了「只在本机处理」：不给 AI 入口（PRD-21-062）。 */
  const [localOnly, setLocalOnly] = useState<boolean | null>(null);
  const [aiSession, setAiSession] = useState<(NoteAiScope & { id: number; from: number; to: number }) | null>(null);
  /** 「用我的声音说」面板（语音克隆，经槽位装配；公开树里没有）。 */
  const [speakOpen, setSpeakOpen] = useState(false);
  const aiSessionSeq = useRef(0);
  const [landed, setLanded] = useState<{ landing: FloatingMenuLanding } | null>(null);
  const aiControlsRef = useRef<NoteAiControls | null>(null);
  const localCheckTimer = useRef<number | null>(null);
  /** 大标题此刻是输入框（记着是哪一篇的，换了篇就不算）。 */
  const [titleOf, setTitleOf] = useState<string | null>(null);
  /** 正在给哪一篇改名、改到哪了。 */
  const [renaming, setRenaming] = useState<{ fileId: string; progress: Progress | null } | null>(null);
  const relocating = renaming?.fileId === file.file_id;

  // 扩展闭包读「此刻」的值（扩展只建一次）。
  const live = useRef({ mode, props, relocating, aiOpen: false, aiAvailable: false });
  live.current = {
    mode,
    props,
    relocating,
    aiOpen: aiSession !== null,
    aiAvailable: session !== null && readOnly === null && mode !== "reading" && localOnly === false,
  };
  // 键位与斜杠菜单只建一次：经这几个 ref 调到此刻的处理函数。
  const openAiRef = useRef(() => {});
  const toggleAiRef = useRef<() => boolean>(() => false);
  const checkLocalOnlyRef = useRef(() => {});
  const scheduleLocalCheckRef = useRef(() => {});

  const buildPresentation = useCallback(
    (): Extension =>
      livePreviewExtensions(host, {
        t,
        notePath: () => sessionRef.current?.path ?? null,
        onOpenPath: (path) => live.current.props.onOpenPath(path),
        onActivateWikiLink: (target) => {
          const from = sessionRef.current?.path;
          if (from) live.current.props.onOpenWikiLink(from, target, true);
        },
        onOpenTag: (tag) => live.current.props.onOpenTag(tag),
        onEditSource: (view, line) => {
          live.current.props.onModeChange("source");
          const at = view.state.doc.line(Math.min(line, view.state.doc.lines)).from;
          view.dispatch({ selection: { anchor: at }, scrollIntoView: true });
          view.focus();
        },
      }),
    [host, t],
  );

  const localeExtension = useCallback((): Extension => [editorPhrases(t), placeholder(t("note.placeholder"))], [t]);

  /**
   * 格式工具条与斜杠菜单的动作（与桌面同一个分发 `runEditorFormatAction`）。插入附件 = 选文件即上传；
   * 桌面专属的那几样（模板、分列、粘贴）网页不提供入口，这里给的是「什么都不做」的那一面；做完把焦点还给正文。
   */
  const runAction = useCallback(
    (action: EditorFormatAction) => {
      const view = viewRef.current;
      if (!view || !sessionRef.current || live.current.props.readOnly !== null) return;
      const deps: EditorActionDeps = {
        linkPlaceholder: t("editor-core:editor.linkPlaceholder"),
        copyText: (text) => navigator.clipboard.writeText(text),
        paste: async () => {},
        pickAttachments: async () => {
          const source = sessionRef.current;
          const files = await chooseFiles();
          if (!source || source !== sessionRef.current) return [];
          return host.uploadFiles(
            { notePath: () => sessionRef.current === source ? source.path : null, readOnly: () => live.current.props.readOnly },
            files, source.fileId,
          );
        },
        pickTemplate: async () => null,
        convertTextToTable: async () => null,
      };
      void runEditorFormatAction(view, action, deps).then(() => view.focus());
    },
    [t, host],
  );

  /** 换了状态（换篇）或模式 / 只读 / 语言变了：把四个隔间配成此刻该有的样子。 */
  const syncCompartments = useCallback(() => {
    const view = viewRef.current;
    if (!view) return;
    const current = live.current;
    view.dispatch({
      effects: [
        compartments.presentation.reconfigure(current.mode === "live" ? buildPresentation() : []),
        // 改名会换一个版本：改着的这一会儿不收新字，免得把自己的改名当成别处的改动。
        compartments.readOnly.reconfigure(EditorState.readOnly.of(current.props.readOnly !== null || current.relocating || sessionRef.current === null)),
        compartments.locale.reconfigure(localeExtension()),
      ],
    });
  }, [buildPresentation, compartments, localeExtension]);

  // 编辑器只建一次。
  useEffect(() => {
    const surface = surfaceRef.current;
    if (!surface) return;
    extensionsRef.current = markdownEditorExtensions(host, {
      t,
      notePath: () => sessionRef.current?.path ?? null,
      history: compartments.history.of(history()),
      readOnly: compartments.readOnly.of(EditorState.readOnly.of(true)),
      locale: compartments.locale.of(localeExtension()),
      presentation: compartments.presentation.of(live.current.mode === "live" ? buildPresentation() : []),
      slash: {
        label: (key) => t(`editor-core:${key}`),
        run: (_view, command) => {
          if (command.action.kind === "ai") openAiRef.current();
          else runAction(command.action);
        },
        hidden: (command) => desktopOnly(command) || (command.action.kind === "ai" && !live.current.aiAvailable),
      },
      slots: {
        afterCompletions: host.uploadExtension({
          notePath: () => sessionRef.current?.path ?? null,
          readOnly: () => live.current.props.readOnly,
        }, () => live.current.props.file.file_id),
        // AI 会话：冻结范围随编辑映射 + 落地渐隐高亮；Esc / ⌘↩ / ⌘J 排在其它键位之前，没有会话时放行。
        beforeEditingKeymaps: [
          aiSessionExtension(),
          aiSessionKeymap({
            escape: () => (live.current.aiOpen ? (aiControlsRef.current?.escape() ?? false) : false),
            accept: () => (live.current.aiOpen ? (aiControlsRef.current?.accept() ?? false) : false),
          }),
          keymap.of([{ key: "Mod-j", run: () => toggleAiRef.current() }]),
        ],
        beforeBaseKeymap: [
          EditorView.domEventHandlers({
            blur: () => {
              void sessionRef.current?.flush();
            },
          }),
          EditorView.updateListener.of((update) => {
            if (update.docChanged || update.selectionSet) setFormatState(formatStateAt(update.state));
            const current = sessionRef.current;
            if (!current || !update.docChanged) return;
            const userEdit = update.transactions.some(
              (tr) => tr.docChanged && tr.annotation(Transaction.addToHistory) !== false,
            );
            current.docChanged(update.changes, userEdit);
            if (live.current.mode === "reading" || live.current.props.infoOpen) setDocVersion((n) => n + 1);
            scheduleLocalCheckRef.current();
          }),
        ],
      },
    });
    const view = new EditorView({
      parent: surface,
      state: EditorState.create({ doc: "", extensions: extensionsRef.current }),
    });
    viewRef.current = view;
    if (tabFocusModeEnabled()) view.setTabFocusMode(true);
    const offTabFocus = subscribeTabFocusMode(() => view.setTabFocusMode(tabFocusModeEnabled()));
    return () => {
      offTabFocus();
      const current = sessionRef.current;
      if (current) {
        current.detach();
        registry.release(current.fileId);
      }
      sessionRef.current = null;
      view.destroy();
      viewRef.current = null;
      host.releaseImages();
    };
    // 编辑器只建一次；会变的东西经 `live` 与隔间进来。
  }, []);

  // 换篇：上一篇收回它的会话（随即冲刷），这一篇从会话里接上，没有就读出来新建。
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    let active = true;
    const attach = (next: NoteSession) => {
      sessionRef.current = next;
      next.attach(view);
      setLocalOnly(null);
      checkLocalOnlyRef.current();
      if (tabFocusModeEnabled()) view.setTabFocusMode(true);
      setFormatState(formatStateAt(view.state));
      setSession(next);
      setLoadProblem(null);
      syncCompartments();
      setDocVersion((n) => n + 1);
    };
    const existing = registry.get(file.file_id);
    if (existing && !existing.restored) {
      attach(existing);
    } else {
      sessionRef.current = null;
      setSession(null);
      view.setState(EditorState.create({ doc: "", extensions: extensionsRef.current }));
      syncCompartments();
      client.call("read", { file_id: file.file_id }).then(
        (note) => {
          if (!active) return;
          attach(registry.open(note, EditorState.create({ doc: note.text, extensions: extensionsRef.current })));
        },
        (error: unknown) => {
          if (!active) return;
          const code = error instanceof WorkerError ? error.code : "internal";
          setLoadProblem(code);
          if (code === "not_text") live.current.props.onNotText(file.file_id);
        },
      );
    }
    return () => {
      active = false;
      const current = sessionRef.current;
      if (current && current.fileId === file.file_id) {
        current.detach();
        sessionRef.current = null;
        registry.release(current.fileId);
      }
      host.releaseImages();
    };
  }, [client, file.file_id, host, registry, syncCompartments]);

  useEffect(() => {
    syncCompartments();
    if (mode === "reading") setDocVersion((n) => n + 1);
  }, [mode, readOnly, relocating, i18n.language, syncCompartments]);

  // ── 笔记 AI（PRD-21-060 / 061 / 062） ───────────────────────────────────────────────────────

  // 账户能不能在网页上用 AI：只读一次。读不到按能用（真正的闸在服务端，失败会说清楚）。
  useEffect(() => {
    let active = true;
    client.call("ai_entitled", {}).then(
      (value) => active && setAiEntitled(value),
      () => active && setAiEntitled(true),
    );
    return () => {
      active = false;
    };
  }, [client]);

  /** 再核一次「只在本机处理」（规则在 WASM，与桌面同一条）。 */
  checkLocalOnlyRef.current = () => {
    const current = sessionRef.current;
    if (!current) return;
    client.call("note_local_only", { text: current.text() }).then(
      (value) => {
        if (sessionRef.current === current) setLocalOnly(value);
      },
      () => {
        // 核不了：入口保持隐藏（宁可多拦）；下一次改动再核。
      },
    );
  };
  scheduleLocalCheckRef.current = () => {
    if (localCheckTimer.current !== null) window.clearTimeout(localCheckTimer.current);
    localCheckTimer.current = window.setTimeout(() => {
      localCheckTimer.current = null;
      checkLocalOnlyRef.current();
    }, LOCAL_ONLY_RECHECK_MS);
  };
  useEffect(
    () => () => {
      if (localCheckTimer.current !== null) window.clearTimeout(localCheckTimer.current);
    },
    [],
  );

  // 换了篇、进了只读或阅读、或这篇刚标成只在本机处理：面板收起，落地横条也不再对得上。
  useEffect(() => {
    setAiSession(null);
    setSpeakOpen(false);
    setLanded(null);
  }, [file.file_id]);
  useEffect(() => {
    if (readOnly !== null || mode === "reading" || localOnly === true) {
      setAiSession(null);
      setSpeakOpen(false);
    }
  }, [readOnly, mode, localOnly]);

  function openAiSession(next: NoteAiScope, from: number, to: number) {
    setSpeakOpen(false);
    aiSessionSeq.current += 1;
    setAiSession({ ...next, id: aiSessionSeq.current, from, to });
  }

  /** 有选区 = 选区作用域；否则光标处（续写取光标前文）。冻结范围交给 `ai-session` 随编辑映射。 */
  openAiRef.current = () => {
    const view = viewRef.current;
    if (!view || !live.current.aiAvailable) return;
    const selection = view.state.selection.main;
    const text = view.state.sliceDoc(selection.from, selection.to);
    if (!selection.empty && text.trim()) {
      view.dispatch({ effects: setAiRange.of({ from: selection.from, to: selection.to }) });
      openAiSession({ scope: "selection", text, context: contextAround(view.state.doc, selection.from, selection.to) }, selection.from, selection.to);
      return;
    }
    const pos = selection.head;
    view.dispatch({ effects: setAiRange.of({ from: pos, to: pos }) });
    openAiSession({ scope: "cursor", text: textBeforeCursor(view.state.doc, pos), context: null }, pos, pos);
  };

  /** 「用我的声音说」要念的文字：点播放那一刻的选区与整篇。 */
  function speakSource() {
    const view = viewRef.current;
    const selection = view?.state.selection.main;
    return {
      selection: view && selection ? view.state.sliceDoc(selection.from, selection.to) : "",
      note: sessionRef.current?.text() ?? "",
    };
  }

  function closeAi() {
    setAiSession(null);
    const view = viewRef.current;
    if (view) {
      view.dispatch({ effects: setAiRange.of(null) });
      view.focus();
    }
  }

  /** ⌘J 与工具条按钮：开着就关，否则按有无选区打开。 */
  toggleAiRef.current = () => {
    if (live.current.aiOpen) {
      closeAi();
      return true;
    }
    if (!live.current.aiAvailable) return false;
    openAiRef.current();
    return true;
  };

  /** 「总结整篇」：作用域换成整篇，打开即跑。 */
  function openWholeNote(style: NoteAiInput["summary_style"]) {
    const view = viewRef.current;
    if (!view) return;
    const text = view.state.doc.toString();
    if (!text.trim()) return;
    view.dispatch({ effects: setAiRange.of(null) });
    openAiSession({ scope: "doc", text, context: null, autoRun: { action: "summarize", summaryStyle: style } }, 0, view.state.doc.length);
  }

  /**
   * 落地（PRD-06-021）：范围取随编辑映射过的冻结范围（兜底：打开时的快照，夹回文档长度），那一笔变更怎么拼在共享包的
   * `landingTransaction`；一笔进撤销栈，横条上「撤销」即 `undo`。
   */
  function landAi(landing: FloatingMenuLanding, text: string) {
    const view = viewRef.current;
    const current = aiSession;
    if (!view || !current) return;
    if (landing === "discard" || !text) {
      closeAi();
      return;
    }
    const docLength = view.state.doc.length;
    const range = aiRangeOf(view.state) ?? { from: Math.min(current.from, docLength), to: Math.min(current.to, docLength) };
    view.dispatch(landingTransaction(view.state, range, landing, text));
    window.setTimeout(() => {
      if (viewRef.current === view) view.dispatch({ effects: flashLandedRange.of(null) });
    }, LANDED_HIGHLIGHT_MS);
    setLanded({ landing });
    closeAi();
  }

  const dismissLanded = useCallback(() => setLanded(null), []);

  function undoLanded() {
    setLanded(null);
    const view = viewRef.current;
    if (view) {
      undo(view);
      view.focus();
    }
  }

  useEffect(() => {
    const target = props.jump;
    const view = viewRef.current;
    if (!target || !view || session !== sessionRef.current || session?.fileId !== target.fileId || file.file_id !== target.fileId) return;
    goTo(target.line);
    live.current.props.onJumpHandled?.();
  }, [props.jump, session, file.file_id]);

  /** 到正文第几行（1 起）；阅读面没有行，去那一行的标题。 */
  function goTo(number: number) {
    const view = viewRef.current;
    if (!view) return;
    if (mode === "reading") {
      const heading = parseOutline(view.state.doc.toString()).find((item) => item.line === number);
      if (heading && articleRef.current) readingHeadings(articleRef.current)[heading.headingIndex]?.scrollIntoView({ block: "start" });
      return;
    }
    const line = view.state.doc.line(Math.min(number, view.state.doc.lines));
    view.dispatch({ selection: { anchor: line.from }, effects: EditorView.scrollIntoView(line.from, { y: "center" }) });
    view.focus();
  }

  // 打印的是阅读面：先切过去，图片与图表都画好了再打印，完了回到原来的模式。
  const [printFrom, setPrintFrom] = useState<EditorMode | null>(null);
  useEffect(() => {
    const article = articleRef.current;
    if (printFrom === null || mode !== "reading" || !article) return;
    let current = true;
    void settled(article).then(() => {
      if (!current) return;
      window.print();
      setPrintFrom(null);
      if (printFrom !== "reading") live.current.props.onModeChange(printFrom);
    });
    return () => {
      current = false;
    };
  }, [printFrom, mode]);

  const snapshot = useSyncExternalStore(session?.subscribe ?? NO_SUBSCRIPTION, session?.getSnapshot ?? (() => IDLE_SNAPSHOT));

  // 两边改了同一段：副本并排打开（PRD-21-031）。
  const copyId = snapshot.conflictCopy?.file_id ?? null;
  useEffect(() => {
    if (snapshot.conflictCopy) live.current.props.onConflictCopy(snapshot.conflictCopy);
    // 只在出现一份新的副本时打开一次。
  }, [copyId]);

  // 「已合并」提示停一会儿就收起。
  const mergedId = snapshot.merged?.id ?? null;
  useEffect(() => {
    if (mergedId === null || !session) return;
    const timer = window.setTimeout(() => session.dismissMerged(), MERGED_NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [mergedId, session]);

  // 别处又改了一次、横幅收起或换了篇：上一次的对比已经不是此刻的两版，收起。
  useEffect(() => {
    setComparison(null);
  }, [snapshot.remoteRev, file.file_id]);

  /** 「查看对比」：取别处那一版，与编辑器里的内容逐行比（差异算法在 WASM，与桌面同一份）；再点一次收起。 */
  async function compare() {
    if (comparison) {
      setComparison(null);
      return;
    }
    if (!session) return;
    try {
      const theirs = await client.call("read", { file_id: file.file_id });
      setComparison(await client.call("diff_lines", { old: theirs.text, new: session.text() }));
    } catch {
      // 取不到别处那一版：横幅照旧，合并 / 另存仍可用。
    }
  }

  const comparisonCaption =
    comparison === null
      ? ""
      : comparison.degraded
        ? t("note.compare.degraded")
        : comparison.added === 0 && comparison.removed === 0
          ? t("note.compare.same")
          : t("note.compare.caption");

  async function saveMine() {
    if (!session) return;
    try {
      props.onConflictCopy(await session.saveMineAsCopy());
    } catch {
      // 另存失败：保存状态与横幅照旧，改动仍在编辑器里。
    }
  }

  /** 就地改名（PRD-21-022）。改着的时候换到了别的笔记，没改成的原因就写到页面提示里。 */
  async function renameTo(name: string): Promise<string | null> {
    setRenaming({ fileId: file.file_id, progress: null });
    const problem = await props.onRenameTo(file, name, (progress) => setRenaming({ fileId: file.file_id, progress }));
    // 新名字先到位再收起输入框，不闪一下旧的。
    if (problem === null) await session?.checkRemote();
    setRenaming(null);
    if (problem !== null && live.current.props.file.file_id !== file.file_id) props.onNotice(problem);
    return problem;
  }

  const status = snapshot.status;
  const progress = relocating ? renaming.progress : null;
  const statusText = relocating
    ? progress && progress.total > 1
      ? progress.label
      : t("note.status.saving")
    : status.kind === "failed"
      ? t("note.status.failed", { reason: saveErrorText(t, status.code, status.param, i18n.language) })
      : t(`note.status.${status.kind}`);

  const notePath = session?.path ?? file.path;
  // 正文自己以一级标题开头时不画大标题（否则同一个名字上下两遍）；读出正文之前也不画，免得一闪。随快照重画时重判，不逐键判。
  const titled = session !== null && !startsWithH1(session.text());
  const canRetitle = titled && readOnly === null && mode !== "reading";

  return (
    <section className="luna-web-note" data-testid="note-editor" data-note-path={notePath}>
      <NoteHeader
        path={notePath}
        status={relocating ? "saving" : status.kind}
        statusText={session ? statusText : ""}
        mode={mode}
        compact={props.compact}
        ready={!!session}
        infoOpen={props.infoOpen}
        onToggleInfo={props.onToggleInfo}
        onOpenFolder={props.onOpenFolder}
        onDownload={() => props.onDownload(file)}
        onPrint={() => {
          setPrintFrom(mode);
          props.onModeChange("reading");
        }}
        canRename={!!session && readOnly === null}
        canDelete={!!session && deleteAllowed(readOnly)}
        onModeChange={(next) => {
          props.onModeChange(next);
          if (props.compact && next !== "reading") {
            window.requestAnimationFrame(() => viewRef.current?.focus());
          }
        }}
        onHistory={() => props.onHistory(file)}
        onRename={() => (canRetitle ? setTitleOf(file.file_id) : props.onRename(file))}
        onMove={() => props.onMove(file)}
        onDelete={() => props.onDelete(file)}
      />

      <UploadNotice uploads={host.uploads} file={file} />
      {mode !== "reading" && session && readOnly === null ? (
        <div className="luna-web-note__tools">
          <FormatToolbar formatState={formatState} onAction={runAction} ui={webEditorUi} wide={!props.compact} attachments />
          {localOnly === false ? (
            <button
              type="button"
              className="luna-web-button luna-web-button--quiet luna-web-ai-open"
              data-testid="ai-open"
              aria-pressed={aiSession !== null}
              title={t("ai.openTitle", { shortcut: formatShortcut(AI_TOGGLE_SHORTCUT) })}
              // 按下不夺走编辑器的焦点与选区：打开时要按选区定作用域。
              onMouseDown={(event) => event.preventDefault()}
              onClick={() => toggleAiRef.current()}
            >
              <SparklesIcon size={14} />
              <span>{t("ai.open")}</span>
              {aiEntitled === false ? <span className="luna-web-ai-open__badge">{t("ai.badge")}</span> : null}
            </button>
          ) : null}
          {localOnly === false && voiceCloneEditor ? (
            <Suspense fallback={null}>
              <voiceCloneEditor.SpeakButton
                open={speakOpen}
                client={client}
                onToggle={() => {
                  if (!speakOpen && aiSession) closeAi();
                  setSpeakOpen(!speakOpen);
                }}
              />
            </Suspense>
          ) : null}
        </div>
      ) : null}
      {landed ? (
        <AiLandedToast
          ui={webEditorUi}
          message={t(landed.landing === "replace" ? "editor-core:floating.landed.replace" : "editor-core:floating.landed.insert")}
          onUndo={undoLanded}
          onDismiss={dismissLanded}
        />
      ) : null}

      {readOnly !== null ? (
        <p className="luna-web-banner" data-testid="read-only-banner" role="status">
          {t(`note.readOnly.${readOnly}`, { defaultValue: t("note.readOnly.generic", { code: readOnly }) })}
        </p>
      ) : null}
      {snapshot.gone ? (
        <div className="luna-web-banner" data-testid="gone-banner" role="status">
          <span className="luna-web-banner__text">{t("note.gone")}</span>
          {readOnly === null ? (
            <span className="luna-web-banner__actions">
              <button type="button" className="luna-web-button" disabled={status.kind === "saving"} onClick={() => void session?.restore()}>
                {t("note.restore")}
              </button>
            </span>
          ) : null}
        </div>
      ) : null}
      {snapshot.remoteRev !== null ? (
        <div className="luna-web-banner" data-testid="remote-banner" role="alert">
          <span className="luna-web-banner__text">{t("note.remote.body")}</span>
          <span className="luna-web-banner__actions">
            <button type="button" className="luna-web-button" aria-expanded={comparison !== null} onClick={() => void compare()}>
              {comparison ? t("note.remote.hideCompare") : t("note.remote.compare")}
            </button>
            <button type="button" className="luna-web-button" onClick={() => void session?.merge()}>
              {t("note.remote.merge")}
            </button>
            <button type="button" className="luna-web-button" onClick={() => void saveMine()}>
              {t("note.remote.saveMine")}
            </button>
          </span>
        </div>
      ) : null}
      {snapshot.remoteRev !== null && comparison ? (
        <div className="luna-web-note__compare" data-testid="remote-diff">
          <p className="luna-web-hint">{comparisonCaption}</p>
          <DiffView diff={comparison} />
        </div>
      ) : null}
      {snapshot.conflictCopy ? (
        <div className="luna-web-banner" data-testid="conflict-banner" role="status">
          <span className="luna-web-banner__text">{t("note.conflict.body", { path: snapshot.conflictCopy.path })}</span>
          <span className="luna-web-banner__actions">
            <button type="button" className="luna-web-button" onClick={() => snapshot.conflictCopy && props.onConflictCopy(snapshot.conflictCopy)}>
              {t("note.conflict.show")}
            </button>
            <button type="button" className="luna-web-button luna-web-button--quiet" onClick={() => session?.dismissConflict()}>
              {t("note.conflict.dismiss")}
            </button>
          </span>
        </div>
      ) : null}
      {loadProblem ? (
        <p className="luna-web-error" role="alert">
          {saveErrorText(t, loadProblem, undefined, i18n.language)}
        </p>
      ) : null}
      {!session && !loadProblem ? <Spinner block /> : null}

      <div className="luna-web-note__body">
        {/* 正文列：大标题与正文同一条居中的版心（标题左缘对着正文第一个字）。 */}
        <div className="luna-web-note__doc" data-view-mode={mode}>
          {titled ? (
            <NoteTitle
              key={file.file_id}
              path={notePath}
              canRename={canRetitle}
              editing={canRetitle && titleOf === file.file_id}
              onEditing={(editing) => setTitleOf(editing ? file.file_id : null)}
              onRename={renameTo}
              onStop={() => progress?.onCancel?.()}
              onDone={() => viewRef.current?.focus()}
            />
          ) : null}
          <div ref={surfaceRef} className="luna-web-note__surface luna-md-surface" data-view-mode={mode} hidden={mode === "reading"} />
          {mode === "reading" && session ? (
            <article ref={articleRef} className="luna-web-reader__note" data-note-path={session.path} data-doc-version={docVersion}>
              <ReadingView
                host={webMarkdownHost}
                vault={readingVault}
                content={session.text()}
                notePath={session.path}
                onOpenPath={props.onOpenPath}
                onActivateWikiLink={(target) => props.onOpenWikiLink(session.path, target, false)}
                onOpenTag={props.onOpenTag}
                collapseProperties
              />
            </article>
          ) : null}
        </div>
        {aiSession && aiEntitled !== null ? (
          <NoteAiPanel
            key={aiSession.id}
            client={client}
            session={aiSession}
            entitled={aiEntitled}
            recheck={async () => {
              const entitled = await client.call("ai_entitled", {});
              setAiEntitled(entitled);
              return entitled;
            }}
            note={() => sessionRef.current?.text() ?? ""}
            onLand={landAi}
            onWholeNote={openWholeNote}
            onClose={closeAi}
            controlsRef={aiControlsRef}
          />
        ) : null}
        {speakOpen && voiceCloneEditor ? (
          <Suspense fallback={null}>
            <voiceCloneEditor.SpeakPanel client={client} source={speakSource} onClose={() => setSpeakOpen(false)} />
          </Suspense>
        ) : null}
        {props.infoOpen && session ? (
          <NoteInfo
            client={client}
            fileId={file.file_id}
            text={session.text()}
            fulltext={props.fulltext}
            linksKey={String(session.baseRev)}
            onGoTo={goTo}
            onOpenPath={props.onOpenPath}
            onOpenTag={props.onOpenTag}
            onClose={props.onToggleInfo}
          />
        ) : null}
      </div>

      {snapshot.merged ? (
        <div className="luna-web-toast" data-testid="merged-toast" role="status">
          <span>{t("note.merged.body")}</span>
          <button type="button" className="luna-web-button" onClick={() => void session?.undoMerge()}>
            {t("note.merged.undo")}
          </button>
          <button type="button" className="luna-web-button luna-web-button--quiet" onClick={() => session?.dismissMerged()}>
            {t("note.merged.dismiss")}
          </button>
        </div>
      ) : null}
    </section>
  );
}
