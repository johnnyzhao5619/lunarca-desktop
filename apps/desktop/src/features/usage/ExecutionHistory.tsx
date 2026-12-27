/**
 * 任务面板的「历史」（PRD-10-051 / PRD-07-056）：这台电脑上跑过的 AI 任务——做了什么、在哪跑、
 * 成没成。全应用只此一份。
 */

import { useMemo, useState, type MouseEvent as ReactMouseEvent } from "react";
import { useTranslation } from "react-i18next";
import { FilteredList } from "../command/FilteredList";
import { TaskStatus } from "../../components/TaskStatus";
import { IconButton } from "../../components/ui/IconButton";
import { QueryBox } from "../../components/ui/QueryBox";
import { EmptyState } from "../../components/ui/EmptyState";
import { useConfirm } from "../../components/ConfirmHost";
import { formatDuration } from "../../lib/format-duration";
import { formatCount, formatDateTime } from "../../lib/format-datetime";
import { useUsage, terminalStatusKind, type UsageRow } from "./use-usage";
import { useContextMenu } from "../../components/ContextMenuHost";
import { buildMenu } from "../../lib/context-menu";
import { commands } from "../../ipc/bindings";
import { ArrowClockwiseIcon, CopyIcon, TrashIcon } from "@lunarca/editor-core/Icon";
import { Loading } from "../../components/ui/Loading";

export function ExecutionHistory() {
  const { t, i18n } = useTranslation("usage");
  const { t: tCommon } = useTranslation("common");
  const contextMenu = useContextMenu();
  const ask = useConfirm();
  const { rows, summary, loading, clear } = useUsage();
  const [query, setQuery] = useState("");
  const empty = useMemo(
    () =>
      loading ? (
        <Loading />
      ) : (
        <EmptyState icon={<ArrowClockwiseIcon size={24} />} title={t("empty")} />
      ),
    [loading, t, tCommon],
  );

  /** 只读记录：能做的只有把这条抄走。 */
  function openRowMenu(event: ReactMouseEvent, row: UsageRow) {
    contextMenu.open(
      event,
      buildMenu([
        {
          kind: "action",
          id: "copy",
          label: tCommon("menu.copy"),
          icon: <CopyIcon size={13} />,
          onSelect: () => {
            void commands.popupCopy(row.searchText);
          },
        },
      ]),
    );
  }

  async function confirmClear() {
    const ok = await ask({
      title: t("action.clear_title"),
      description: t("action.clear_desc"),
      confirmLabel: t("action.clear"),
      destructive: true,
    });
    if (ok) await clear();
  }

  // 只说有数的那几样：没采用过笔记 AI 的人不该看到一个「—」。
  const totals = [
    t("total.records", { count: Number(summary?.records ?? 0) }),
    (summary?.audio_seconds ?? 0) > 0
      ? t("total.audio", { duration: formatDuration(summary?.audio_seconds ?? 0) })
      : null,
    summary?.ai_accept_rate_pct == null
      ? null
      : t("total.aiAccept", { pct: summary.ai_accept_rate_pct }),
  ].filter(Boolean);

  return (
    <section className="luna-usage" aria-label={t("list_label")}>
      <div className="luna-usage__toolbar">
        <QueryBox
          value={query}
          onChange={setQuery}
          placeholder={t("search_placeholder")}
          ariaLabel={t("search_label")}
        />
        <IconButton
          density="sm"
          className="luna-icon-btn--danger"
          label={t("action.clear")}
          icon={<TrashIcon size={13} />}
          disabled={rows.length === 0}
          onClick={() => void confirmClear()}
        />
      </div>
      {rows.length > 0 ? <p className="luna-usage__totals">{totals.join(" · ")}</p> : null}
      <FilteredList<UsageRow>
        className="luna-command-list luna-usage__list"
        pageSize={20}
        pageLabel={t("list_label")}
        items={rows}
        query={query}
        getKey={(row) => row.id}
        getText={(row) => row.searchText}
        empty={empty}
        onActivate={() => {}}
        rowContextMenu={openRowMenu}
        renderRow={({ item }) => {
          const capability = t(`capability.${item.capability}`, { defaultValue: item.capability });
          const origin = t(`origin.${item.origin}`, { defaultValue: item.origin });
          const statusKind = terminalStatusKind(item.terminalStatus);
          const statusLabel = t(`termstatus.${item.terminalStatus}`, {
            defaultValue: t(`termstatus.${statusKind}`, { defaultValue: item.terminalStatus }),
          });
          // 本地转写、本地嵌入这类任务没有 token 概念（两端皆空）——整条度量不出现，与下面
          // 「音频时长」只在有值时出现同一形态。只缺一端时说「—」，不拿 0 冒充。
          const tokenText = (value: number | null) =>
            value === null ? t("row.notApplicable") : formatCount(value, i18n.language);
          const metrics = [
            item.tokensIn !== null || item.tokensOut !== null
              ? t("row.tokens", { in: tokenText(item.tokensIn), out: tokenText(item.tokensOut) })
              : null,
            item.audioSeconds > 0
              ? t("row.audio", { duration: formatDuration(item.audioSeconds) })
              : null,
            // 「在哪跑的」是这张表的导语承诺过的事，此前只有两个机器串（ADR-126 第 6 条）。
            // 位置由 Rust 下发；补列之前的历史行没有它，那时只写模型名，不猜一个位置。
            item.location === null
              ? item.model
              : t("row.ran_on", {
                  location: t(`location.${item.location}`, { defaultValue: item.location }),
                  model: item.model,
                }),
            // 没在平常那一侧跑的原因（ADR-193 ⑤）。
            item.reason ? t(`reason.${item.reason}`, { defaultValue: "" }) : null,
            // 档位（ADR-083 ②）：同一个能力的两档在服务端是两条独立的链，可以一条好
            // 一条坏。没有这一格时，「弹窗翻译全失败而资料蒸馏全正常」在这张表上读起来
            // 像是同一件事的成功与失败——真机 2026-08-31 的排查就卡在这里。
            item.serviceClass ? t(`row.lane.${item.serviceClass}`, { defaultValue: "" }) : null,
          ]
            .filter(Boolean)
            .join(" · ");
          // 失败必须说出**为什么**：这张表是本机唯一的失败历史面（服务端账本只记它
          // 受理过的那些）。走与弹窗/对话同一份 `common:failure.*`，未登记的码回退通用
          // 兜底句——**绝不裸显错误码**（TDD-15 §4.3）。
          const failureText =
            statusKind === "failed" && item.errorCode
              ? tCommon(`failure.${item.errorCode}`, {
                  defaultValue: tCommon("failure.generic"),
                })
              : null;
          return (
            <div className="luna-usage__row">
              <div className="luna-usage__row-main">
                <strong>{capability}</strong>
                <TaskStatus kind={statusKind} label={statusLabel} />
                <span className="luna-usage__row-origin">{origin}</span>
              </div>
              <small className="luna-usage__row-metrics">{metrics}</small>
              {failureText ? (
                <small className="luna-usage__row-failure">{failureText}</small>
              ) : null}
              <small className="luna-usage__row-time">
                {formatDateTime(item.finishedAtMs, i18n.language)}
              </small>
            </div>
          );
        }}
      />
    </section>
  );
}
