import type { CSSProperties } from "react";

/** 运行时才知道的数值（拖出来的宽度、拖影的位置）只经 CSS 自定义属性交给样式表，组件里不另写内联样式。 */
export type CssVariables = Record<`--${string}`, string | number | undefined>;

export function cssVariables(values: CssVariables): CSSProperties {
  return values as CSSProperties;
}
