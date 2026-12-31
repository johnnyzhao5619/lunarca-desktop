import { createInstance } from "i18next";
import { describe, expect, it } from "vitest";

import { t } from "../i18n/i18n-test-fixture";
import enCloud from "../i18n/locales/en-US/cloud.json";
import type { UsageEstimateDto } from "../ipc/bindings";
import { estimateLine, shortfallFailureCode, shortfallText } from "./task-estimate";

/**
 * 任务前预估的那一句话（纵切 3 C4，PRD-13-040 ②）：分钟 / credits 由 Rust 换算好，这里只拼句；
 * 每一句都带「约」，最终以服务端计量为准。
 */
describe("预估的那一句话", () => {
  it("转写：约消耗多少分钟，从预付扣时说约多少 credits", () => {
    const estimate: UsageEstimateDto = {
      amounts: [{ unit: "minutes", minutes: 61 }],
      outcome: { state: "prepaid", credits: 2.5 },
    };
    const line = estimateLine(estimate, t, "zh-CN");
    expect(line).toBe(
      t("cloud:estimate.line", {
        consumption: t("cloud:estimate.consumption", {
          amounts: t("cloud:estimate.amount_minutes", { minutes: "61" }),
        }),
        ledger: t("cloud:estimate.from_prepaid", { credits: "2.5" }),
      }),
    );
    expect(line).toContain("约");
  });

  it("文本生成：先说多少再说是什么；没有专门说法的计量项用它在用量页的名字", () => {
    const line = estimateLine(
      {
        amounts: [
          { unit: "dimension", dimension: "tokens_in", amount: 12000 },
          { unit: "dimension", dimension: "tokens_out", amount: 3000 },
          { unit: "dimension", dimension: "requests", amount: 1 },
        ],
        outcome: { state: "subscription" },
      },
      t,
      "zh-CN",
    );
    expect(line).toBe("约消耗 12,000 个输入 token、3,000 个输出 token、请求数 1，从订阅额度扣");
  });

  it("英文：计量项的名字放在数字后面时不大写开头", async () => {
    const en = createInstance();
    await en.init({ lng: "en-US", resources: { "en-US": { cloud: enCloud } }, interpolation: { escapeValue: false } });
    const line = estimateLine(
      { amounts: [{ unit: "dimension", dimension: "tokens_in", amount: 7759 }], outcome: { state: "subscription" } },
      (key, options) => en.t(key, options),
      "en-US",
    );
    expect(line).toBe("Uses about 7,759 input tokens, from your subscription quota");
  });

  it("不够或服务端没列出消耗：这一句不说（不足另有提示）", () => {
    expect(
      estimateLine(
        { amounts: [{ unit: "minutes", minutes: 3 }], outcome: { state: "insufficient", reason: "quota", on_device: false } },
        t,
        "zh-CN",
      ),
    ).toBeNull();
    expect(estimateLine({ amounts: [], outcome: { state: "subscription" } }, t, "zh-CN")).toBeNull();
  });

  it("不够：说需要多少；这台电脑接得了就说由它完成，接不了才说没有开始", () => {
    const short = (onDevice: boolean): UsageEstimateDto => ({
      amounts: [{ unit: "minutes", minutes: 60 }],
      outcome: { state: "insufficient", reason: "quota", on_device: onDevice },
    });
    const need = t("cloud:estimate.consumption", {
      amounts: t("cloud:estimate.amount_minutes", { minutes: "60" }),
    });
    expect(shortfallText(short(true), t, "zh-CN")).toBe(t("cloud:estimate.on_device.body", { need }));
    expect(shortfallText(short(false), t, "zh-CN")).toBe(t("cloud:estimate.short.quota.body", { need }));
    expect(
      shortfallText({ amounts: [], outcome: { state: "subscription" } }, t, "zh-CN"),
    ).toBeNull();
  });

  it("不足的原因 → 失败码：修复按钮与失败卡同一张表", () => {
    expect(shortfallFailureCode("quota")).toBe("QUOTA_EXHAUSTED");
    expect(shortfallFailureCode("spend_cap")).toBe("SPEND_CAP_REACHED");
  });
});
