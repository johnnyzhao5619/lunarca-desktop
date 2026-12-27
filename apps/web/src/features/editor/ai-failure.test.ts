import { describe, expect, it } from "vitest";
import i18n from "../../i18n/i18n";
import { AI_FAILURE_CODES, aiFailureText } from "./ai-failure";

describe("笔记 AI 失败文案", () => {
  it("每个有专门一句的码在中英两份里都有那一句，不落到通用一句", async () => {
    for (const language of ["zh-CN", "en-US"]) {
      await i18n.changeLanguage(language);
      const t = i18n.getFixedT(language, "web");
      for (const code of AI_FAILURE_CODES) {
        expect(aiFailureText(t, code, null, language), `${language} ${code}`).not.toBe(t("ai.failure.generic"));
      }
    }
  });

  it("桌面同名的大写码（推理吃光额度、流被截断）取网页那一句", async () => {
    await i18n.changeLanguage("zh-CN");
    const t = i18n.getFixedT("zh-CN", "web");
    expect(aiFailureText(t, "EMPTY_AFTER_THINKING", null, "zh-CN")).toBe(t("ai.failure.empty_after_thinking"));
    expect(aiFailureText(t, "TRUNCATED", null, "zh-CN")).toBe(t("ai.failure.stream_truncated"));
    expect(aiFailureText(t, "something_new", null, "zh-CN")).toBe(t("ai.failure.generic"));
  });
});
