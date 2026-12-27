/**
 * 关系图谱主侧栏（PRD-07-057 两层结构 / PRD-06-034）。
 *
 * 图谱此前把搜索、过滤器、聚焦芯片全塞在主区顶部的工具条里，而应用其它目的地一律是
 * 「侧栏承载控制、主区呈现内容」——图谱是唯一的例外（真机反馈「与其他功能页面统一
 * 风格和交互逻辑」）。归位后侧栏分区：搜索（页头，重新布局作页头动作——它是动作
 * 不是过滤器，混进过滤器区语义不对）/ 过滤器。节点颜色直接长在对应开关上，避免另放一份
 * 重复图例。补标签、体检在主题页侧栏的「⋯」里，补标签的进度见 `GraphRescanProgress`。
 *
 * 状态经 `GraphController` 与主区画布共享单一实例（与搜索 / 设置同构）。
 *
 * 网络粒度（PRD-16-062）：「主题 / 笔记」两档，默认主题。主题网络里只有主题节点与共享来源
 * 边，标签、未创建、笔记类型与成熟度这几组过滤器无物可滤，故只在笔记网络里出现。
 */

import { IconButton } from "../../components/ui/IconButton";
import { useTranslation } from "react-i18next";
import { ArrowClockwiseIcon, CloseIcon } from "@lunarca/editor-core/Icon";
import { QueryBox } from "../../components/ui/QueryBox";
import {
  MATURITY_FILTER_GROUP,
  NOTE_TYPE_FILTERS,
  NOTE_TYPE_GROUPS,
} from "./graph-sidebar-config";
import type { GraphController } from "./use-graph-controller";

export function GraphSidebar({ controller }: { controller: GraphController }) {
  const { t } = useTranslation("workspace");
  const {
    mode,
    setMode,
    filtered,
    query,
    setQuery,
    showTags,
    toggleTags,
    showGhosts,
    toggleGhosts,
    showOrphans,
    toggleOrphans,
    noteTypes,
    toggleNoteType,
    showDrafts,
    toggleDrafts,
    focus,
    setFocus,
    focusLabel,
    requestRelayout,
  } = controller;

  return (
    <section className="luna-graph-side" aria-label={t("graph.title")}>
      <header className="luna-graph-side__header luna-sidebar-header">
        <div className="luna-graph-side__title-row">
          <div className="luna-sidebar-header__title">
            <h2>{t("nav.section.network")}</h2>
            <span className="luna-count-badge">
              {/* 第一次读取中不报「0 节点」：真机上那几秒像是图谱空了（K7）。 */}
              {controller.data === null && controller.error === null
                ? t("common:status.loading")
                : t("graph.stats", { nodes: filtered.nodes.length, edges: filtered.edges.length })}
            </span>
          </div>
          <IconButton
            label={t("graph.relayout")}
            icon={<ArrowClockwiseIcon size={14} />}
            onClick={requestRelayout}
          />
        </div>
        <QueryBox
          value={query}
          onChange={setQuery}
          placeholder={t(mode === "topics" ? "graph.searchTopics" : "graph.searchPlaceholder")}
          ariaLabel={t(mode === "topics" ? "graph.searchTopics" : "graph.searchPlaceholder")}
        />
      </header>

      <div className="luna-graph-side__body">
        <section className="luna-graph-side__section" aria-label={t("graph.mode")}>
          <h3 className="luna-graph-side__section-title">{t("graph.mode")}</h3>
          <div className="luna-graph-side__toggles" role="group" aria-label={t("graph.mode")}>
            {(["topics", "notes"] as const).map((value) => (
              <button
                key={value}
                type="button"
                className="luna-pill-toggle"
                aria-pressed={mode === value}
                onClick={() => setMode(value)}
              >
                {t(value === "topics" ? "graph.modeTopics" : "graph.modeNotes")}
              </button>
            ))}
          </div>
        </section>

        <section className="luna-graph-side__section" aria-label={t("graph.filters")}>
          <h3 className="luna-graph-side__section-title">{t("graph.filters")}</h3>
          <div className="luna-graph-side__toggles" role="group" aria-label={t("graph.filters")}>
            {mode === "notes" && (
              <>
                <button
                  type="button"
                  className="luna-pill-toggle"
                  aria-pressed={showTags}
                  onClick={toggleTags}
                >
                  <span
                    className="luna-graph-side__node-dot luna-graph-side__node-dot--tag"
                    aria-hidden="true"
                  />
                  {t("graph.showTags")}
                </button>
                <button
                  type="button"
                  className="luna-pill-toggle"
                  aria-pressed={showGhosts}
                  onClick={toggleGhosts}
                >
                  <span
                    className="luna-graph-side__node-dot luna-graph-side__node-dot--ghost"
                    aria-hidden="true"
                  />
                  {t("graph.showGhosts")}
                </button>
              </>
            )}
            <button
              type="button"
              className="luna-pill-toggle"
              aria-pressed={showOrphans}
              onClick={toggleOrphans}
            >
              {t("graph.showOrphans")}
            </button>
          </div>
        </section>

        {/* 笔记类型（ADR-024）：资料区默认不显示，一键可见——这是视图态，构图与索引不变。 */}
        {mode === "notes" && (
          <section className="luna-graph-side__section" aria-label={t("graph.noteTypes")}>
            <h3 className="luna-graph-side__section-title">{t("graph.noteTypes")}</h3>
            {NOTE_TYPE_GROUPS.map((group) => (
              <div key={group.id} className="luna-graph-side__type-group">
                <p className="luna-graph-side__type-group-title">{t(`graph.${group.label}`)}</p>
                <div
                  className="luna-graph-side__toggles"
                  role="group"
                  aria-label={t(`graph.${group.label}`)}
                >
                  {NOTE_TYPE_FILTERS.filter((entry) => entry.group === group.id).map((entry) => (
                    <button
                      key={entry.type}
                      type="button"
                      className="luna-pill-toggle"
                      aria-pressed={noteTypes.includes(entry.type)}
                      onClick={() => toggleNoteType(entry.type)}
                    >
                      <span
                        className={`luna-graph-side__node-dot luna-graph-side__node-dot--${
                          entry.type === "quick-note" ? "quick" : entry.type
                        }`}
                        aria-hidden="true"
                      />
                      {t(entry.label)}
                    </button>
                  ))}
                </div>
                {/* 成熟度轴（ADR-086）：另起一行、带自己的小标题、**无类型色点**——三处线索
                    一起说同一件事「这不是第六种类型」。记录节点在图上仍按它自己的类型着色，
                    所以这里没有色点可给；而那正是最强的一条线索。 */}
                {group.id === MATURITY_FILTER_GROUP && (
                  <div className="luna-graph-side__maturity">
                    <p className="luna-graph-side__type-group-title">{t("graph.maturity")}</p>
                    <div
                      className="luna-graph-side__toggles"
                      role="group"
                      aria-label={t("graph.maturity")}
                    >
                      <button
                        type="button"
                        className="luna-pill-toggle"
                        aria-pressed={showDrafts}
                        title={t("graph.showDraftsHint")}
                        onClick={toggleDrafts}
                      >
                        {t("graph.showDrafts")}
                      </button>
                    </div>
                  </div>
                )}
              </div>
            ))}
          </section>
        )}

        {focus && (
          <section className="luna-graph-side__section" aria-label={t("graph.focusLabel")}>
            <h3 className="luna-graph-side__section-title">{t("graph.focusLabel")}</h3>
            <div className="luna-graph__focus-chip">
              <span className="luna-graph__focus-name" title={focusLabel ?? undefined}>
                {focusLabel}
              </span>
              {([1, 2] as const).map((depth) => (
                <button
                  key={depth}
                  type="button"
                  className="luna-pill-toggle"
                  aria-pressed={focus.depth === depth}
                  onClick={() => setFocus({ id: focus.id, depth })}
                >
                  {t("graph.depth", { depth })}
                </button>
              ))}
              <button
                type="button"
                className="luna-pill-toggle"
                aria-label={t("graph.exitFocus")}
                title={t("graph.exitFocus")}
                onClick={() => setFocus(null)}
              >
                <CloseIcon size={12} />
              </button>
            </div>
          </section>
        )}
      </div>
    </section>
  );
}
