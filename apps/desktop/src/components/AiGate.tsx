/**
 * 「这一步要用 AI，而这台电脑此刻一样都没有」（PRD-19-039）：说清缺什么，按钮直接带过去。
 * 全应用同一套下一步；缺不缺由 `useAiGap` 问。
 */

import { useTranslation } from "react-i18next";

import { AI_GAP_STEPS, type AiGap } from "../hooks/use-ai-gap";
import { goTo } from "../lib/navigate";

export interface AiGateProps {
  gap: AiGap;
  /** 要用 AI 的那个动作（「生成章节」）；旁边已经说清缺什么时不给，只留按钮。 */
  what?: string;
  /** 这一屏的主按钮已经是别的时传 `false`。 */
  primary?: boolean;
  /** 放在一行里的小号按钮。 */
  small?: boolean;
}

export function AiGate({ gap, what, primary = true, small = false }: AiGateProps) {
  const { t } = useTranslation("common");
  return (
    <>
      {what ? <p className="luna-ai-gate__hint">{t(`aiGate.${gap}`, { what })}</p> : null}
      <div className="luna-ai-gate__steps">
        {AI_GAP_STEPS[gap].map((step, index) => (
          <button
            key={step.route}
            type="button"
            className={`luna-btn ${primary && index === 0 ? "luna-btn--primary" : "luna-btn--secondary"}${small ? " luna-btn--sm" : ""}`}
            onClick={() => goTo(step.route)}
          >
            {t(step.labelKey)}
          </button>
        ))}
      </div>
    </>
  );
}
