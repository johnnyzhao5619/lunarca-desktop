// @vitest-environment happy-dom
/** 录音窗与字幕窗的横幅（PRD-04-003）：一次一条、三句话，原因点开才看。 */
import { afterEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { RecordingBannerBar } from "./RecordingBannerBar";
import { recordingBanners, type RecordingBannerInput } from "./recording-banner";

function input(overrides: Partial<RecordingBannerInput> = {}): RecordingBannerInput {
  return {
    transcribeStopped: null,
    transcribeReconnecting: false,
    translateStopped: null,
    translateEnabled: true,
    degradedTier: null,
    degradedReason: null,
    ...overrides,
  };
}

const goTo = vi.hoisted(() => vi.fn());
vi.mock("../../lib/navigate", () => ({ goTo }));

afterEach(cleanup);

const stoppedBy = (code: string) => recordingBanners(input({ translateStopped: code }))[0];

const noop = () => {};

describe("录音横幅", () => {
  it("字幕停了压过重连中；译文停了排在后面；绿档不算", () => {
    expect(recordingBanners(input({ degradedTier: "green" }))).toEqual([]);
    const banners = recordingBanners(
      input({
        transcribeStopped: "QUOTA_EXHAUSTED",
        transcribeReconnecting: true,
        translateStopped: "MODEL_MISSING",
        degradedTier: "yellow",
        degradedReason: "window_drop",
      }),
    );
    expect(banners.map((b) => [b.headline, b.reason])).toEqual([
      ["captions_stopped", "quota_exhausted"],
      ["translation_stopped", "model_missing"],
      ["captions_slow", "window_drop"],
    ]);
  });

  it("转译关着时「译文停了」不算；只录音的红档说「字幕已停」", () => {
    expect(recordingBanners(input({ translateStopped: "MODEL_MISSING", translateEnabled: false }))).toEqual([]);
    expect(recordingBanners(input({ degradedTier: "red" }))[0]).toMatchObject({
      headline: "captions_stopped",
      tier: "red",
      reason: "high_rtf",
    });
  });

  it("译文停了，每种原因给一种恢复办法", () => {
    const recovery = (code: string) => stoppedBy(code)?.recovery;
    expect(recovery("MODEL_MISSING")).toBe("download_model");
    expect(recovery("SIGN_IN_REQUIRED")).toBe("sign_in");
    for (const code of ["PROVIDER_UNAVAILABLE", "TIMEOUT", "RATE_LIMITED", "RESOURCE_EXHAUSTED", "没见过的码"]) {
      expect(recovery(code), code).toBe("retry");
    }
    for (const code of ["STRICT_LOCAL_BLOCKED", "CAPABILITY_NOT_ALLOWED", "ACCOUNT_ERASING"]) {
      expect(recovery(code), code).toBe("none");
    }
    // 字幕停了由应用自己恢复，横幅不给按钮。
    expect(recordingBanners(input({ transcribeStopped: "MODEL_MISSING" }))[0]?.recovery).toBeUndefined();
  });

  it("「没有配置 AI 服务」与「缺模型」是同一件事：说同一句、给同一个按钮", () => {
    expect(stoppedBy("PROVIDER_NOT_CONFIGURED")).toEqual(stoppedBy("MODEL_MISSING"));
  });

  it("缺模型：横幅上直接给「下载模型」，原因里说下好会接着译，不承诺停录后补齐", () => {
    render(withI18n(<RecordingBannerBar {...input({ translateStopped: "MODEL_MISSING" })} onRetryTranslate={noop} />));
    fireEvent.click(screen.getByRole("button", { name: t("recording:banner.recovery.download_model") }));
    expect(goTo).toHaveBeenCalledWith("settings://ai/models");
    fireEvent.click(screen.getByRole("button", { name: t("recording:banner.why") }));
    expect(screen.getByText(t("recording:banner.resumes"))).toBeTruthy();
    expect(screen.queryByText(t("recording:banner.catchesUp"))).toBeNull();
  });

  it("登录失效去登录；其余点「重试」交给会话接着译", () => {
    const onRetryTranslate = vi.fn();
    const { rerender } = render(
      withI18n(<RecordingBannerBar {...input({ translateStopped: "SIGN_IN_REQUIRED" })} onRetryTranslate={onRetryTranslate} />),
    );
    fireEvent.click(screen.getByRole("button", { name: t("common:failure.action.sign_in") }));
    expect(goTo).toHaveBeenCalledWith("settings://account");
    rerender(withI18n(<RecordingBannerBar {...input({ translateStopped: "TIMEOUT" })} onRetryTranslate={onRetryTranslate} />));
    fireEvent.click(screen.getByRole("button", { name: t("common:action.retry") }));
    expect(onRetryTranslate).toHaveBeenCalledOnce();
  });

  it("恢复不了的照实说，不给按钮", () => {
    render(withI18n(<RecordingBannerBar {...input({ translateStopped: "STRICT_LOCAL_BLOCKED" })} onRetryTranslate={noop} />));
    fireEvent.click(screen.getByRole("button", { name: t("recording:banner.why") }));
    expect(screen.getByText(t("recording:banner.notThisSession"))).toBeTruthy();
    expect(screen.getAllByRole("button")).toHaveLength(1);
  });

  it("只上屏一句，点「原因」才列出全部原因；补不回来的不承诺会补齐", () => {
    const { rerender } = render(
      withI18n(<RecordingBannerBar {...input({ transcribeStopped: "TIMEOUT", translateStopped: "没见过的码" })} onRetryTranslate={noop} />),
    );
    expect(screen.getByRole("status").textContent).toContain(t("recording:banner.captions_stopped"));
    expect(screen.queryByText(t("recording:banner.reason.timeout"))).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: t("recording:banner.why") }));
    expect(screen.getByText(t("recording:banner.reason.timeout"))).toBeTruthy();
    expect(screen.getByText(t("recording:banner.reason.generic"))).toBeTruthy();
    expect(screen.getByText(t("recording:banner.catchesUp"))).toBeTruthy();
    rerender(withI18n(<RecordingBannerBar {...input({ transcribeStopped: "ACCOUNT_ERASING" })} onRetryTranslate={noop} />));
    expect(screen.queryByText(t("recording:banner.catchesUp"))).toBeNull();
  });
});
