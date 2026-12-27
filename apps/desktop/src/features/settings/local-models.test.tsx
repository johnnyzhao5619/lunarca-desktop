// @vitest-environment happy-dom
/**
 * 「这台电脑上的模型」（PRD-09 §5）：每个模型说清用途、大小与是否在用；能换的只有对话与转写两种，
 * 换到哪由 Rust 按槽写入。Rust 下发的稳定串拼出来的文案键，静态扫描看不到，在这里对账。
 */
import { createElement } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, screen, waitFor, within } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import type { LocalEngineStatusDto, ModelEntryDto } from "../../ipc/bindings";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import en from "../../i18n/locales/en-US/settings.json";
import zh from "../../i18n/locales/zh-CN/settings.json";
import { ImportModelRows, LocalEngineNoticeView, LocalModelList, modelPurpose } from "./LocalModels";

const model = (overrides: Partial<ModelEntryDto>) =>
  ({
    id: "m",
    name: "模型",
    status: "installed",
    effective_capabilities: ["chat"],
    assigned_slots: [],
    on_disk_bytes: 1024,
    est_on_disk_bytes: 1024,
    update_size_bytes: null,
    partial_bytes: null,
    device_fit: "recommended",
    ...overrides,
  }) as ModelEntryDto;

function snapshot(models: ModelEntryDto[]) {
  setCommandReply("modelManagementSnapshot", { status: "ok", data: { models, storage: null } });
  setCommandReply("revalidateCatalogs", null);
  setCommandReply("localEngineStatus", { status: "error", error: "stub" });
}

beforeEach(resetBindingsDouble);
afterEach(cleanup);

describe("这台电脑上的模型", () => {
  it("在用的有徽标、没有「用这个」；没在用的能换过去；自动挑的那几种不给换", async () => {
    snapshot([
      model({ id: "c", name: "向量", effective_capabilities: ["embed"] }),
      model({ id: "a", name: "对话甲", assigned_slots: ["default_llm"] }),
      model({ id: "b", name: "对话乙" }),
    ]);
    setCommandReply("assignModel", { status: "ok", data: null });
    render(withI18n(createElement(LocalModelList)));
    const item = (name: string) => screen.getByText(new RegExp(`^${name} · `)).closest("li")!;
    const row = (name: string) => within(item(name));
    const use = (name: string) => [t("settings:models.use_this"), name].join(" · ");
    await screen.findByText(/^对话甲 · /);
    // 标题说用途，能挑「用哪个」的排在前面。
    expect(row("对话甲").getByText(t("settings:models.purpose.chat"))).toBeTruthy();
    expect(screen.getAllByRole("listitem").indexOf(item("向量"))).toBe(2);
    expect(row("对话甲").getByText(t("settings:models.in_use"))).toBeTruthy();
    expect(row("对话甲").queryByRole("button", { name: use("对话甲") })).toBeNull();
    expect(row("向量").queryByRole("button", { name: use("向量") })).toBeNull();
    fireEvent.click(row("对话乙").getByRole("button", { name: use("对话乙") }));
    await waitFor(() => expect(commandMock("assignModel")).toHaveBeenCalledWith("default_llm", "b"));
  });

  it("推荐的排在同一用途最前、写着「推荐」、没装时是主按钮；都装好了就没有主按钮", async () => {
    const list = (status: ModelEntryDto["status"]) => [
      model({ id: "big", name: "对话大", status: "available", device_fit: "supported" }),
      model({ id: "best", name: "对话荐", status }),
      model({ id: "asr", name: "转写小", status: "available", effective_capabilities: ["transcribe"], device_fit: "unknown" }),
      model({ id: "asr2", name: "转写荐", status, effective_capabilities: ["transcribe"] }),
    ];
    const primary = (view: { container: HTMLElement }) =>
      [...view.container.querySelectorAll(".luna-btn--primary")].map((el) => el.getAttribute("aria-label"));
    const install = (name: string) => [t("settings:models.install"), name].join(" · ");
    snapshot(list("available"));
    const view = render(withI18n(createElement(LocalModelList)));
    const names = async () => (await screen.findAllByText(/^(对话|转写)[大荐小] · /)).map((el) => el.textContent);
    expect((await names()).map((text) => [text!.slice(0, 3), text!.includes(t("settings:models.device_fit.recommended"))])).toEqual([
      ["对话荐", true],
      ["对话大", false],
      ["转写荐", true],
      ["转写小", false],
    ]);
    expect(primary(view)).toEqual([install("对话荐"), install("转写荐")]);
    expect(screen.getByRole("button", { name: install("对话大") }).className).toContain("luna-btn--secondary");
    cleanup();
    snapshot(list("installed"));
    const settled = render(withI18n(createElement(LocalModelList)));
    await names();
    expect(primary(settled)).toEqual([]);
  });

  it("只会语音活动检测的随包小模型不列：没有用途可说", () => {
    expect(modelPurpose(model({ effective_capabilities: ["vad"] }))).toBeNull();
    expect(modelPurpose(model({ effective_capabilities: ["transcribe"] }))).toBe("transcribe");
  });
});

it("模型有任务在跑时，删除卡说明原因、确认按钮按不下去", async () => {
  snapshot([model({ id: "b", name: "对话乙" })]);
  setCommandReply("planDeleteModel", {
    status: "ok",
    data: {
      plan_id: "p",
      model_id: "b",
      name: "对话乙",
      release_bytes: 1024,
      permanent: true,
      can_delete: false,
      blocking_reason: "MODEL_BUSY",
      runtime_digest: null,
    },
  });
  render(withI18n(createElement(LocalModelList)));
  fireEvent.click(await screen.findByRole("button", { name: [t("settings:models.delete"), "对话乙"].join(" · ") }));
  expect((await screen.findByRole("alert")).textContent).toBe(zh.models.plan.reason.MODEL_BUSY);
  const confirm = screen.getByRole("button", { name: t("settings:models.plan.delete_confirm") });
  expect((confirm as HTMLButtonElement).disabled).toBe(true);
});

it("从文件导入时按钮说正在导入，不露出键名", async () => {
  setCommandReply("importLocalGguf", new Promise(() => {}));
  render(withI18n(createElement(ImportModelRows)));
  fireEvent.click(screen.getByRole("button", { name: t("settings:models.import.file") }));
  await screen.findByRole("button", { name: t("settings:models.local_engine.importing") });
  expect(document.body.textContent).not.toMatch(/models\./);
});

describe("推理引擎的提示", () => {
  const engine = (overrides: Partial<LocalEngineStatusDto>) =>
    ({
      gguf_enabled: true,
      runtime_present: true,
      state: "idle",
      last_failure: null,
      refused: [],
      ...overrides,
    }) as LocalEngineStatusDto;
  const show = (status: LocalEngineStatusDto) =>
    render(withI18n(createElement(LocalEngineNoticeView, { status, restarting: false, onRestart: () => {} })));

  it("没事不出现；停下了才说，并给重启", () => {
    expect(show(engine({})).container.innerHTML).toBe("");
    show(engine({ state: "tripped" }));
    expect(screen.getByText(t("settings:models.local_engine.state.tripped"))).toBeTruthy();
    expect(screen.getByRole("button", { name: t("settings:models.local_engine.restart") })).toBeTruthy();
  });

  it("本构建不带推理引擎时什么都不露出", () => {
    expect(show(engine({ gguf_enabled: false, state: "tripped" })).container.innerHTML).toBe("");
  });
});

it("Rust 下发的用途在中英资源包里都有文案", () => {
  for (const purpose of ["chat", "translate", "transcribe", "embed", "diarize"] as const) {
    expect(zh.models.purpose[purpose], purpose).toBeTypeOf("string");
    expect(en.models.purpose[purpose], purpose).toBeTypeOf("string");
  }
});
