/** 单测共用：把一篇笔记挂进真的 `NoteEditor`，Worker 换成假的。 */

import { render } from "@testing-library/react";
import { vi } from "vitest";
import type { WorkerClient } from "../worker/worker-client";
import { DialogHost } from "../features/dialog/DialogHost";
import { NoteEditor, type NoteEditorProps } from "../features/editor/NoteEditor";
import { SessionRegistry } from "../features/editor/session-registry";
import { webEditorHost } from "../features/editor/web-editor-host";

export const FILE = { file_id: "f1", path: "写作/甲.md", name: "甲.md", size: 10, mtime_ms: null };

export function mountNoteEditor(
  text: string,
  { props, reply = {} }: { props?: Partial<NoteEditorProps>; reply?: Record<string, (args: Record<string, unknown>) => unknown> } = {},
) {
  const call = vi.fn(async (cmd: string, args: Record<string, unknown>) => {
    if (reply[cmd]) return reply[cmd](args);
    if (cmd === "read") return { file_id: FILE.file_id, path: FILE.path, rev: 1, text };
    if (cmd === "note_local_only") return String(args.text).includes("compute: local");
    return null;
  });
  const client = { call, onEvent: () => () => {} } as unknown as WorkerClient;
  const registry = new SessionRegistry({
    call: call as never,
    conflictLabel: () => "冲突",
    setTimeout: (run, ms) => setTimeout(run, ms),
    clearTimeout: (handle) => clearTimeout(handle as number),
  });
  const all: NoteEditorProps = {
    client,
    host: webEditorHost(client),
    registry,
    file: FILE,
    mode: "live",
    compact: false,
    onHistory: vi.fn(),
    onModeChange: vi.fn(),
    readOnly: null,
    onOpenPath: vi.fn(),
    onOpenWikiLink: vi.fn(),
    onOpenTag: vi.fn(),
    onOpenFolder: vi.fn(),
    fulltext: { state: { state: "none", done: 0, total: 0 }, problem: null, start: vi.fn(), cancel: vi.fn() },
    infoOpen: false,
    onToggleInfo: vi.fn(),
    onDownload: vi.fn(),
    onNotText: vi.fn(),
    onConflictCopy: vi.fn(),
    onNotice: vi.fn(),
    onRename: vi.fn(),
    onRenameTo: vi.fn(async () => null),
    onMove: vi.fn(),
    onDelete: vi.fn(),
    ...props,
  };
  const screen = (next: Partial<NoteEditorProps>) => (
    <DialogHost>
      <NoteEditor {...all} {...next} />
    </DialogHost>
  );
  const view = render(screen({}));
  return { call, registry, props: all, rerender: (next: Partial<NoteEditorProps>) => view.rerender(screen(next)) };
}
