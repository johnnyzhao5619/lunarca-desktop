/**
 * 「此刻缺不缺 AI、怎么补」：没有本机模型、也没有连着能对话的服务端时才算缺。
 *
 * 在哪跑、本机有没有模型都由 Rust 算（`compute_status`，ADR-003），这里只问那份快照；登录解决
 * 不了的（开着严格本地、或已经登录却选了只用本机）不给「去登录」。
 */

import type { FailureGuidance } from "../i18n/failure";
import { useComputeStatus } from "./use-compute-status";

/** 缺的那一样：登录或下载都行，还是只能下载本机模型。 */
export type AiGap = "signIn" | "model";

/** 要用的是哪一种：在同一处跑，只是本机要的模型不同。 */
export type AiCapability = "chat" | "translate";

const DOWNLOAD_MODEL: FailureGuidance = {
  labelKey: "common:failure.action.download_model",
  route: "settings://ai/models",
};

/** 补上 AI 的那几步，按先后。 */
export const AI_GAP_STEPS: Record<AiGap, readonly FailureGuidance[]> = {
  signIn: [{ labelKey: "common:failure.action.sign_in", route: "settings://account" }, DOWNLOAD_MODEL],
  model: [DOWNLOAD_MODEL],
};

/** 快照还没取回时当作不缺。 */
export function useAiGap(capability: AiCapability = "chat"): AiGap | null {
  const status = useComputeStatus();
  const missing = status?.local_candidates.find((item) => item.capability === capability)?.readiness === "model_missing";
  if (!status || !missing || status.routes.some((route) => route.capability === "chat" && route.location === "server")) {
    return null;
  }
  return status.location === "on_device" ? "signIn" : "model";
}
