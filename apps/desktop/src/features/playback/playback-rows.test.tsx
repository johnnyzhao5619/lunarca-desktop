// @vitest-environment happy-dom
/**
 * 回放画的是给人读的行，改的是原始段（PRD-04-023 / TDD-10 §2）：双击一条合并出来的行，
 * 它展开回原始段，保存用的是那一段自己的起止——用行的起止去存，Rust 一条都匹配不上。
 */

import { afterEach, expect, it, vi } from "vitest";
import { cleanup, fireEvent, render, waitFor } from "@testing-library/react";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));
vi.mock("./TranscriptKnowledgeNotice", () => ({ TranscriptKnowledgeNotice: () => null }));
vi.mock("../../components/ContextMenuHost", async (original) => ({
  ...(await original<typeof import("../../components/ContextMenuHost")>()),
  useContextMenu: () => ({ open: () => {} }),
}));
vi.mock("../../components/ConfirmHost", async (original) => ({
  ...(await original<typeof import("../../components/ConfirmHost")>()),
  useConfirm: () => async () => true,
}));

import { commandMock, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { withI18n } from "../../i18n/i18n-test-fixture";
import { PlaybackProvider } from "./playback-host";
import { SyncPlaybackView } from "./SyncPlaybackView";

afterEach(() => {
  cleanup();
  resetBindingsDouble();
});

const point = (start_ms: number, end_ms: number, text: string, first: number, last: number) => ({
  start_ms,
  end_ms,
  text,
  translation: null,
  speaker: null,
  issues: [],
  cps: null,
  first_segment: first,
  last_segment: last,
});

it("双击合并出来的行会展开成原始段，保存按那一段的起止", async () => {
  setCommandReply("appsList", []);
  setCommandReply("listSettings", { status: "ok", data: [] });
  setCommandReply("processingQueueSnapshot", []);
  setCommandReply("loadSyncPlayback", {
    status: "ok",
    data: {
      parts: [],
      cues: [point(0, 900, "大家好 我们开始", 0, 1), point(900, 2000, "第一项", 2, 2)],
      segments: [point(0, 400, "大家好", 0, 0), point(400, 900, "我们开始", 1, 1), point(900, 2000, "第一项", 2, 2)],
      bookmarks: [],
      composite_id: null,
      fallback_media_rel: null,
      media_kind: "audio",
      total_duration_ms: 2000,
      speaker_names: {},
      speakers: [],
      next_speaker_id: "speaker:1",
      transcript: "ready",
      source_url: null,
    },
  });
  const view = render(
    withI18n(
      <PlaybackProvider>
        <SyncPlaybackView noteRel="录音/a.md" />
      </PlaybackProvider>,
    ),
  );
  const rows = () => Array.from(view.container.querySelectorAll<HTMLElement>(".luna-playback__cue"));
  await waitFor(() => expect(rows()).toHaveLength(2));

  fireEvent.doubleClick(rows()[0]);
  expect(rows()).toHaveLength(3);
  const editor = rows()[0].querySelector("textarea")!;
  expect(editor.value).toBe("大家好");

  fireEvent.doubleClick(rows()[1]);
  fireEvent.change(rows()[1].querySelector("textarea")!, { target: { value: "现在开始" } });
  fireEvent.submit(rows()[1].querySelector("form")!);
  await waitFor(() =>
    expect(commandMock("updatePlaybackCue")).toHaveBeenCalledWith("录音/a.md", 400, 900, "现在开始", null),
  );
  await waitFor(() => expect(rows()).toHaveLength(2));
});
