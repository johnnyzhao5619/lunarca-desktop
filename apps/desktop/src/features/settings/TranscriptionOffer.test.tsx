/** 一次性「要用云端转写吗」（ADR-187 ⑤ / PRD-04-070）：出不出只听 Rust 的一个布尔。 */
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it, vi } from "vitest";
import type { ComputeStatusDto } from "../../ipc/bindings";
import zh from "../../i18n/locales/zh-CN/settings.json";
import en from "../../i18n/locales/en-US/settings.json";

const offer = vi.hoisted(() => ({ due: false }));
vi.mock("../../hooks/use-compute-status", () => ({
  useComputeStatus: () => ({ transcription_offer: offer.due }) as ComputeStatusDto,
  refreshComputeStatus: () => Promise.resolve(),
}));

import { TranscriptionOffer } from "./TranscriptionOffer";

describe("TranscriptionOffer", () => {
  it("不该问时什么都不渲染；该问时给两个出口，推荐的那个是主按钮", () => {
    offer.due = false;
    expect(renderToStaticMarkup(<TranscriptionOffer />)).toBe("");
    offer.due = true;
    const html = renderToStaticMarkup(<TranscriptionOffer />);
    // 主按钮在前 = 推荐的那个出口；文案键由下一条用例钉住。
    expect(html.indexOf("luna-btn--primary")).toBeGreaterThan(-1);
    expect(html.indexOf("luna-btn--secondary")).toBeGreaterThan(html.indexOf("luna-btn--primary"));
    expect(html.match(/<button/g)).toHaveLength(2);
  });

  it("中英文案齐全，且说清音频会上传", () => {
    for (const bundle of [zh, en]) {
      const copy = bundle.compute_card.transcription_offer;
      for (const key of ["title", "body", "accept", "keep"] as const) expect(copy[key]).toEqual(expect.any(String));
    }
    expect(zh.compute_card.transcription_offer.body).toContain("上传");
    expect(en.compute_card.transcription_offer.body).toContain("uploaded");
  });
});
