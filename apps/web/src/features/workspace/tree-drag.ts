/**
 * 文件树里的拖拽移动（PRD-21-022）：把一篇或一个文件夹（或选中的一批）拖进另一个文件夹，或拖到根。
 * 落点判断在这里；真正的移动走 `useFileActions` 的「移动」那条路（链接改写、冲突与失败提示都在那里）。
 */

import { useEffect, useRef } from "react";
import { usePointerDrag } from "@lunarca/editor-core/pointer-drag";
import type { ActionTarget } from "./use-file-actions";

/** 触屏上按住多久才开始拖：短按是点，一滑是滚动。 */
export const LONG_PRESS_MS = 350;
/** 悬停在收起的文件夹上多久自动展开。 */
export const HOVER_EXPAND_MS = 600;
/** 离列表上下边缘多近开始自动滚动（px），与每帧滚多少。 */
export const EDGE_PX = 32;
const SCROLL_STEP_PX = 12;

const parentOf = (path: string) => path.split("/").slice(0, -1).join("/");

/**
 * 拖到 `dir` 要搬哪些：拖进自己或自己的子孙文件夹不行（整个落点作废）；已经在 `dir` 里的不动；
 * 没有要搬的就是 `null`（落点不高亮、松手不做事）。
 */
export function dropTargets<T extends ActionTarget>(sources: readonly T[], dir: string): T[] | null {
  const intoSelf = sources.some((item) => item.file_id === null && (dir === item.path || dir.startsWith(`${item.path}/`)));
  if (intoSelf) return null;
  const moving = sources.filter((item) => parentOf(item.path) !== dir);
  return moving.length > 0 ? moving : null;
}

interface TreeDragOptions<T> {
  onMove(sources: readonly T[], dir: string): void;
  scroller: React.RefObject<HTMLElement>;
  expanded: ReadonlySet<string>;
  onExpand(path: string): void;
}

export function useTreeDrag<T extends ActionTarget>({ onMove, scroller, expanded, onExpand }: TreeDragOptions<T>) {
  const drag = usePointerDrag<readonly T[]>((sources, dir) => {
    const moving = dropTargets(sources, dir);
    if (moving) onMove(moving, dir);
  });
  const active = drag.payload !== null;
  const dropDir = drag.payload && drag.dropId !== null && dropTargets(drag.payload, drag.dropId) ? drag.dropId : null;
  const position = useRef(drag.position);
  position.current = drag.position;

  // 悬停在收起的文件夹上停一会儿就展开。
  useEffect(() => {
    if (dropDir === null || dropDir === "" || expanded.has(dropDir)) return;
    const timer = window.setTimeout(() => onExpand(dropDir), HOVER_EXPAND_MS);
    return () => window.clearTimeout(timer);
  }, [dropDir, expanded]);

  // 指针贴近列表上下边缘时自动滚动。
  useEffect(() => {
    if (!active) return;
    let frame = 0;
    const tick = () => {
      const box = scroller.current?.getBoundingClientRect();
      if (box && scroller.current) {
        const { y } = position.current;
        if (y < box.top + EDGE_PX) scroller.current.scrollBy({ top: -SCROLL_STEP_PX });
        else if (y > box.bottom - EDGE_PX) scroller.current.scrollBy({ top: SCROLL_STEP_PX });
      }
      frame = window.requestAnimationFrame(tick);
    };
    frame = window.requestAnimationFrame(tick);
    return () => window.cancelAnimationFrame(frame);
  }, [active, scroller]);

  // 松手落在行上会跟着来一个 click：吞掉它，别把拖到的文件夹又折叠或打开了。
  useEffect(() => {
    if (!active) return;
    const swallow = (event: MouseEvent) => {
      event.preventDefault();
      event.stopPropagation();
    };
    window.addEventListener("click", swallow, true);
    return () => {
      // click 紧跟在 pointerup 之后、早于下一个任务，所以这一轮结束再摘。
      window.setTimeout(() => window.removeEventListener("click", swallow, true), 0);
    };
  }, [active]);

  /** 行上按下：鼠标与笔立即候着（过阈值才算拖）；触屏按住 `LONG_PRESS_MS` 才开始，手指先动了就是在滚动。 */
  function press(event: React.PointerEvent, sources: readonly T[]) {
    if (event.pointerType !== "touch") {
      drag.begin(event, sources);
      return;
    }
    const { clientX, clientY, currentTarget } = event;
    // 长按成了以后，手指再动别让页面跟着滚（滚动一开始浏览器就会取消这次指针）。
    const block = (touch: TouchEvent) => {
      if (touch.cancelable) touch.preventDefault();
    };
    const timer = window.setTimeout(() => {
      drag.begin({ button: 0, clientX, clientY, currentTarget } as React.PointerEvent, sources);
      window.removeEventListener("pointermove", early);
      window.addEventListener("touchmove", block, { passive: false });
    }, LONG_PRESS_MS);
    const cancel = () => {
      window.clearTimeout(timer);
      window.removeEventListener("pointermove", early);
      window.removeEventListener("touchmove", block);
      window.removeEventListener("pointerup", cancel);
      window.removeEventListener("pointercancel", cancel);
    };
    const early = (move: PointerEvent) => {
      if (Math.hypot(move.clientX - clientX, move.clientY - clientY) > 8) cancel();
    };
    window.addEventListener("pointermove", early);
    window.addEventListener("pointerup", cancel);
    window.addEventListener("pointercancel", cancel);
  }

  return { ...drag, active, dropDir, press };
}
