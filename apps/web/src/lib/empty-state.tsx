/** 列表空着、结果还没来时的两样（不放进某个功能模块：侧栏、库、编辑器、账户都用，放进去就成了循环依赖）。 */

import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";

/** 等结果时的转圈（状态用控件表达，不写「正在载入」那句话；读屏读到的仍是它）。`block`：单独占一块、居中。 */
export function Spinner({ block, label }: { block?: boolean; label?: string }) {
  const { t } = useTranslation("web");
  const spinner = <span className="luna-floating-menu__spinner" role="status" aria-label={label ?? t("reader.loading")} />;
  return block ? <div className="luna-web-loading">{spinner}</div> : spinner;
}

/**
 * 空状态（照桌面 `EmptyState`）：图标、一句说清现在的状况、可选的下一步。`compact` 是侧栏里那一档（小图标、少留白）。
 */
export function EmptyState({ icon, title, description, action, compact }: {
  icon: ReactNode;
  title: string;
  description?: string;
  action?: ReactNode;
  compact?: boolean;
}) {
  return (
    <div className="luna-web-empty" data-compact={compact || undefined}>
      <span className="luna-web-empty__icon">{icon}</span>
      <p className="luna-web-empty__title">{title}</p>
      {description ? <p className="luna-web-empty__description">{description}</p> : null}
      {action ? <div className="luna-web-empty__action">{action}</div> : null}
    </div>
  );
}
