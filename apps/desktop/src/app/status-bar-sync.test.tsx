// @vitest-environment happy-dom
/** 状态栏的同步指示点了去哪：冲突直接打开那一篇副本，其余落到账户页「云同步」一节（PRD-07-045）。 */
import { afterEach, expect, it, vi } from "vitest";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";

vi.mock("../ipc/bindings", () => import("../ipc/bindings-test-double"));

import { resetBindingsDouble, setCommandReply } from "../ipc/bindings-test-double";
import type { VaultSyncDto } from "../ipc/bindings";
import { withI18n } from "../i18n/i18n-test-fixture";
import { NAVIGATE_EVENT } from "../lib/navigate";
import { StatusBarSync } from "./StatusBarIndicators";

const routes: string[] = [];
const onNavigate = (event: Event) => routes.push((event as CustomEvent<string>).detail);

afterEach(() => {
  cleanup();
  resetBindingsDouble();
  window.removeEventListener(NAVIGATE_EVENT, onNavigate);
  routes.length = 0;
});

async function click(vault: Partial<VaultSyncDto>) {
  window.addEventListener(NAVIGATE_EVENT, onNavigate);
  setCommandReply("syncOverview", {
    status: "ok",
    data: {
      gate: "ready",
      paused: null,
      storage: null,
      read_only: null,
      large_paused: null,
      account_frozen: false,
      account_erasing: false,
      vaults: [
        {
          path: "/v",
          name: "工作",
          is_open: true,
          phase: "idle",
          paused: false,
          remote_vault_id: "r",
          last_synced_ms: null,
          last_error: null,
          conflict_copies: [],
          auto_merges: [],
          held_deletions: 0,
          too_large: [],
          display_path: "~/v",
          local_bytes: 1,
          cloud_bytes: null,
          bound_account: null,
          sync_drive: null,
          ...vault,
        },
      ],
    },
  });
  render(withI18n(<StatusBarSync />));
  await act(async () => {});
  fireEvent.click(screen.getByRole("button"));
  await act(async () => {});
}

const copy = (path: string, kind: string) => ({ path, kind, original: "周报.md" });

it("同步出错：落到「云同步」那一节，不停在账户页顶部", async () => {
  await click({ phase: "error", last_error: "server" });
  expect(routes).toEqual(["settings://account/sync"]);
});

it("只有一篇冲突副本：直接打开它，不数别的同步盘那篇", async () => {
  setCommandReply("conflictCopies", {
    status: "ok",
    data: [
      copy("周报 (Pat's conflicted copy 2026-10-05).md", "dropbox"),
      copy("周报 (冲突副本 2026-10-05).md", "lunarca"),
    ],
  });
  await click({ conflict_copies: ["周报 (冲突副本 2026-10-05).md"] });
  expect(routes).toEqual(["notes://周报 (冲突副本 2026-10-05).md"]);
});

it("不止一篇：落到「云同步」那一节的冲突清单", async () => {
  const paths = ["周报 (冲突副本 2026-10-05).md", "周报 (冲突 网页 2026-10-06).md"];
  setCommandReply("conflictCopies", { status: "ok", data: paths.map((path) => copy(path, "lunarca")) });
  await click({ conflict_copies: paths });
  expect(routes).toEqual(["settings://account/sync"]);
});

it("副本不在打开着的这个库里：落到「云同步」那一节", async () => {
  setCommandReply("conflictCopies", { status: "ok", data: [] });
  await click({ conflict_copies: ["a (冲突副本 2026-10-05).md"] });
  expect(routes).toEqual(["settings://account/sync"]);
});
