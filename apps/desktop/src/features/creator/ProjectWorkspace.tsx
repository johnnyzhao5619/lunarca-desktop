/**
 * 项目工作区（ADR-165 ⑥ / PRD-19-037）：打开一个视频项目，就停在这里把它做完。
 *
 * - 页头：面包屑（创作 › 项目名）、「⋯」（与侧栏、看板同一份项目菜单：阶段、发布日期、渠道、归档……）、
 *   一个随阶段变化的主动作（映射在 Rust：`luna_vault::next_action`）；已经站在它要去的地方就不放。
 * - 一排页签兼做进度：概览（= 项目首页：主页笔记就地编辑 + 「材料」）· 研究 · 脚本 · 录制 · 发布 ·
 *   分发。做完的打勾、正在做的一个点；阶段由 Rust 按完成情况往前推（打开与切页签时），要往回放用
 *   菜单「移到」或看板拖动。右端是编辑器的「阅读 / AI / ⋯」。从项目里点开的其它笔记是一张可关的卡片。
 * - 编辑器与「笔记」空间是同一个组件（宿主经 `renderEditor` 给出），项目里的笔记不再被带去
 *   「笔记」空间；「在笔记中打开」在「⋯」里。
 *
 * 哪篇是研究、哪篇是脚本、阶段与下一步都由 Rust 一次给齐（`creator_project`），这里只渲染。
 */

import { useEffect, useRef, useState, type MouseEvent as ReactMouseEvent, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import {
  commands,
  type NextActionDto,
  type ProjectStageDto,
  type ProjectWorkspaceDto,
  type ScriptOutlineDto,
} from "../../ipc/bindings";
import { EmptyState } from "../../components/ui/EmptyState";
import { IconButton } from "../../components/ui/IconButton";
import { CheckIcon, CloseIcon, EllipsisIcon, FilmIcon } from "@lunarca/editor-core/Icon";
import { useTablistNavigation } from "../../hooks/use-tablist-navigation";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { requestEditorReveal } from "../../lib/app-events";
import type { ContextMenuEntry } from "../../lib/context-menu";
import { vaultErrorText } from "../../lib/vault-error";
import type { CreateActionContext } from "../capture/create-actions";
import { EditorActionsSlot, EditorTabSlotProvider, EditorTitleSlot } from "../editor/editor-tab-slot";
import type { CreatorTab } from "../workspace/workspace-routes";
import { CreatorPageHeader, PageNotice, usePageNotice } from "./CreatorPage";
import { DistributeView } from "./DistributeView";
import { ProjectOverview } from "./ProjectOverview";
import { RecordingPanel } from "./RecordingPanel";
import { ScriptInspector } from "./ScriptInspector";
import { ScriptToolbar } from "./ScriptToolbar";
import { AddSourcesDialog } from "./AddSourcesDialog";
import { subscribeProjectChanges, useProjectMenu, type ProjectMenuNav } from "./project-menu";
import { useFinalCutImport } from "./use-final-cut-import";
import { useMaterialImport } from "./use-material-import";

/** 项目工作区里此刻站的页签：四个固定页签，或一篇从项目里点开的笔记。 */
export type ProjectPane = { tab: CreatorTab } | { tab: "doc"; path: string };

/** 录制页签交给外面包一层时给出的东西（ADR-165 ⑧）。 */
export interface RecordingSlot {
  /** 项目主页。 */
  home: string;
  script: string;
  /** 回到脚本页签的第几行。 */
  onOpenScriptAt: (line: number) => void;
  /** 项目变了（阶段往前走了一步）：页头、侧栏与看板重读。 */
  onProjectChanged: () => void;
  /** 原来的录制面板。 */
  panel: ReactNode;
}

export interface ProjectWorkspaceProps {
  home: string;
  pane: ProjectPane;
  onPane: (pane: ProjectPane) => void;
  /** 面包屑「创作」：回看板。 */
  onBoard: () => void;
  /**
   * 在主区放一篇笔记的编辑器（与「笔记」空间同一个组件，度量与信息面板由宿主接）。
   * `openPath`：编辑器里点到的链接在项目里怎么开（主页 / 研究 / 脚本各回自己的页签）。
   */
  renderEditor: (path: string, openPath: (path: string) => void) => ReactNode;
  /** 发布页签的内容（发布包页，嵌在页签里、不带自己的页头）。 */
  renderPublish: (project: { home: string; title: string }) => ReactNode;
  /** 素材已排进处理队列（打开队列看进度）。 */
  onImportQueued: () => void;
  /** 次要动作「在笔记中打开」。 */
  onOpenInNotes: (path: string) => void;
  /** 此刻主区里在编辑的那一篇（信息面板、状态栏据此跟上）；没有编辑器时为 `null`。 */
  onActiveDocument: (path: string | null) => void;
  /** 编辑器给出的脚本分段与时长（只有脚本页签用；宿主按路径对齐后转交，不是这一篇为 `null`）。 */
  scriptOutline: ScriptOutlineDto | null;
  /** 录制页签的开录前检查要用的修复入口（与「新建」同一份）。 */
  createActions: CreateActionContext;
  /** 录制页签要显示的内容；没给就是录制面板本身。 */
  wrapRecording?: (recording: RecordingSlot) => ReactNode;
  /** 页头「更多」= 项目菜单（与侧栏、看板同一份，ADR-167 ①）的导航与刷新。 */
  projectNav: ProjectMenuNav;
  /** 「项目里的东西」一行的笔记菜单（宿主组装）。 */
  onItemMenu: (event: ReactMouseEvent, path: string, leading?: ContextMenuEntry[]) => void;
}

/** 全部页签，按一期视频做下来的顺序。 */
const TAB_ORDER: readonly CreatorTab[] = ["overview", "research", "script", "recording", "publish", "distribute"];

/** 每个阶段的活在哪个页签里做（剪辑在应用外面做，剪好的成片导进发布页签）。 */
const STAGE_TAB: Record<ProjectStageDto, CreatorTab> = {
  idea: "overview",
  research: "research",
  writing: "script",
  recording: "recording",
  editing: "publish",
  publishing: "publish",
  published: "distribute",
};

/** 「下一步」带去哪个页签；`null` = 不换页（打开对话框、改阶段）。 */
const ACTION_TAB: Record<NextActionDto, CreatorTab | null> = {
  write_idea: "overview",
  import_material: null,
  write_script: "script",
  start_follow: "recording",
  import_final_cut: "publish",
  open_publish: "publish",
  mark_published: null,
  distribute: "distribute",
};

function stemOf(path: string): string {
  const name = path.split("/").pop() ?? path;
  return name.endsWith(".md") ? name.slice(0, -3) : name;
}

export function ProjectWorkspace({
  home,
  pane,
  onPane,
  onBoard,
  renderEditor,
  renderPublish,
  onImportQueued,
  onOpenInNotes,
  onActiveDocument,
  scriptOutline,
  createActions,
  wrapRecording,
  projectNav,
  onItemMenu,
}: ProjectWorkspaceProps) {
  const { t } = useTranslation("workspace");
  const [project, setProject] = useState<ProjectWorkspaceDto | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [publishing, setPublishing] = useState(false);
  const requestRef = useRef(0);
  const materials = useMaterialImport(home, onImportQueued);
  // 即时操作的结果就近说（ADR-165 ⑨）：失败写在页头下面。
  const { notice, fail, clear } = usePageNotice();
  const finalCut = useFinalCutImport(home, fail);

  const load = () => {
    const request = ++requestRef.current;
    void commands.creatorProject(home).then((reply) => {
      if (request !== requestRef.current) return;
      if (reply.status !== "ok") {
        setError(vaultErrorText(reply.error));
        return;
      }
      setError(null);
      setProject(reply.data);
      // 阶段顺手往前推了一步：侧栏与看板跟着换。
      if (reply.data.advanced) projectNav.onChanged(home);
    });
  };
  // 换页签时也重取：刚写完脚本切到录制，阶段该跟上。
  useEffect(load, [home, pane.tab]);
  // 改名、删掉脚本、外部改了阶段：重取一次。
  useVaultReload(load);
  // 侧栏或看板的项目菜单改了这个项目（阶段、归档）：页头跟着重读。
  useEffect(() => subscribeProjectChanges((changed) => changed === home && load()), [home]);

  // 录制靠脚本跟读：没有脚本就没有录制页签。
  const missing: Partial<Record<CreatorTab, boolean>> = {
    research: !project?.research,
    script: !project?.script,
    recording: !project?.script,
  };
  const tabs = TAB_ORDER.filter((value) => !missing[value]);
  // 页签不在了（脚本被删）就落回概览，而不是停在一个空页签上。
  const tab: CreatorTab | "doc" = pane.tab === "doc" || tabs.includes(pane.tab) ? pane.tab : "overview";

  /** 这一刻编辑器里放的是哪一篇（概览 = 主页；发布页签没有编辑器）。 */
  const editorPath: string | null =
    pane.tab === "doc"
      ? pane.path
      : tab === "overview"
        ? home
        : tab === "research"
          ? (project?.research ?? null)
          : tab === "script"
            ? (project?.script ?? null)
            : null;

  useEffect(() => {
    onActiveDocument(editorPath);
  }, [editorPath, onActiveDocument]);
  useEffect(() => () => onActiveDocument(null), [onActiveDocument]);

  const navigation = useTablistNavigation<CreatorTab>(tabs, tab === "doc" ? "overview" : tab, (next) =>
    onPane({ tab: next }),
  );

  const currentTab = project ? STAGE_TAB[project.stage] : null;
  const progressOf = (value: CreatorTab): "done" | "current" | null => {
    if (currentTab === null) return null;
    if (value === currentTab) return "current";
    return value !== "overview" && TAB_ORDER.indexOf(value) < TAB_ORDER.indexOf(currentTab) ? "done" : null;
  };

  const projectChanged = () => {
    projectNav.onChanged(home);
    load();
  };

  /** 「发出去了」只有用户知道：发布清单齐了之后由这颗按钮说。 */
  const markPublished = async () => {
    setPublishing(true);
    const reply = await commands.creatorSetProjectStage(home, "published");
    setPublishing(false);
    if (reply.status === "error") {
      fail(vaultErrorText(reply.error));
      return;
    }
    projectChanged();
  };

  /** 点一次就选文件；排进去了再换到发布页签，那里看得到正在转写。 */
  const importFinalCut = async () => {
    clear();
    if ((await finalCut.start()) > 0) onPane({ tab: "publish" });
  };

  const runNext = (action: NextActionDto) => {
    if (action === "mark_published") {
      void markPublished();
      return;
    }
    if (action === "import_final_cut") {
      void importFinalCut();
      return;
    }
    const target = ACTION_TAB[action];
    if (target === null) {
      // 研究阶段的下一步是「添加来源」：在哪个页签都打开同一个对话框（ADR-167 ③）。
      materials.openAdd();
    } else {
      onPane({ tab: target });
    }
  };
  /** 已经站在它要去的地方就不放：那一页有自己的主动作，概览里就有「添加来源」。 */
  const nextAction = project?.next_action ?? null;
  const nextTab = nextAction === null ? null : ACTION_TAB[nextAction];
  const showNext =
    nextAction !== null &&
    (nextAction === "import_material" ? tab !== "overview" : nextTab === null || (nextTab !== tab && tabs.includes(nextTab)));

  const title = project?.title ?? stemOf(home);

  const openProjectMenu = useProjectMenu(projectNav, project?.stages ?? []);
  const openMore = (event: ReactMouseEvent) => {
    if (!project) return;
    openProjectMenu(
      event,
      { home, title, stage: project.stage, archived: project.archived, publishDate: project.publish_date },
      [
        editorPath !== null && {
          kind: "action",
          id: "project_open_in_notes",
          label: t("creator.page.openInNotes"),
          onSelect: () => onOpenInNotes(editorPath),
        },
      ],
    );
  };
  const openInProject = (path: string) => onPane(paneFor(path, home, project));

  const recordingTab = (script: string) => {
    const onOpenScriptAt = (line: number) => {
      requestEditorReveal({ path: script, line, headingIndex: null, focusEditor: true });
      onPane({ tab: "script" });
    };
    const panel = (
      <RecordingPanel script={script} createActions={createActions} onOpenScriptAt={onOpenScriptAt} onError={fail} />
    );
    return wrapRecording ? wrapRecording({ home, script, onOpenScriptAt, onProjectChanged: projectChanged, panel }) : panel;
  };

  if (error !== null && project === null) {
    return (
      <section className="luna-project">
        <EmptyState
          icon={<FilmIcon size={24} />}
          title={t("creator.project.missingTitle")}
          description={error}
          action={
            <button type="button" className="luna-btn luna-btn--secondary" onClick={onBoard}>
              {t("creator.project.backToBoard")}
            </button>
          }
        />
      </section>
    );
  }

  return (
    <EditorTabSlotProvider renamable={pane.tab === "doc"}>
      <section className="luna-project" aria-labelledby="project-title">
        <CreatorPageHeader
          crumb={{ label: t("nav.creator"), onClick: onBoard }}
          title={title}
          titleId="project-title"
          status={project?.archived ? t("creator.project.more.archivedStatus") : undefined}
          secondary={
            <IconButton
              label={t("creator.project.more.label")}
              icon={<EllipsisIcon size={16} />}
              aria-haspopup="menu"
              disabled={project === null}
              onClick={openMore}
            />
          }
          primary={
            showNext ? (
              <button
                type="button"
                // 录制、发布等页签有自己的主按钮：一屏只留一颗主色。
                className={`luna-btn ${tab === "overview" ? "luna-btn--primary" : "luna-btn--secondary"}`}
                disabled={publishing || finalCut.importing}
                onClick={() => runNext(nextAction)}
              >
                {t(`creator.nextAction.${nextAction}`)}
              </button>
            ) : null
          }
        />
        <PageNotice notice={notice} onDismiss={clear} />
        {materials.addOpen ? <AddSourcesDialog home={home} materials={materials} /> : null}

        <div className="luna-project__tabbar">
          <div className="luna-project__tabs" role="tablist" aria-label={t("creator.project.tabsLabel")}>
            {tabs.map((value) => {
              const progress = progressOf(value);
              return (
                <button
                  key={value}
                  ref={navigation.register(value)}
                  type="button"
                  role="tab"
                  id={`project-tab-${value}`}
                  aria-selected={tab === value}
                  aria-controls="project-tabpanel"
                  tabIndex={navigation.tabIndexOf(value)}
                  className="luna-project__tab"
                  title={progress ? t(`creator.project.progress.${progress}`) : undefined}
                  onKeyDown={navigation.onKeyDown}
                  onClick={() => onPane({ tab: value })}
                >
                  {progress === "done" ? <CheckIcon size={12} /> : null}
                  {progress === "current" ? <span className="luna-project__tab-dot" aria-hidden="true" /> : null}
                  {t(`creator.project.tab.${value}`)}
                </button>
              );
            })}
          </div>
          {pane.tab === "doc" ? (
            // 从项目里点开的一篇：不是固定页签，是一张可关的「正在看」卡片。
            <span className="luna-project__doc" title={pane.path}>
              <EditorTitleSlot>
                <span className="luna-project__doc-label">{stemOf(pane.path)}</span>
              </EditorTitleSlot>
              <IconButton
                density="sm"
                icon={<CloseIcon size={12} />}
                label={t("creator.project.closeDoc")}
                onClick={() => onPane({ tab: "overview" })}
              />
            </span>
          ) : null}
          <span className="luna-project__spacer" />
          <EditorActionsSlot />
        </div>

        <div
          className="luna-project__body"
          role="tabpanel"
          id="project-tabpanel"
          aria-labelledby={tab === "doc" ? undefined : `project-tab-${tab}`}
          aria-label={pane.tab === "doc" ? stemOf(pane.path) : undefined}
          data-tab={tab}
        >
          {tab === "overview" ? (
            <div className="luna-project__overview">
              <div className="luna-creator-page__editor">{renderEditor(home, openInProject)}</div>
              <ProjectOverview
                home={home}
                materials={materials}
                onOpenNote={openInProject}
                onOpenPublish={() => onPane({ tab: "publish" })}
                onItemMenu={onItemMenu}
              />
            </div>
          ) : tab === "publish" ? (
            renderPublish({ home, title })
          ) : tab === "distribute" ? (
            <DistributeView home={home} onOpenNote={openInProject} onGoToPublish={() => onPane({ tab: "publish" })} />
          ) : tab === "recording" && project?.script ? (
            recordingTab(project.script)
          ) : tab === "script" && editorPath ? (
            // 脚本工作区（ADR-165 ⑦）：动作在工具栏，事实（段落与时长、引文、灵感）在右侧检查器。
            <div className="luna-script">
              <ScriptToolbar path={editorPath} outline={scriptOutline} onError={fail} />
              <div className="luna-script__main">
                <div className="luna-creator-page__editor">{renderEditor(editorPath, openInProject)}</div>
                <ScriptInspector home={home} path={editorPath} outline={scriptOutline} onOpenNote={openInProject} />
              </div>
            </div>
          ) : editorPath ? (
            <div className="luna-creator-page__editor">{renderEditor(editorPath, openInProject)}</div>
          ) : null}
        </div>
      </section>
    </EditorTabSlotProvider>
  );
}

/** 项目里的一篇笔记该落在哪个页签：主页 → 概览，研究 / 脚本 → 各自页签，其余 → 临时页签。 */
export function paneFor(path: string, home: string, project: ProjectWorkspaceDto | null): ProjectPane {
  if (path === home) return { tab: "overview" };
  if (project?.research === path) return { tab: "research" };
  if (project?.script === path) return { tab: "script" };
  return { tab: "doc", path };
}
