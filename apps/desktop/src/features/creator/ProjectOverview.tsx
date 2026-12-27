/**
 * 「材料」（ADR-162 ⑫ / ADR-165 ⑥ / ADR-167 ③，PRD-19-004 / 037 / 044）：项目首页右侧的面板——
 * 一期视频的脚本、研究、发布包与来源列成一份清单，写明各自什么时候动过、还没动笔的写「还没开始」；
 * 末尾一个入口「添加来源…」（文件、网页、文字、库里的笔记），文件也可以直接拖进这块面板。
 *
 * 「属于这个项目」怎么判、归哪一类、来源是什么类型、动笔了没有、先后顺序全在 Rust
 * （`creator_project_overview`）；为什么算进来（谁链到谁、在哪个文件夹）不写给用户看。来源还在
 * 转写 / 转换时就地标出状态（处理队列按 `note_rel`）。写研究简报、从简报出发在标题旁的「⋯」里
 * （ADR-167 ⑥）。这里只渲染、发命令（ADR-003）。
 */

import { useEffect, useRef, useState, type MouseEvent as ReactMouseEvent } from "react";
import { useTranslation } from "react-i18next";
import {
  commands,
  type OverviewItemDto,
  type ProjectOverviewDto,
} from "../../ipc/bindings";
import { useContextMenu } from "../../components/ContextMenuHost";
import { EllipsisIcon, PlusIcon } from "@lunarca/editor-core/Icon";
import { IconButton } from "../../components/ui/IconButton";
import { useVaultReload } from "../../hooks/use-vault-reload";
import { buildMenu, type ContextMenuEntry } from "../../lib/context-menu";
import { formatRelativeTime } from "@lunarca/editor-core/format-relative-time";
import { onePerNote } from "../../lib/one-per-note";
import { PROJECT_DROP_ATTR } from "../../lib/project-file-drop";
import { vaultErrorText } from "../../lib/vault-error";
import { noteTaskState } from "../processing/processing-labels";
import { useProcessingQueueSelector } from "../processing/use-processing-queue";
import type { MaterialImport } from "./use-material-import";
import { useProjectDrop } from "./use-project-drop";
import { postPageNotice } from "./CreatorPage";
import { Loading } from "../../components/ui/Loading";
import { BriefNextDialog, ResearchBriefDialog, SourceGuideDialog } from "./ResearchDialogs";

export interface ProjectOverviewProps {
  /** 项目主页的库相对路径。 */
  home: string;
  /** 点一篇：在项目工作区里打开它。 */
  onOpenNote: (path: string) => void;
  /** 点「发布包」：去发布页签（那里一步步做，不是打开那篇笔记）。 */
  onOpenPublish: () => void;
  /**
   * 一行的笔记菜单（右键或「···」；打开、重命名、删除……，宿主组装，ADR-167 ①）。`leading` 是
   * 这一行专有、排在最前的几项（如「移出项目」）。
   */
  onItemMenu: (event: ReactMouseEvent, path: string, leading?: ContextMenuEntry[]) => void;
  /** 添加来源的状态（与页头「下一步」共用一份）。 */
  materials: MaterialImport;
}

/** 项目自己的几篇叫「P-脚本」「P-研究」：在项目里不再重复项目名。 */
function nameInProject(title: string, home: string): string {
  const project = `${(home.split("/").pop() ?? home).replace(/\.md$/, "")}-`;
  return title.startsWith(project) && title.length > project.length ? title.slice(project.length) : title;
}

/** 一条来源此刻在不在处理（每行自己按篇订，队列推进时只重渲染这一行）。 */
function SourceStatus({ path }: { path: string }) {
  const { t } = useTranslation("workspace");
  const state = useProcessingQueueSelector((queue) => noteTaskState(queue.items, path));
  if (!state) return null;
  return (
    <span className="luna-creator-page__task-state" data-state={state}>
      {t(`creator.page.status.${state}`)}
    </span>
  );
}

export function ProjectOverview({ home, onOpenNote, onOpenPublish, onItemMenu, materials }: ProjectOverviewProps) {
  const { t, i18n } = useTranslation("workspace");
  const menu = useContextMenu();
  const [overview, setOverview] = useState<ProjectOverviewDto | null>(null);
  /** 取数失败的说明（取到了就清掉）。 */
  const [notice, setNotice] = useState<string | null>(null);
  /** 面板上一个动作（移出项目）的结果；重取不清它。 */
  const [result, setResult] = useState<string | null>(null);
  /** 开着的来源指南（哪一条）。 */
  const [guideFor, setGuideFor] = useState<OverviewItemDto | null>(null);
  const [briefOpen, setBriefOpen] = useState(false);
  const [nextOpen, setNextOpen] = useState(false);
  /** 最近一次取数（后到的旧结果不覆盖新结果）。 */
  const requestRef = useRef(0);

  const load = () => {
    const request = ++requestRef.current;
    void commands.creatorProjectOverview(home).then((reply) => {
      if (request !== requestRef.current) return;
      if (reply.status !== "ok") {
        setNotice(vaultErrorText(reply.error));
        return;
      }
      setNotice(null);
      setOverview(reply.data);
    });
  };

  useEffect(load, [home, materials.changes]);
  // 项目里新建、移入移出、改了链接：重取一次。
  useVaultReload(load);

  const dropRef = useProjectDrop<HTMLElement>((paths) => void materials.importPaths(paths));

  /** 「移出项目」：只拿掉研究笔记里的那一行，文件不动。 */
  const removeFromProject = async (item: OverviewItemDto) => {
    const reply = await commands.creatorUnlinkSource(home, item.path);
    setResult(
      reply.status === "ok" ? t("creator.overview.removedNotice", { name: item.title }) : vaultErrorText(reply.error),
    );
    load();
  };

  const openMenu = (event: ReactMouseEvent, item: OverviewItemDto) => {
    const leading: ContextMenuEntry[] = [];
    if (item.group === "sources") {
      leading.push({
        kind: "action",
        id: "overview_source_guide",
        label: t("creator.overview.sourceGuide"),
        onSelect: () => setGuideFor(item),
      });
    }
    if (item.removable) {
      leading.push({
        kind: "action",
        id: "overview_remove_from_project",
        label: t("creator.overview.removeFromProject"),
        onSelect: () => void removeFromProject(item),
      });
    }
    onItemMenu(event, item.path, leading.length > 0 ? leading : undefined);
  };
  const sources = overview?.items.filter((item) => item.group === "sources") ?? [];

  const publishNote = overview?.items.find((item) => item.group === "publish");
  const items = overview?.items.filter((item) => item.group !== "publish") ?? [];
  const now = Date.now();
  const when = (item: OverviewItemDto | undefined) =>
    item?.started ? formatRelativeTime(item.modified_ms, now, i18n.language) : t("creator.overview.notStarted");

  const openBriefMenu = (event: ReactMouseEvent) =>
    menu.open(
      event,
      buildMenu([
        { kind: "action", id: "overview_write_brief", label: t("creator.overview.writeBrief"), onSelect: () => setBriefOpen(true) },
        { kind: "action", id: "overview_from_brief", label: t("creator.overview.fromBrief"), onSelect: () => setNextOpen(true) },
      ]),
    );

  return (
    <aside
      ref={dropRef}
      className="luna-overview__materials"
      aria-labelledby="project-materials-title"
      {...{ [PROJECT_DROP_ATTR]: home }}
    >
      <div className="luna-overview__materials-header">
        <h2 id="project-materials-title">{t("creator.overview.title")}</h2>
        <div className="luna-overview__materials-actions">
          {sources.length > 0 ? (
            <IconButton
              density="sm"
              label={t("creator.overview.actions")}
              icon={<EllipsisIcon size={14} />}
              aria-haspopup="menu"
              onClick={openBriefMenu}
            />
          ) : null}
          <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={materials.openAdd}>
            <PlusIcon size={12} />
            {t("creator.overview.addSources")}
          </button>
        </div>
      </div>

      {notice ? (
        <p className="luna-creator-page__hint" role="status">
          {notice}
        </p>
      ) : null}
      {result ? (
        <p className="luna-creator-page__hint" role="status">
          {result}
        </p>
      ) : null}
      {materials.notice && !materials.addOpen ? (
        <p className="luna-creator-page__hint" role="status">
          {materials.notice}
        </p>
      ) : null}
      {overview === null && notice === null ? <Loading /> : null}
      {overview ? (
        <ul className="luna-creator-page__list">
          {items.map((item) => (
            <li key={item.path} className="luna-creator-page__menu-row" onContextMenu={(event) => openMenu(event, item)}>
              <button type="button" className="luna-creator-page__item" title={item.path} onClick={() => onOpenNote(item.path)}>
                <span className="luna-creator-page__item-title">{nameInProject(item.title, home)}</span>
                {item.kind ? <span className="luna-overview__kind">{t(`creator.overview.kind.${item.kind}`)}</span> : null}
                {item.group === "sources" ? <SourceStatus path={item.path} /> : null}
                <span className="luna-creator-page__item-meta">{when(item)}</span>
              </button>
              <IconButton
                className="luna-creator-page__row-more"
                density="sm"
                label={t("creator.overview.more", { name: item.title })}
                icon={<EllipsisIcon size={14} />}
                aria-haspopup="menu"
                onClick={(event) => openMenu(event, item)}
              />
            </li>
          ))}
          <li>
            <button type="button" className="luna-creator-page__item" onClick={onOpenPublish}>
              <span className="luna-creator-page__item-title">{t("creator.overview.publishKit")}</span>
              <span className="luna-creator-page__item-meta">{when(publishNote)}</span>
            </button>
          </li>
          {overview.exports.map((path) => (
            <li key={path}>
              <button
                type="button"
                className="luna-creator-page__item"
                title={t("common:menu.revealInFileManager")}
                onClick={() => void commands.revealVaultPath(path)}
              >
                <span className="luna-creator-page__item-title">{path.split("/").pop()}</span>
                <span className="luna-creator-page__item-meta">{t("creator.overview.exported")}</span>
              </button>
            </li>
          ))}
        </ul>
      ) : null}
      {guideFor ? <SourceGuideDialog path={guideFor.path} title={guideFor.title} onClose={() => setGuideFor(null)} /> : null}
      {briefOpen ? (
        <ResearchBriefDialog
          home={home}
          sources={sources}
          onClose={() => setBriefOpen(false)}
          onCreated={(path) => {
            setBriefOpen(false);
            load();
            onOpenNote(path);
          }}
        />
      ) : null}
      {nextOpen ? (
        <BriefNextDialog
          home={home}
          onClose={() => setNextOpen(false)}
          onTopicSaved={() => {
            setNextOpen(false);
            setResult(t("creator.overview.topicSaved"));
          }}
          onScriptDrafted={(draft) => {
            setNextOpen(false);
            const drafted = t(draft.into_script ? "creator.overview.scriptDrafted" : "creator.overview.scriptDraftAside");
            const used = onePerNote(draft.library?.sources ?? []).map((note) => note.title);
            // 接着就切到脚本页，这块面板随之卸下：交给工作区的提示条说，留在面板里没人看得到。
            postPageNotice({
              text: used.length > 0 ? t("creator.overview.scriptLibrary", { drafted, titles: used.join(" · ") }) : drafted,
              tone: "info",
            });
            load();
            onOpenNote(draft.path);
          }}
        />
      ) : null}
    </aside>
  );
}
