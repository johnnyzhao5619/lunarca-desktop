import type { TFunction } from "i18next";

/** 带恢复时间的三种额度类失败（PRD-21-062）：说清是哪一种用完、什么时候恢复、可以升级。 */
const ALLOWANCE = new Set(["quota_exhausted", "spend_cap_reached", "free_quota_withheld"]);

/** 有专门一句的失败码；其余一律给通用一句，不裸显码。 */
export const AI_FAILURE_CODES = [
  "web_subscription_required",
  "quota_exhausted",
  "spend_cap_reached",
  "free_quota_withheld",
  "capability_not_allowed",
  "account_frozen",
  "rate_limited",
  "route_lane_empty",
  "network_unavailable",
  "note_local_only",
  "empty_instruction",
  "stream_truncated",
  "empty_after_thinking",
] as const;

/** 与桌面同名的大写码（云端 Provider 的稳定码）→ 网页的文案键。 */
const DESKTOP_CODES: Record<string, string> = {
  TRUNCATED: "stream_truncated",
  EMPTY_AFTER_THINKING: "empty_after_thinking",
};

/**
 * 网页版笔记 AI 的失败码 → 一句人话（服务端码、Worker 码与 WASM 码同一张表）。`resetsAt` 只随额度类失败到达：
 * 文本 AI 额度最早什么时候恢复（`null` = 不会自己恢复或读不到，就不写时间）。
 */
export function aiFailureText(t: TFunction<"web">, code: string, resetsAt: string | null | undefined, language: string): string {
  const key = DESKTOP_CODES[code] ?? code;
  if (ALLOWANCE.has(key)) {
    const time = resetsAt ? new Intl.DateTimeFormat(language, { dateStyle: "medium", timeStyle: "short" }).format(new Date(resetsAt)) : null;
    return t(`ai.failure.${key}`, { reset: time ? t("ai.failure.reset", { time }) : "" });
  }
  return t(`ai.failure.${key}`, { defaultValue: "" }) || t("ai.failure.generic");
}
