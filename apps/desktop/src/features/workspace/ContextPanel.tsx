// 信息面板：当前这一篇的大纲、链接与信息（PRD-07-031）。
// 数据与动作仍委托既有面板，保持 Markdown 解析、链接索引与版本恢复各自的单一事实源。

import { useEffect, useState } from "react";
import { useTranslation } from "react-i18next";
import { BookOpenIcon, GraphIcon, InfoIcon, LinkIcon } from "@lunarca/editor-core/Icon";
import type { OutlineHeading } from "@lunarca/editor-core/outline";
import { EmptyState } from "../../components/ui/EmptyState";
import { useTablistNavigation } from "../../hooks/use-tablist-navigation";
import { noteStem } from "../../lib/note-path";
import { BacklinksPanel } from "../editor/BacklinksPanel";
import { NoteInfoPanel } from "../editor/NoteInfoPanel";
import { NoteTagsPanel } from "../editor/NoteTagsPanel";
import { OutgoingLinksPanel } from "../editor/OutgoingLinksPanel";
import { OutlinePanel } from "../editor/OutlinePanel";
import { RelatedPanel } from "../editor/RelatedPanel";
import { VersionHistoryPanel } from "../editor/VersionHistoryPanel";
import { CONTEXT_TABS, type ContextTab } from "./context-panel-tabs";

export type { ContextTab };

/** 页签 → 图标。与注册表分开：注册表是纯数据，图标是组件引用。 */
const TAB_ICONS: Record<ContextTab, typeof BookOpenIcon> = {
  outline: BookOpenIcon,
  links: LinkIcon,
  info: InfoIcon,
};

interface ContextPanelProps {
  path: string | null;
  outline?: OutlineHeading[];
  onOpenPath: (path: string) => void;
  onOpenGraph: (path: string) => void;
  /** 点这一篇的某个标签 → 打开「知识库 → 标签」并选中它（与编辑器内联 `#tag` 同一入口）。 */
  onOpenTag: (tag: string) => void;
  /**
   * 换一篇时落在哪个页签。笔记默认「大纲」；录音与对话给「信息」——它们的正文是时间戳行或对话，
   * 大纲永远是空的（PRD-07-063）。
   */
  defaultTab?: ContextTab;
}

export function ContextPanel({
  path,
  outline,
  onOpenPath,
  onOpenGraph,
  onOpenTag,
  defaultTab = "outline",
}: ContextPanelProps) {
  const { t } = useTranslation("workspace");
  const [activeTab, setActiveTab] = useState<ContextTab>(defaultTab);
  const [versionsOpen, setVersionsOpen] = useState(false);
  const tabs = useTablistNavigation(
    CONTEXT_TABS.map((tab) => tab.id),
    activeTab,
    setActiveTab,
  );

  useEffect(() => {
    setActiveTab(defaultTab);
    setVersionsOpen(false);
  }, [path, defaultTab]);

  if (!path?.endsWith(".md")) {
    return <EmptyState icon={<InfoIcon size={24} />} title={t("panel.noSelection")} />;
  }

  return (
    <div className="luna-context-panel">
      <div className="luna-context-panel__tabs" role="tablist" aria-label={t("panel.tabsLabel")}>
        {CONTEXT_TABS.map(({ id, label }) => {
          const Icon = TAB_ICONS[id];
          return (
            <button
              key={id}
              ref={tabs.register(id)}
              id={`luna-context-tab-${id}`}
              type="button"
              role="tab"
              aria-selected={activeTab === id}
              aria-controls={`luna-context-panel-${id}`}
              tabIndex={tabs.tabIndexOf(id)}
              title={t(label)}
              onClick={() => setActiveTab(id)}
              onKeyDown={tabs.onKeyDown}
            >
              <Icon size={14} />
              <span>{t(label)}</span>
            </button>
          );
        })}
      </div>

      <div className="luna-context-panel__note-actions">
        <span>{noteStem(path)}</span>
        <button
          type="button"
          title={t("panel.openGraph")}
          aria-label={t("panel.openGraph")}
          onClick={() => onOpenGraph(path)}
        >
          <GraphIcon size={14} />
        </button>
      </div>

      <section
        id={`luna-context-panel-${activeTab}`}
        className="luna-context-panel__content"
        role="tabpanel"
        aria-labelledby={`luna-context-tab-${activeTab}`}
      >
        {activeTab === "outline" ? <OutlinePanel path={path} headings={outline} /> : null}
        {activeTab === "links" ? (
          <>
            <BacklinksPanel path={path} onOpenPath={onOpenPath} />
            <OutgoingLinksPanel path={path} onOpenPath={onOpenPath} />
            <RelatedPanel path={path} onOpenPath={onOpenPath} />
          </>
        ) : null}
        {activeTab === "info" ? (
          <>
            <NoteInfoPanel path={path} />
            <NoteTagsPanel path={path} onOpenTag={onOpenTag} />
            {versionsOpen ? (
              <VersionHistoryPanel path={path} onClose={() => setVersionsOpen(false)} />
            ) : (
              <button
                type="button"
                className="luna-btn luna-btn--secondary luna-btn--sm"
                onClick={() => setVersionsOpen(true)}
              >
                {t("panel.version")}
              </button>
            )}
          </>
        ) : null}
      </section>
    </div>
  );
}
