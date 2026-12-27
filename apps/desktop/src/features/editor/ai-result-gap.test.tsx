// @vitest-environment happy-dom
/** 选字改写没成是因为缺 AI（PRD-19-039）：除「重试 / 丢弃」外给同样的去处；翻译按翻译要的模型判断。 */
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { act, cleanup, render, screen } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { computeStatusFixture } from "../../hooks/compute-status-fixture";
import { refreshComputeStatus } from "../../hooks/use-compute-status";
import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { AiResultPanel } from "./AiResultPanel";
import type { FloatingMenuResult } from "./use-floating-menu";

const FAILED: FloatingMenuResult = {
  status: "failed",
  output: "",
  message: "还没有可用的 AI，请到「设置 › AI」添加。",
  failureCode: "PROVIDER_NOT_CONFIGURED",
  action: "optimize",
  truncatedChars: null,
  meta: null,
  chunkProgress: null,
  memory: null,
  library: null,
};

async function open(result: FloatingMenuResult, missing: string[]) {
  setCommandReply("computeStatus", { status: "ok", data: computeStatusFixture({ missing }) });
  await act(() => refreshComputeStatus());
  render(
    withI18n(
      <AiResultPanel scope="selection" result={result} originalText="原文" candidateIndex={0} candidateCount={1}
        onSelectCandidate={() => {}} routeLabel={null} acceptShortcut="⌘↵" onStop={() => {}} onRetry={() => {}}
        onReject={() => {}} onCopy={() => {}} onSaveNote={() => {}} onLand={() => {}} onFollowUp={() => {}}
        onSavePreset={null} onExplain={async () => ""} onBackground={null} fitTarget={null} onSkipMemory={() => {}} />,
    ),
  );
}

const labels = () => screen.getAllByRole("button").map((button) => button.textContent);
const OWN = [t("editor-core:floating.action.retry"), t("editor-core:floating.action.reject")];
const STEPS = [t("common:failure.action.sign_in"), t("common:failure.action.download_model")];

beforeEach(resetBindingsDouble);
afterEach(cleanup);

it("缺对话模型：改写给两步去处；翻译有自己的模型就不给", async () => {
  await open(FAILED, ["chat"]);
  expect(labels()).toEqual([...STEPS, ...OWN]);
  cleanup();
  await open({ ...FAILED, action: "translate" }, ["chat"]);
  expect(labels()).toEqual(OWN);
  cleanup();
  await open({ ...FAILED, action: "translate" }, ["translate"]);
  expect(labels()).toEqual([...STEPS, ...OWN]);
});

it("别的原因没成，或已经不缺了：维持重试与丢弃", async () => {
  await open({ ...FAILED, failureCode: "TIMEOUT" }, ["chat"]);
  expect(labels()).toEqual(OWN);
  cleanup();
  await open(FAILED, []);
  expect(labels()).toEqual(OWN);
});
