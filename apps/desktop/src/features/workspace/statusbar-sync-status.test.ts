import { describe, expect, it } from "vitest";
import type { SyncOverviewDto, VaultSyncDto } from "../../ipc/bindings";
import { projectStatusBarSync } from "./statusbar-sync-status";

function vault(overrides: Partial<VaultSyncDto> = {}): VaultSyncDto {
  return {
    path: "/v/a",
    name: "工作",
    is_open: true,
    phase: "idle",
    paused: false,
    remote_vault_id: "r1",
    last_synced_ms: 1_700_000_000_000,
    last_error: null,
    conflict_copies: [],
    auto_merges: [],
    held_deletions: 0,
    too_large: [],
    display_path: "~/v/a",
    local_bytes: null,
    cloud_bytes: null,
    bound_account: null,
    sync_drive: null,
    ...overrides,
  };
}

function overview(vaults: VaultSyncDto[], overrides: Partial<SyncOverviewDto> = {}): SyncOverviewDto {
  return {
    gate: "ready",
    paused: null,
    storage: null,
    read_only: null,
    large_paused: null,
    account_frozen: false,
    account_erasing: false,
    vaults,
    ...overrides,
  };
}

describe("projectStatusBarSync", () => {
  it("一个库都没选中、或整体不可用时不占底栏", () => {
    expect(projectStatusBarSync(null).kind).toBe("hidden");
    expect(projectStatusBarSync(overview([vault({ phase: "off" })])).kind).toBe("hidden");
    expect(projectStatusBarSync(overview([vault()], { gate: "signed_out" })).kind).toBe("hidden");
    expect(projectStatusBarSync(overview([vault()], { gate: "strict_local" })).kind).toBe("hidden");
  });

  it("没有事要用户处理就不占底栏：已同步、同步中、暂停、只停大文件、断网", () => {
    for (const quiet of [
      overview([vault()]),
      overview([vault({ phase: "syncing" })]),
      overview([vault()], { paused: { until_ms: 9 } }),
      overview([vault({ phase: "paused", paused: true })]),
      overview([vault()], { large_paused: "metered" }),
      overview([vault({ phase: "error", last_error: "network" })]),
    ]) {
      expect(projectStatusBarSync(quiet).kind).toBe("hidden");
    }
  });

  it("连在另一个账户下的库不算选中：不占底栏、不计数（ADR-151 修订 2026-10-15）", () => {
    const elsewhere = vault({ path: "/v/home", phase: "other_account", bound_account: { label: "jo***@gmail.com", server_host: "api.lunarca.app", server_official: true } });
    expect(projectStatusBarSync(overview([elsewhere])).kind).toBe("hidden");
    const conflicted = { ...elsewhere, conflict_copies: ["a.md", "b.md", "c.md"] };
    expect(projectStatusBarSync(overview([vault(), conflicted])).kind).toBe("hidden");
  });

  it("要用户动手的那件事压过安静的状态，跨库聚合", () => {
    const busy = vault({ path: "/v/b", phase: "syncing" });
    expect(
      projectStatusBarSync(overview([busy, vault({ held_deletions: 61 }), vault({ held_deletions: 4 })])),
    ).toEqual({ kind: "awaiting_confirmation", count: 65 });
    expect(projectStatusBarSync(overview([busy, vault({ phase: "unavailable" })])).kind).toBe(
      "unavailable",
    );
    expect(projectStatusBarSync(overview([busy, vault({ phase: "locked" })])).kind).toBe("locked");
  });

  it("出错按码分成只读 / 其他", () => {
    const err = (code: string) =>
      projectStatusBarSync(overview([vault({ phase: "error", last_error: code })])).kind;
    expect(err("sync_read_only")).toBe("read_only");
    expect(err("sync_quota_exceeded")).toBe("read_only");
    // 失去同步权益（退订 / 降级，PRD-13-015）：同样是「能看不能写」。
    expect(err("sync_not_entitled")).toBe("read_only");
    expect(err("sync_remote_corrupt")).toBe("error");
  });

  it("账户被冻结（纵切 3 C3）：说出上传为什么停了，排在只读之后", () => {
    expect(projectStatusBarSync(overview([vault()], { account_frozen: true })).kind).toBe(
      "account_frozen",
    );
    expect(
      projectStatusBarSync(
        overview([vault({ phase: "error", last_error: "sync_read_only" })], { account_frozen: true }),
      ).kind,
    ).toBe("read_only");
    expect(
      projectStatusBarSync(
        overview([vault({ phase: "error", last_error: "network" })], { account_frozen: true }),
      ).kind,
    ).toBe("account_frozen");
  });

  it("账户正在注销（TDD-18 §4.4）：与冻结分开说，Rust 已判好是哪一种", () => {
    expect(projectStatusBarSync(overview([vault()], { account_erasing: true })).kind).toBe(
      "account_erasing",
    );
    expect(projectStatusBarSync(overview([vault()])).kind).not.toBe("account_erasing");
  });

  it("别的同步盘也在同步这个库（ADR-148 ⑨）：一直写着是哪个盘，排在更急的事之后；没开同步的库不算", () => {
    const both = vault({ sync_drive: "iCloud" });
    expect(projectStatusBarSync(overview([vault(), both]))).toEqual({ kind: "sync_drive", count: 0, drive: "iCloud" });
    expect(projectStatusBarSync(overview([{ ...both, conflict_copies: ["a.md", "b.md"] }])).kind).toBe("conflicts");
    expect(projectStatusBarSync(overview([vault(), { ...both, phase: "off" }])).kind).toBe("hidden");
  });

  it("冲突副本跨库合计", () => {
    expect(
      projectStatusBarSync(overview([vault({ conflict_copies: ["a.md", "b.md"] }), vault({ conflict_copies: ["c.md"] })])),
    ).toEqual({ kind: "conflicts", count: 3 });
  });
});
