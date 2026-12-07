import { beforeEach, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { commandMock, resetBindingsDouble } from "../../ipc/bindings-test-double";
import { confirmLeavingVoiceClone } from "./leave-guard";

const t = (key: string) => key;

beforeEach(resetBindingsDouble);

it("有未提交的段时切出空间：先确认；确认后由 Rust 清空样本并放行", async () => {
  commandMock("voiceCloneTrainingUnsubmitted").mockResolvedValue(true);
  const clear = commandMock("voiceCloneTrainingClear").mockResolvedValue({ status: "ok", data: null });
  const ask = vi.fn().mockResolvedValue(true);
  await expect(confirmLeavingVoiceClone("voice_clone", "notes", ask, t)).resolves.toBe(true);
  expect(ask).toHaveBeenCalledWith({
    title: "voiceClone.record.leave.title",
    description: "voiceClone.record.leave.description",
    confirmLabel: "voiceClone.record.leave.confirm",
  });
  expect(clear).toHaveBeenCalledTimes(1);
});

it("取消：留在原地，样本不动", async () => {
  commandMock("voiceCloneTrainingUnsubmitted").mockResolvedValue(true);
  const clear = commandMock("voiceCloneTrainingClear");
  const ask = vi.fn().mockResolvedValue(false);
  await expect(confirmLeavingVoiceClone("voice_clone", "apps", ask, t)).resolves.toBe(false);
  expect(clear).not.toHaveBeenCalled();
});

it("没有未提交的段：直接切换，不问", async () => {
  commandMock("voiceCloneTrainingUnsubmitted").mockResolvedValue(false);
  const ask = vi.fn();
  await expect(confirmLeavingVoiceClone("voice_clone", "notes", ask, t)).resolves.toBe(true);
  expect(ask).not.toHaveBeenCalled();
});

it("不是从语音克隆切出（或空间内换分区）：不查、不问", async () => {
  const query = commandMock("voiceCloneTrainingUnsubmitted");
  const ask = vi.fn();
  await expect(confirmLeavingVoiceClone("notes", "apps", ask, t)).resolves.toBe(true);
  await expect(confirmLeavingVoiceClone("voice_clone", "voice_clone", ask, t)).resolves.toBe(true);
  expect(query).not.toHaveBeenCalled();
  expect(ask).not.toHaveBeenCalled();
});
