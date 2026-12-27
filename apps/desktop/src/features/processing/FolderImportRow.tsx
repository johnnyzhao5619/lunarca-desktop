/**
 * 一次文件夹导入在任务面板里的那一行（PRD-06-065、PRD-04-055）：进度或各几份，展开看逐份与原因。
 *
 * 份数与原因取自 Rust 的账，不由前端数任务算：清走已完成的、重启之后就数不出来了。逐份的行由面板给
 * （与单独的任务同一种），默认收着——一次最多一千份。
 */
import { useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";
import type { FolderImportDto, ProcTaskDto } from "../../ipc/bindings";
import { CheckIcon, ChevronDownIcon, ChevronRightIcon, CloseIcon } from "@lunarca/editor-core/Icon";
import { filesIn, ReasonGroups } from "../../components/ReasonGroups";
import { IconButton } from "../../components/ui/IconButton";
import { isTaskUnsuccessful } from "./processing-labels";

export interface FolderImportRowProps {
  item: FolderImportDto;
  /** 名下还在队列里的任务；「历史」里没有。 */
  tasks?: ProcTaskDto[];
  renderTask?: (task: ProcTaskDto) => ReactNode;
  onStop?: (id: number) => void;
}

export function FolderImportRow({ item, tasks = [], renderTask, onStop }: FolderImportRowProps) {
  const { t } = useTranslation("workspace");
  const [open, setOpen] = useState(false);
  const active = item.pending > 0;
  const failed = filesIn(item.failed);
  const skipped = filesIn(item.skipped);
  const ended = item.imported + item.existing + item.cancelled + failed;
  // 收着时也要看得见此刻在做哪一份，或在等什么。
  const current =
    tasks.find((task) => task.status.state === "running") ?? tasks.find((task) => task.held !== null);
  const rows = open ? tasks : current ? [current] : [];
  // 没成的那几份还在队列里时各有一行，不再按原因列第二遍。
  const listed = [
    { key: "failed", count: failed, groups: tasks.some(isTaskUnsuccessful) ? [] : item.failed },
    { key: "skipped", count: skipped, groups: item.skipped },
  ].filter(({ groups }) => groups.length > 0);
  const counts = (["imported", "existing", "cancelled"] as const)
    .map((key) => ({ key: key as string, count: item[key] }))
    .concat({ key: "failed", count: failed }, { key: "skipped", count: skipped })
    .filter(({ count }) => count > 0)
    .map(({ key, count }) => t(`folderImport.${key}`, { count }));

  return (
    <li
      className="luna-proc-queue__item"
      data-state={active ? "running" : failed > 0 ? "failed" : item.cancelled > 0 ? "cancelled" : "done"}
    >
      <div className="luna-proc-queue__item-row">
        {!active && (
          <span className="luna-proc-queue__item-icon">
            {failed + item.cancelled > 0 ? <CloseIcon size={13} /> : <CheckIcon size={13} />}
          </span>
        )}
        <span className="luna-proc-queue__kind">{t("folderImport.kind")}</span>
        <span className="luna-proc-queue__item-name" title={item.folder}>
          {item.name}
        </span>
        {active && (
          <span className="luna-proc-queue__item-status">
            {t("folderImport.progress", { done: ended, total: ended + item.pending })}
          </span>
        )}
        <span className="luna-proc-queue__item-actions">
          {active && onStop && (
            <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={() => onStop(item.id)}>
              {t("folderImport.stop")}
            </button>
          )}
          {(tasks.length > 0 || listed.length > 0) && (
            <IconButton
              density="sm"
              label={t("folderImport.detail")}
              aria-expanded={open}
              icon={open ? <ChevronDownIcon size={13} /> : <ChevronRightIcon size={13} />}
              onClick={() => setOpen(!open)}
            />
          )}
        </span>
      </div>
      {!active && <p className="luna-proc-queue__reason">{counts.join(" · ")}</p>}
      {rows.length > 0 && renderTask && (
        <ul className="luna-proc-queue__list luna-proc-queue__list--nested">{rows.map(renderTask)}</ul>
      )}
      {open &&
        listed.map(({ key, count, groups }) => (
          <div key={key}>
            <p className="luna-proc-queue__reason">{t(`folderImport.${key}`, { count })}</p>
            <ReasonGroups groups={groups} />
          </div>
        ))}
    </li>
  );
}
