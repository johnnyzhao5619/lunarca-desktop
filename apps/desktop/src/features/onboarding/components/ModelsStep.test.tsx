/** 模型准备步：服务端形态下预选两个本机小模型，一颗按钮一并下载（PRD-14-010 / ADR-187 ⑨）。 */
import { renderToStaticMarkup } from "react-dom/server";
import { describe, expect, it } from "vitest";
import type { HardwareSummaryDto, ModelEntryDto, SetupStatusDto } from "../../../ipc/bindings";
import zh from "../../../i18n/locales/zh-CN/onboarding.json";
import en from "../../../i18n/locales/en-US/onboarding.json";
import { ModelsStep } from "./ModelsStep";

const entry = (id: string, status: string): ModelEntryDto =>
  ({
    id,
    name: id,
    status,
    size_bytes: 1024 * 1024 * 1024,
    partial_bytes: null,
    license_label: "Apache-2.0",
    coreml_available: false,
    effective_capabilities: [],
  }) as unknown as ModelEntryDto;

function render(location: string, statuses: [string, string]): string {
  const summary = {
    chip: "M",
    memory_bytes: 16 * 1024 ** 3,
    tier: "standard",
    recommended_asr_model_id: "none",
    recommended_llm_model: "none",
    recommended_short_task_models: location === "on_device" ? [] : ["mt", "embed"],
  } as unknown as HardwareSummaryDto;
  const models = {
    models: [entry("mt", statuses[0]), entry("embed", statuses[1])],
    error: null,
    progressById: {},
    coremlPhaseById: {},
  } as unknown as Parameters<typeof ModelsStep>[0]["models"];
  return renderToStaticMarkup(
    <ModelsStep
      hardware={{ loading: false, summary } as Parameters<typeof ModelsStep>[0]["hardware"]}
      models={models}
      setup={{ compute_location: location } as unknown as SetupStatusDto}
    />,
  );
}

// 测试环境的 navigator 不报连通性：钉成在线，否则离线分支把下载入口都收起来。
Object.defineProperty(globalThis.navigator, "onLine", { value: true, configurable: true });

describe("ModelsStep 的本机小模型预选", () => {
  it("服务端形态：两个都没装时给「一并下载」，两张卡各自仍可单独下载", () => {
    const html = render("official_cloud", ["downloadable", "downloadable"]);
    expect(html).toContain("short_task_title");
    expect(html).toContain("short_task_install_all");
    expect(html.match(/luna-onboarding-item__main/g)?.length).toBeGreaterThanOrEqual(2);
  });

  it("只剩一个没装时不再给「一并下载」（那张卡自己的按钮就够了）；完全本机形态整段不出", () => {
    expect(render("official_cloud", ["installed", "downloadable"])).not.toContain("short_task_install_all");
    expect(render("on_device", ["downloadable", "downloadable"])).not.toContain("short_task_title");
  });

  it("中英文案齐全，合计体积进按钮", () => {
    for (const bundle of [zh, en]) {
      const copy = bundle.step.models;
      expect(copy.short_task_title).toEqual(expect.any(String));
      expect(copy.short_task_hint).toEqual(expect.any(String));
      expect(copy.short_task_install_all).toContain("{{size}}");
    }
  });
});
