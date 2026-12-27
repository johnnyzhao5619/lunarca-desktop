/**
 * 录音 HUD 与字幕窗的非阻断横幅（PRD-04-003；纯函数）：**一次只出一条，只有三句话**——
 * 「实时字幕已停 / 实时译文已停 / 实时字幕变慢，录音继续」，原因收在横幅里点开看。
 *
 * 优先级（高 → 低）：字幕停了 > 重连中 > 译文停了（仅转译开着时算）> 负载高。
 * 「停了」压过「重连中」：两条同时挂着会互相矛盾。
 */

export type RecordingBannerHeadline = "captions_stopped" | "translation_stopped" | "captions_slow";

export type RecordingBanner = {
  headline: RecordingBannerHeadline;
  /** `data-tier`：样式档（stopped / reconnecting / yellow / orange / red）。 */
  tier: string;
  /** 原因码（`recording:banner.reason.<码>`；码表随服务端演进增加，认不出的走 `generic`）。 */
  reason: string;
  /** 停录后会不会自动重新转写补齐：账户正在注销、本机没有能补的模型时不承诺。 */
  catchesUp: boolean;
  /** 译文停了怎么接着译；`none` = 这一场恢复不了。字幕与负载由应用自己恢复，没有这一项。 */
  recovery?: TranslationRecovery;
};

export type TranslationRecovery = "download_model" | "sign_in" | "retry" | "none";

export type RecordingBannerInput = {
  transcribeStopped: string | null;
  transcribeReconnecting: boolean;
  translateStopped: string | null;
  translateEnabled: boolean;
  degradedTier: string | null;
  degradedReason: string | null;
};

/** 不是点「重试」就行的那几种：缺模型、要登录，或这一场里改不了。 */
const TRANSLATION_RECOVERY: Record<string, TranslationRecovery> = {
  model_missing: "download_model",
  sign_in_required: "sign_in",
  account_erasing: "none",
  capability_not_allowed: "none",
  strict_local_blocked: "none",
};

/** 全部候选横幅，按优先级排好；上屏的是第一条，其余的原因在点开后一起列出。 */
export function recordingBanners(input: RecordingBannerInput): RecordingBanner[] {
  const banners: RecordingBanner[] = [];
  if (input.transcribeStopped) {
    const reason = input.transcribeStopped.toLowerCase();
    banners.push({
      headline: "captions_stopped",
      tier: "stopped",
      reason,
      catchesUp: reason !== "account_erasing",
    });
  } else if (input.transcribeReconnecting) {
    banners.push({
      headline: "captions_slow",
      tier: "reconnecting",
      reason: "reconnecting",
      catchesUp: true,
    });
  }
  // 译文开着才算：关着的时候「转译停了」不是一件用户关心的事。
  if (input.translateStopped && input.translateEnabled) {
    const code = input.translateStopped.toLowerCase();
    // 「没有配置 AI 服务」就是本机缺翻译模型。
    const reason = code === "provider_not_configured" ? "model_missing" : code;
    const recovery = TRANSLATION_RECOVERY[reason] ?? "retry";
    banners.push({
      headline: "translation_stopped",
      tier: "stopped",
      reason,
      // 本机没有翻译模型、或这一场改不了的，停录后也没有东西能补。
      catchesUp: recovery !== "none" && recovery !== "download_model",
      recovery,
    });
  }
  if (input.degradedTier && input.degradedTier !== "green") {
    banners.push({
      // 红档 = 只录音、不出字，负载降下来自动恢复。
      headline: input.degradedTier === "red" ? "captions_stopped" : "captions_slow",
      tier: input.degradedTier,
      reason: input.degradedReason ?? "high_rtf",
      catchesUp: true,
    });
  }
  return banners;
}
