/**
 * 创作空间侧栏（ADR-162 / PRD-19-002 / PRD-19-005）：视频项目清单，末尾是「灵感」，连接了 YouTube 时上面多
 * 一项「我的频道」；没连接时「⋯」里有「连接 YouTube…」（PRD-19-048）。
 *
 * 清单与主区看板同一份数据（`creator_board`，按主页修改时间倒序），不另查一遍；点项目进它的概览页
 * （ADR-162 ⑫）。标题行只有「新建项目」与「⋯」（看板、日历、已归档）；已归档的项目默认不列，在
 * 「⋯」里勾上才接在后面。灵感条目在灵感库页里列（按套路分组），侧栏不再重复一份。
 *
 * 每一行右键或悬停出现的「···」打开项目菜单，与看板、页头同一份（ADR-167 ①）。
 */

import { useState, type MouseEvent as ReactMouseEvent } from "react";
import { useTranslation } from "react-i18next";
import type { CreatorBoardViewDto, ProjectCardDto } from "../../ipc/bindings";
import { useContextMenu } from "../../components/ContextMenuHost";
import { IconButton } from "../../components/ui/IconButton";
import { BookmarkIcon, EllipsisIcon, FilmIcon, PlusIcon } from "@lunarca/editor-core/Icon";
import { buildMenu } from "../../lib/context-menu";
import { formatMonthDay } from "../../lib/format-datetime";
import { stageLabelKey } from "./creator-board";
import { useProjectMenu, type ProjectMenuNav } from "./project-menu";
import type { CreatorBoardState } from "./use-creator-board";
import { useYouTube } from "../../hooks/use-youtube";

export interface CreatorSidebarProps {
  board: CreatorBoardState;
  /** 主区里正开着的项目主页。 */
  activePath: string | null;
  /** 主区里正看着灵感（库或某一条）。 */
  swipesActive: boolean;
  /** 主区里正看着「我的频道」。 */
  channelActive: boolean;
  /** 点项目：进它的概览页。 */
  onOpenProject: (path: string) => void;
  /** 回看板页，换成这个视图。 */
  onOpenBoard: (view: CreatorBoardViewDto) => void;
  onCreateProject: () => void;
  /** 打开灵感库页（按套路分组、归类套路，ADR-162 ⑬）。 */
  onOpenSwipes: () => void;
  onOpenChannel: () => void;
  /** 「连接 YouTube…」：打开连接对话框。 */
  onConnectYouTube: () => void;
  /** 项目行的菜单：导航与刷新（与看板、页头同一份项目菜单）。 */
  projectNav: ProjectMenuNav;
}

export function CreatorSidebar({
  board,
  activePath,
  swipesActive,
  channelActive,
  onOpenProject,
  onOpenBoard,
  onCreateProject,
  onOpenSwipes,
  onOpenChannel,
  onConnectYouTube,
  projectNav,
}: CreatorSidebarProps) {
  const { t, i18n } = useTranslation("workspace");
  const menu = useContextMenu();
  const youtube = useYouTube().status;
  const [showArchived, setShowArchived] = useState(false);
  const projects = board.board?.projects ?? [];
  const archived = board.board?.archived ?? [];
  const openProjectMenu = useProjectMenu(
    projectNav,
    board.board ? [...board.board.stages, ...board.board.hidden_stages] : [],
  );

  const openViews = (event: ReactMouseEvent) =>
    menu.open(
      event,
      buildMenu([
        { kind: "action", id: "creator_board", label: t("creator.view.board"), onSelect: () => onOpenBoard("board") },
        { kind: "action", id: "creator_calendar", label: t("creator.view.calendar"), onSelect: () => onOpenBoard("calendar") },
        { kind: "separator", id: "creator_views_sep" },
        archived.length > 0 && {
          kind: "action",
          id: "creator_archived",
          label: t("creator.sidebar.archived"),
          checked: showArchived,
          onSelect: () => setShowArchived((shown) => !shown),
        },
        { kind: "separator", id: "creator_youtube_sep" },
        youtube !== null &&
          !youtube.connected && {
            kind: "action",
            id: "creator_connect_youtube",
            label: t("creator.youtube.connect.action"),
            disabled: youtube.strict_local,
            onSelect: onConnectYouTube,
          },
      ]),
    );

  /** 第二行：停在哪一步、排在哪天发。已经发出去的不再说日期，归档的只说「已归档」。 */
  const meta = (project: ProjectCardDto, isArchived: boolean) => {
    if (isArchived) return t("creator.sidebar.archived");
    const stage = t(stageLabelKey(project.stage));
    const date = project.stage === "published" ? "" : formatMonthDay(project.publish_date, i18n.language);
    return date ? t("creator.sidebar.stageAndDate", { stage, date }) : stage;
  };

  const row = (project: ProjectCardDto, isArchived: boolean) => {
    const openMenu = (event: ReactMouseEvent) =>
      openProjectMenu(event, {
        home: project.path,
        title: project.title,
        stage: project.stage,
        archived: isArchived,
        publishDate: project.publish_date,
      });
    return (
      <li key={project.path} role="none" className="luna-creator-list__row" onContextMenu={openMenu}>
        <button
          type="button"
          role="option"
          aria-selected={project.path === activePath}
          className="luna-creator-list__item"
          title={project.path}
          onClick={() => onOpenProject(project.path)}
        >
          <span className="luna-creator-list__title">{project.title}</span>
          <span className="luna-creator-list__meta">{meta(project, isArchived)}</span>
        </button>
        <IconButton
          className="luna-creator-list__more"
          density="sm"
          label={t("creator.sidebar.more", { name: project.title })}
          icon={<EllipsisIcon size={14} />}
          aria-haspopup="menu"
          onClick={openMenu}
        />
      </li>
    );
  };

  return (
    <div className="luna-creator-sidebar">
      <header className="luna-sidebar-header">
        <div className="luna-sidebar-header__title">
          <h2>{t("creator.projects")}</h2>
          <div className="luna-sidebar-header__actions">
            <IconButton label={t("creator.newProject")} icon={<PlusIcon size={14} />} onClick={onCreateProject} />
            <IconButton
              label={t("creator.sidebar.views")}
              icon={<EllipsisIcon size={14} />}
              aria-haspopup="menu"
              onClick={openViews}
            />
          </div>
        </div>
      </header>
      <ul className="luna-creator-list" role="listbox" aria-label={t("creator.projects")}>
        {projects.map((project) => row(project, false))}
        {showArchived ? archived.map((project) => row(project, true)) : null}
      </ul>
      <div className="luna-creator-sidebar__pages">
        {youtube?.connected || channelActive ? (
          <button
            type="button"
            className="luna-creator-sidebar__page"
            aria-current={channelActive ? "page" : undefined}
            onClick={onOpenChannel}
          >
            <FilmIcon size={14} />
            {t("creator.youtube.page.title")}
          </button>
        ) : null}
        <button
          type="button"
          className="luna-creator-sidebar__page"
          aria-current={swipesActive ? "page" : undefined}
          onClick={onOpenSwipes}
        >
          <BookmarkIcon size={14} />
          {t("creator.swipes")}
        </button>
      </div>
    </div>
  );
}
