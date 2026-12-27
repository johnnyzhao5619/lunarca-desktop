/**
 * 项目的操作菜单（ADR-167 ①②，PRD-19-043）：侧栏的项目行、看板各视图的卡片与项目页头「更多」
 * 打开的是**同一份**——打开、移到阶段、发布日期、渠道、重命名、在 Finder 中显示、归档 / 取消
 * 归档、删除项目。菜单只在这里定义，三处各自只决定「在哪儿打开」；页头已经在项目里，「打开项目」
 * 换成它自己的几条（`here`）。
 *
 * 删哪几项由 Rust 定（`creator_project_deletion`：专属同名文件夹删整个，否则只删主页与
 * 以「<项目>-」开头的笔记），与笔记删除同一条通道，做完给撤销（`deleteNotes`）。
 * 出错说在当前创作页的页头提示条里（`postPageNotice`），不进全局状态栏。
 */

import { useTranslation } from "react-i18next";
import type { MouseEvent as ReactMouseEvent } from "react";

import { commands, type ProjectStageDto } from "../../ipc/bindings";
import { useContextMenu } from "../../components/ContextMenuHost";
import { usePrompt } from "../../components/PromptHost";
import { deleteNotes } from "../undo/undo-receipt";
import { buildMenu, type ContextMenuEntry } from "../../lib/context-menu";
import { formatMonthDay } from "../../lib/format-datetime";
import { vaultErrorText } from "../../lib/vault-error";
import { stageLabelKey } from "./creator-board";
import { postPageNotice } from "./CreatorPage";

/** 菜单作用的那个项目。 */
export interface ProjectMenuTarget {
  /** 项目主页的库相对路径。 */
  home: string;
  title: string;
  stage: ProjectStageDto;
  archived: boolean;
  /** 计划发布日期（`YYYY-MM-DD`）；没排期为 `null`。 */
  publishDate: string | null;
}

/** 菜单动作之后宿主要做的事（导航与刷新归宿主，菜单不知道当前在看哪一页）。 */
export interface ProjectMenuNav {
  onOpen: (home: string, tab: "overview" | "publish") => void;
  /** 改名之后：正看着这个项目就跟到新主页。 */
  onRenamed: (from: string, to: string) => void;
  /** 删除之后：正看着这个项目（或它里面的笔记）就回看板。 */
  onDeleted: (home: string, targets: readonly string[]) => void;
  /** 阶段、归档变了：看板与项目页重读。 */
  onChanged: (home: string) => void;
}

const listeners = new Set<(home: string) => void>();

/** 订阅「某个项目被菜单改过了」（项目页据此重读页头；改名与删除另由宿主导航）。 */
export function subscribeProjectChanges(listener: (home: string) => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

function announceChange(home: string) {
  for (const listener of listeners) listener(home);
}

/**
 * @param stages 「移到」列出的阶段（看板的列序；收起的列也能移过去）。
 * @returns 在某个事件位置打开某个项目的菜单。
 */
export function useProjectMenu(nav: ProjectMenuNav, stages: readonly ProjectStageDto[]) {
  const { t, i18n } = useTranslation("workspace");
  const menu = useContextMenu();
  const prompt = usePrompt();

  const changed = (home: string) => {
    announceChange(home);
    nav.onChanged(home);
  };

  const move = async (target: ProjectMenuTarget, stage: ProjectStageDto) => {
    const reply = await commands.creatorSetProjectStage(target.home, stage);
    if (reply.status !== "ok") {
      postPageNotice({ text: vaultErrorText(reply.error), tone: "error" });
      return;
    }
    changed(target.home);
  };

  const rename = async (target: ProjectMenuTarget) => {
    const name = await prompt({
      title: t("creator.projectMenu.renameTitle", { name: target.title }),
      description: t("creator.projectMenu.renameDescription"),
      label: t("creator.projectMenu.nameLabel"),
      value: target.title,
      confirmLabel: t("creator.projectMenu.renameConfirm"),
    });
    if (name === null || name === target.title) return;
    const reply = await commands.creatorRenameProject(target.home, name);
    if (reply.status === "error") {
      postPageNotice({ text: vaultErrorText(reply.error), tone: "error" });
      return;
    }
    nav.onRenamed(target.home, reply.data);
  };

  const setPublishDate = async (target: ProjectMenuTarget, date: string | null) => {
    const reply = await commands.creatorSetPublishDate(target.home, date);
    if (reply.status === "error") {
      postPageNotice({ text: vaultErrorText(reply.error), tone: "error" });
      return;
    }
    changed(target.home);
  };

  const pickPublishDate = async (target: ProjectMenuTarget) => {
    const date = await prompt({
      title: t("creator.projectMenu.dateTitle", { name: target.title }),
      label: t("creator.projectMenu.dateLabel"),
      value: target.publishDate ?? "",
      type: "date",
    });
    if (date !== null && date !== target.publishDate) await setPublishDate(target, date);
  };

  const setArchived = async (target: ProjectMenuTarget, archived: boolean) => {
    const reply = await commands.creatorSetArchived(target.home, archived);
    if (reply.status === "error") {
      postPageNotice({ text: vaultErrorText(reply.error), tone: "error" });
      return;
    }
    postPageNotice({
      text: t(archived ? "creator.projectMenu.archivedNotice" : "creator.projectMenu.restoredNotice"),
      tone: "info",
    });
    changed(target.home);
  };

  const remove = async (target: ProjectMenuTarget) => {
    const targets = await commands.creatorProjectDeletion(target.home);
    if (targets.status !== "ok") {
      postPageNotice({ text: vaultErrorText(targets.error), tone: "error" });
      return;
    }
    const deleted = await deleteNotes(targets.data, (text) => postPageNotice({ text, tone: "error" }));
    if (deleted.length > 0) nav.onDeleted(target.home, deleted);
  };

  return (event: ReactMouseEvent, target: ProjectMenuTarget, here?: (ContextMenuEntry | false)[]) => {
    menu.open(
      event,
      buildMenu([
        ...(here ?? [
          {
            kind: "action" as const,
            id: "project_open",
            label: t("creator.projectMenu.open"),
            onSelect: () => nav.onOpen(target.home, "overview"),
          },
        ]),
        {
          kind: "submenu",
          id: "project_move",
          label: t("creator.projectMenu.moveTo"),
          items: stages
            .filter((stage) => stage !== target.stage)
            .map((stage) => ({
              kind: "action" as const,
              id: `project_move_${stage}`,
              label: t(stageLabelKey(stage)),
              onSelect: () => void move(target, stage),
            })),
        },
        {
          kind: "action",
          id: "project_date",
          label: target.publishDate
            ? t("creator.projectMenu.dateSet", { date: formatMonthDay(target.publishDate, i18n.language) })
            : t("creator.projectMenu.date"),
          onSelect: () => void pickPublishDate(target),
        },
        target.publishDate !== null && {
          kind: "action",
          id: "project_date_clear",
          label: t("creator.projectMenu.dateClear"),
          onSelect: () => void setPublishDate(target, null),
        },
        // 渠道在发布页签的第一行里选（它决定那里要包装几份）。
        {
          kind: "action",
          id: "project_channels",
          label: t("creator.projectMenu.channels"),
          onSelect: () => nav.onOpen(target.home, "publish"),
        },
        { kind: "separator", id: "project_sep_edit" },
        { kind: "action", id: "project_rename", label: t("creator.projectMenu.rename"), onSelect: () => void rename(target) },
        {
          kind: "action",
          id: "project_reveal",
          label: t("common:menu.revealInFileManager"),
          onSelect: () => void commands.revealVaultPath(target.home),
        },
        target.archived
          ? { kind: "action", id: "project_restore", label: t("creator.projectMenu.restore"), onSelect: () => void setArchived(target, false) }
          : { kind: "action", id: "project_archive", label: t("creator.projectMenu.archive"), onSelect: () => void setArchived(target, true) },
        { kind: "separator", id: "project_sep_danger" },
        { kind: "action", id: "project_delete", label: t("creator.projectMenu.delete"), danger: true, onSelect: () => void remove(target) },
      ]),
    );
  };
}
