/**
 * 混排清单列哪里（PRD-06-066）：默认只列当前空间，点空间名可换成整个库。录音清单与主题页共用；
 * 没分空间、或选了「不分空间」时没有这一档，照旧列整个库。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { ChevronDownIcon, FolderIcon } from "@lunarca/editor-core/Icon";
import { useContextMenu } from "./ContextMenuHost";
import { buildMenu } from "../lib/context-menu";

export interface ListScope {
  current: string | null;
  /** 只列这个空间；`null` = 整个库。 */
  space: string | null;
  setWhole: (whole: boolean) => void;
}

export function useListScope(current: string | null): ListScope {
  // 记的是「在哪个空间里选了整个库」：换了当前空间，自然回到默认。
  const [wholeIn, setWholeIn] = useState<string | null>(null);
  return {
    current,
    space: wholeIn === current ? null : current,
    setWhole: (whole) => setWholeIn(whole ? current : null),
  };
}

/** 在 `space` 里的这一条列不列（`null` = 不在任何空间）。 */
export const inListScope = (scope: ListScope, space: string | null) =>
  scope.space === null || scope.space === space;

export function ListScopeChip({ scope }: { scope: ListScope }) {
  const { t } = useTranslation("workspace");
  const menu = useContextMenu();
  const { current, space, setWhole } = scope;
  if (current === null) return null;
  const item = (whole: boolean) => ({
    kind: "action" as const,
    id: whole ? "scope_whole" : "scope_current",
    label: t(whole ? "spaces.whole" : "spaces.here"),
    checked: whole === (space === null),
    onSelect: () => setWhole(whole),
  });
  return (
    <button
      type="button"
      className="luna-list-scope"
      aria-haspopup="menu"
      onClick={(event) => menu.open(event, buildMenu([item(false), item(true)]))}
    >
      <FolderIcon size={11} />
      <span className="luna-list-scope__name">{space ?? t("spaces.whole")}</span>
      <ChevronDownIcon size={11} />
    </button>
  );
}

/** 清单末尾：还有 `hidden` 条在别处没列，点了换成整个库。 */
export function ShowWholeLibrary({ scope, hidden }: { scope: ListScope; hidden: number }) {
  const { t } = useTranslation("workspace");
  if (scope.space === null || hidden === 0) return null;
  return (
    <div className="luna-list-more">
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        onClick={() => scope.setWhole(true)}
      >
        {t("spaces.rest", { count: hidden })}
      </button>
    </div>
  );
}
