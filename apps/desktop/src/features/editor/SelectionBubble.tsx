// 选中文字后的浮条（PRD-06-014 / PRD-06-020）：标题、加粗、斜体、引用、链接、AI 六颗。其余格式与
// 「朗读所选 / 相关笔记 / 存为引文」在右键菜单里。AI 面板不会一选即弹，由这里的 AI 或 ⌘J 召唤——读文、
// 拖选、复制因此不会被一扇面板遮住下一行。
//
// 定位由浮条**自己**量自己的尺寸（`useBoxSize`）再算：优先在选区上方居中，放不下落到下方。
// 宿主只给选区包围盒与编辑器尺寸这两个事实。

import { useRef } from "react";
import { useTranslation } from "react-i18next";
import { cssVariables } from "../../lib/css-variables";
import { useBoxSize } from "../../hooks/use-resize-observer";
import { desktopEditorUi } from "./editor-ui";
import { HeadingIcon, LinkIcon, SparklesIcon } from "@lunarca/editor-core/Icon";
import {
  formatItemShortcut,
  headingItems,
  inlineFormatItems,
  lineBlockItems,
  type EditorFormatAction,
} from "@lunarca/editor-core/editor-actions";
import { BLOCK_ICONS, INLINE_ICONS } from "@lunarca/editor-core/format-icons";
import type { FormatState } from "@lunarca/editor-core/format-commands";
import { placeSelectionBubble, type EditorBox, type SelectionBox } from "@lunarca/editor-core/floating-menu-position";

const { MenuButton } = desktopEditorUi;

/** 首帧（尚未量到自身尺寸）的占位尺寸；layout effect 量到真实值后同帧重算。 */
const FALLBACK_SIZE = { width: 240, height: 36 };

/** 浮条上的格式按钮（标题与链接另画）；键取自共用的条目构建器。 */
const BUBBLE_KEYS = new Set(["bold", "italic", "quote"]);

interface SelectionBubbleProps {
  box: SelectionBox;
  editorSize: EditorBox;
  formatState: FormatState;
  onFormatAction: (action: EditorFormatAction) => void;
  aiTitle: string;
  onAi: () => void;
}

export function SelectionBubble({ box, editorSize, formatState, onFormatAction, aiTitle, onAi }: SelectionBubbleProps) {
  const { t } = useTranslation("editor-core");
  const ref = useRef<HTMLDivElement | null>(null);
  const size = useBoxSize(ref);
  const placed = placeSelectionBubble(
    box,
    editorSize,
    size ? { width: size.inline, height: size.block } : FALLBACK_SIZE,
  );
  const title = (label: string, key: string) => {
    const shortcut = formatItemShortcut(key);
    return shortcut ? t("editor.toolbar.labelShortcut", { label, shortcut }) : label;
  };

  return (
    <div
      ref={ref}
      className="luna-selection-bubble"
      role="toolbar"
      aria-label={t("editor.toolbar.label")}
      data-placement={placed.placement}
      // 动态坐标经 CSS 变量下发（与 AI 面板同一先例），样式仍在 editor-core.css。
      style={cssVariables({
        "--selection-bubble-x": `${placed.x}px`,
        "--selection-bubble-y": `${placed.y}px`,
      })}
      // 气泡上的点击不能把编辑器选区弄丢（mousedown 会把焦点移走并清空选区）。
      onMouseDown={(event) => {
        event.preventDefault();
      }}
    >
      <MenuButton
        kind="text"
        className="luna-format-toolbar__btn"
        title={t("editor.toolbar.headingTitle")}
        entries={headingItems(formatState).map((item) => ({
          kind: "action",
          id: item.key,
          label: t(item.labelKey),
          checked: item.checked,
          shortcut: formatItemShortcut(item.key),
          onSelect: () => onFormatAction(item.action),
        }))}
      >
        <HeadingIcon size={14} />
      </MenuButton>
      {[...inlineFormatItems(formatState), ...lineBlockItems(formatState)]
        .filter((item) => BUBBLE_KEYS.has(item.key))
        .map((item) => {
          const Icon = INLINE_ICONS[item.key] ?? BLOCK_ICONS[item.key];
          return (
            <button
              key={item.key}
              type="button"
              className="luna-format-toolbar__btn"
              aria-pressed={item.checked}
              title={title(t(item.labelKey), item.key)}
              aria-label={t(item.labelKey)}
              onClick={() => onFormatAction(item.action)}
            >
              <Icon size={14} />
            </button>
          );
        })}
      <button
        type="button"
        className="luna-format-toolbar__btn"
        title={title(t("editor.menu.insertLink"), "link")}
        aria-label={t("editor.menu.insertLink")}
        onClick={() => onFormatAction({ kind: "link" })}
      >
        <LinkIcon size={14} />
      </button>
      <span className="luna-format-toolbar__divider" aria-hidden="true" />
      <button
        type="button"
        className="luna-selection-bubble__ai"
        title={aiTitle}
        aria-label={aiTitle}
        onClick={onAi}
      >
        <SparklesIcon size={14} />
        {t("editor:floating.bubble.ai")}
      </button>
    </div>
  );
}
