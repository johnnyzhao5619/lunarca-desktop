/**
 * 侧栏右边缘的拖柄（PRD-21-011）：拖动、方向键（每次一档）改宽度，双击恢复默认。宽度以 rem 计，
 * 上下限与默认值读自 `web.css` 里的 Token；`null` 是默认。读屏的 `aria-valuenow` 以像素计。
 */

import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import { useTranslation } from "react-i18next";
import { SIDEBAR_ID } from "./Sidebar";

/** 方向键每次调多少（rem）。 */
export const RESIZE_STEP_REM = 1;

function token(name: string): number {
  return parseFloat(getComputedStyle(document.documentElement).getPropertyValue(name));
}

/** 宽度的上下限与默认（rem），读自 Token。 */
export function sidebarBounds() {
  return { min: token("--web-sidebar-min-inline"), max: token("--web-sidebar-max-inline"), fallback: token("--web-sidebar-inline") };
}

export const clampSidebar = (rem: number) => {
  const { min, max } = sidebarBounds();
  return Math.min(max, Math.max(min, rem));
};

export function SidebarResizer({ width, onChange }: { width: number | null; onChange(width: number | null): void }) {
  const { t } = useTranslation("web");
  const handle = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState(false);
  const { min, max, fallback } = sidebarBounds();
  const current = width ?? fallback;
  const remPx = parseFloat(getComputedStyle(document.documentElement).fontSize);

  // 拖的时候整页一个光标、不选中文字。
  useEffect(() => {
    document.documentElement.toggleAttribute("data-resizing", dragging);
    return () => document.documentElement.removeAttribute("data-resizing");
  }, [dragging]);

  function onPointerMove(event: PointerEvent) {
    const left = handle.current?.parentElement?.getBoundingClientRect().left ?? 0;
    onChange(clampSidebar((event.clientX - left) / remPx));
  }

  function onKeyDown(event: KeyboardEvent) {
    const next: Record<string, number> = {
      ArrowLeft: current - RESIZE_STEP_REM,
      ArrowRight: current + RESIZE_STEP_REM,
      Home: min,
      End: max,
    };
    if (!(event.key in next) || event.altKey || event.ctrlKey || event.metaKey || event.shiftKey) return;
    event.preventDefault();
    onChange(clampSidebar(next[event.key]));
  }

  return (
    <div
      ref={handle}
      className="luna-web-resizer"
      role="separator"
      aria-orientation="vertical"
      aria-label={t("nav.sidebarResize")}
      aria-controls={SIDEBAR_ID}
      aria-valuenow={Math.round(current * remPx)}
      aria-valuemin={Math.round(min * remPx)}
      aria-valuemax={Math.round(max * remPx)}
      tabIndex={0}
      title={t("nav.sidebarResizeHint")}
      data-dragging={dragging || undefined}
      onPointerDown={(event) => {
        if (event.button !== 0) return;
        event.currentTarget.setPointerCapture(event.pointerId);
        setDragging(true);
      }}
      onPointerMove={(event) => dragging && onPointerMove(event)}
      onPointerUp={() => setDragging(false)}
      onPointerCancel={() => setDragging(false)}
      onDoubleClick={() => onChange(null)}
      onKeyDown={onKeyDown}
    />
  );
}
