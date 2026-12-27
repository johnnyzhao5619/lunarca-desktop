/**
 * 宿主留给编辑器的两格（PRD-07-065）：一格放「阅读 / AI / ⋯」，一格放改名输入框。
 *
 * 已经有一行页头的宿主（笔记的标签行、创作的页签排与灵感页头）因此不再画第二层——笔记名只说
 * 一次。没有的（速记、独立窗口、副库窗口）拿到 `null`，编辑器自己画一行薄页头。
 */

import {
  createContext,
  useContext,
  useMemo,
  useRef,
  useState,
  type MutableRefObject,
  type ReactNode,
} from "react";
import type { ContextMenuEntry } from "../../lib/context-menu";

export interface EditorTabSlot {
  /** 动作那一格的 DOM 落点。 */
  actions: HTMLElement | null;
  setActions: (element: HTMLElement | null) => void;
  /** 活跃标签上改名输入框的落点；没在改名时为 `null`。 */
  title: HTMLElement | null;
  setTitle: (element: HTMLElement | null) => void;
  renaming: boolean;
  setRenaming: (renaming: boolean) => void;
  /** 这里能不能改名：项目的主页、研究与脚本跟着项目改名，单改一篇会和项目脱开。 */
  renamable: boolean;
  /** 宿主自己的几条（分屏、移到新窗口、在笔记中打开……）：编辑器的「⋯」点开那一刻来取。 */
  paneMenu: MutableRefObject<() => ContextMenuEntry[]>;
}

const EditorTabSlotContext = createContext<EditorTabSlot | null>(null);

export function useEditorTabSlot(): EditorTabSlot | null {
  return useContext(EditorTabSlotContext);
}

export function EditorTabSlotProvider({ renamable = true, children }: { renamable?: boolean; children: ReactNode }) {
  const [actions, setActions] = useState<HTMLElement | null>(null);
  const [title, setTitle] = useState<HTMLElement | null>(null);
  const [renaming, setRenaming] = useState(false);
  const paneMenu = useRef<() => ContextMenuEntry[]>(() => []);
  const value = useMemo(
    () => ({ actions, setActions, title, setTitle, renaming, setRenaming, renamable, paneMenu }),
    [actions, title, renaming, renamable],
  );
  return <EditorTabSlotContext.Provider value={value}>{children}</EditorTabSlotContext.Provider>;
}

/** 「阅读 / AI / ⋯」落在这里；`menu` 是宿主要并进那个「⋯」的几条。 */
export function EditorActionsSlot({ menu }: { menu?: () => ContextMenuEntry[] }) {
  const slot = useEditorTabSlot();
  if (slot) slot.paneMenu.current = menu ?? (() => []);
  return <span className="luna-editor__actions-slot" ref={slot?.setActions} />;
}

/** 这一篇的名字：平时显示 `children`，改名时换成输入框。 */
export function EditorTitleSlot({ children }: { children: ReactNode }) {
  const slot = useEditorTabSlot();
  return slot?.renaming ? <span className="luna-editor__title-slot" ref={slot.setTitle} /> : children;
}
