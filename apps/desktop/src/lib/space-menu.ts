import { buildMenu, heading, type ContextMenuItem } from "./context-menu";

/** 选空间的菜单（状态栏与对话输入区同一形态）：各空间在前，「不选任何一个」收尾，当前的打勾。 */
export function spaceMenu(
  spaces: readonly string[],
  selected: string | null,
  copy: { heading: string; none: string },
  onPick: (space: string | null) => void,
): ContextMenuItem[] {
  const item = (space: string | null) => ({
    kind: "action" as const,
    id: `space:${space ?? ""}`,
    label: space ?? copy.none,
    checked: space === selected,
    onSelect: () => {
      if (space !== selected) onPick(space);
    },
  });
  return buildMenu([heading("spaces", copy.heading), ...spaces.map(item), item(null)]);
}
