// @vitest-environment happy-dom
/**
 * 「在 Lunarca 中批准」同意框（TDD-19 §6，PRD-23-004）：每个状态都有原因与下一步；同意内容分开说
 * 能授出与授不出的能力；满额或无可授项时同意按钮灰掉并说明原因；决定、再试一次、关掉都只发命令，
 * 判定全在 Rust。
 */
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("../../ipc/bindings", () => import("../../ipc/bindings-test-double"));

import { t, withI18n } from "../../i18n/i18n-test-fixture";
import { commandMock, emitEvent, listenerCount, resetBindingsDouble, setCommandReply } from "../../ipc/bindings-test-double";
import { OAuthApprovalDialog } from "./OAuthApprovalDialog";

const flush = () => act(async () => {});

const REQUEST_ID = "00000000-0000-4000-8000-000000000007";

function request(extra: Record<string, unknown> = {}) {
  return {
    id: REQUEST_ID,
    client_name: "ChatGPT",
    client_verified: false,
    redirect: { kind: "website", host: "chatgpt.com" },
    scopes: [
      { scope: "inference", grantable: false },
      { scope: "twin_drafts", grantable: true },
    ],
    connected: 3,
    max_connected: 10,
    expires_at: "2026-12-06T10:00:00Z",
    ...extra,
  };
}

function ready(block: string | null = null, extra: Record<string, unknown> = {}) {
  return { kind: "ready", request: request(extra), block };
}

async function renderWith(pending: unknown) {
  setCommandReply("oauthApprovalPending", pending);
  render(withI18n(<OAuthApprovalDialog />));
  await flush();
}

const button = (key: string) => screen.getByRole("button", { name: t(`cloud:oauth_approval.${key}`) });

beforeEach(resetBindingsDouble);
afterEach(cleanup);

describe("OAuthApprovalDialog", () => {
  it("没有待处理的请求：什么都不显示", async () => {
    await renderWith(null);
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(listenerCount("oauthApprovalReceived")).toBe(1);
  });

  it("同意内容：未验证标记、会跳回哪里、能授出与授不出分开说、会议分身的告知、已连接数", async () => {
    await renderWith(ready());
    const dialog = screen.getByRole("dialog", {
      name: t("cloud:oauth_approval.title_named", { name: "ChatGPT" }),
    });
    expect(dialog.textContent).toContain(t("cloud:oauth_approval.unverified"));
    expect(dialog.textContent).toContain(t("cloud:oauth_approval.unverified_note"));
    expect(dialog.textContent).toContain(t("cloud:oauth_approval.redirect.website", { host: "chatgpt.com" }));
    const granted = screen.getByRole("region", { name: t("cloud:oauth_approval.granted_title") });
    expect(granted.textContent).toContain(t("cloud:oauth_approval.scope.twin_drafts"));
    expect(granted.textContent).toContain(t("cloud:oauth_approval.twin_disclosure"));
    expect(granted.textContent).not.toContain(t("cloud:oauth_approval.scope.inference"));
    const withheld = screen.getByRole("region", { name: t("cloud:oauth_approval.withheld_title") });
    expect(withheld.textContent).toContain(t("cloud:oauth_approval.scope.inference"));
    expect(dialog.textContent).toContain(t("cloud:oauth_approval.connected", { connected: 3, max: 10 }));
    expect(button("approve")).not.toHaveProperty("disabled", true);
  });

  it("已验证的客户端不带未验证标记；跳回本机程序与应用各有说法", async () => {
    await renderWith(ready(null, { client_verified: true, redirect: { kind: "this_computer" } }));
    expect(screen.getByRole("dialog").textContent).not.toContain(t("cloud:oauth_approval.unverified"));
    expect(screen.getByRole("dialog").textContent).toContain(t("cloud:oauth_approval.redirect.this_computer"));
    cleanup();
    await renderWith(ready(null, { redirect: { kind: "app", scheme: "cursor" } }));
    expect(screen.getByRole("dialog").textContent).toContain(t("cloud:oauth_approval.redirect.app", { scheme: "cursor" }));
  });

  it("满额：同意灰掉并说明，可去账户页；拒绝照样可点", async () => {
    await renderWith(ready("full", { connected: 10 }));
    expect(button("approve")).toHaveProperty("disabled", true);
    expect(button("deny")).toHaveProperty("disabled", false);
    expect(screen.getByRole("alert").textContent).toBe(t("cloud:oauth_approval.block.full"));
    fireEvent.click(button("go_account"));
    expect(commandMock("oauthApprovalDismiss")).toHaveBeenCalledTimes(1);
    expect(commandMock("openWorkspaceRoute")).toHaveBeenCalledWith("settings://account");
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("一项都授不出：同意灰掉并说明", async () => {
    await renderWith(
      ready("nothing_grantable", {
        scopes: [{ scope: "twin_drafts", grantable: false }],
      }),
    );
    expect(button("approve")).toHaveProperty("disabled", true);
    expect(screen.getByRole("alert").textContent).toBe(t("cloud:oauth_approval.block.nothing_grantable"));
    expect(screen.queryByRole("region", { name: t("cloud:oauth_approval.granted_title") })).toBeNull();
  });

  it("同意：带上请求 ID 提交，成功后提示回到那个应用继续，关掉即清掉", async () => {
    setCommandReply("oauthApprovalDecide", { kind: "completed", client_name: "ChatGPT", approved: true });
    await renderWith(ready());
    fireEvent.click(button("approve"));
    await flush();
    expect(commandMock("oauthApprovalDecide")).toHaveBeenCalledWith(REQUEST_ID, true);
    expect(screen.getByRole("status").textContent).toBe(t("cloud:oauth_approval.completed", { name: "ChatGPT" }));
    fireEvent.click(button("close"));
    expect(commandMock("oauthApprovalDismiss")).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("拒绝：提交 approve=false，说明它不会获得访问", async () => {
    setCommandReply("oauthApprovalDecide", { kind: "completed", client_name: "ChatGPT", approved: false });
    await renderWith(ready());
    fireEvent.click(button("deny"));
    await flush();
    expect(commandMock("oauthApprovalDecide")).toHaveBeenCalledWith(REQUEST_ID, false);
    expect(screen.getByRole("status").textContent).toBe(t("cloud:oauth_approval.denied", { name: "ChatGPT" }));
  });

  it("浏览器没打开：说明并可再试一次", async () => {
    setCommandReply("oauthApprovalDecide", { kind: "browser_failed", client_name: "ChatGPT", approved: true });
    setCommandReply("oauthApprovalReopen", { kind: "completed", client_name: "ChatGPT", approved: true });
    await renderWith(ready());
    fireEvent.click(button("approve"));
    await flush();
    expect(screen.getByRole("status").textContent).toBe(t("cloud:oauth_approval.browser_failed_approved"));
    fireEvent.click(button("reopen"));
    await flush();
    expect(commandMock("oauthApprovalReopen")).toHaveBeenCalledTimes(1);
    expect(screen.getByRole("status").textContent).toBe(t("cloud:oauth_approval.completed", { name: "ChatGPT" }));
  });

  it.each([
    ["not_signed_in", {}, "not_signed_in", "not_signed_in_next", "go_sign_in", "settings://account"],
    ["strict_local", {}, "strict_local", "strict_local_next", "go_privacy", "settings://privacy/privacy.strict_local"],
    ["credentials_full", {}, "credentials_full", "credentials_full_next", "go_account", "settings://account"],
    ["scope_unavailable", {}, "scope_unavailable", "scope_unavailable_next", "go_account", "settings://account"],
  ])("%s：原因 + 下一步 + 去处", async (kind, extra, reason, next, go, route) => {
    await renderWith({ kind, ...extra });
    expect(screen.getByRole("status").textContent).toBe(t(`cloud:oauth_approval.${reason}`));
    expect(screen.getByRole("dialog").textContent).toContain(t(`cloud:oauth_approval.${next}`));
    fireEvent.click(button(go));
    expect(commandMock("openWorkspaceRoute")).toHaveBeenCalledWith(route);
    expect(commandMock("oauthApprovalDismiss")).toHaveBeenCalledTimes(1);
  });

  it("别的服务器：说清请求来自哪台、登录的是哪台", async () => {
    await renderWith({ kind: "other_server", requested: "https://corp.example", current: "https://api.lunarca.app" });
    expect(screen.getByRole("status").textContent).toBe(
      t("cloud:oauth_approval.other_server", { requested: "https://corp.example", current: "https://api.lunarca.app" }),
    );
    expect(screen.getByRole("dialog").textContent).toContain(t("cloud:oauth_approval.other_server_next"));
  });

  it.each([
    ["expired", "expired", "reconnect_next"],
    ["decided", "decided", "decided_next"],
  ])("%s：回到那个应用重新连接", async (kind, reason, next) => {
    await renderWith({ kind });
    expect(screen.getByRole("status").textContent).toBe(t(`cloud:oauth_approval.${reason}`));
    expect(screen.getByRole("dialog").textContent).toContain(t(`cloud:oauth_approval.${next}`));
    expect(screen.getAllByRole("button")).toHaveLength(1);
  });

  it("其他失败：说出原因，可重试", async () => {
    await renderWith({ kind: "failed", error: { code: "rate_limited", retry_after_secs: null } });
    expect(screen.getByRole("status").textContent).toBe(t("cloud:error.rate_limited"));
    setCommandReply("oauthApprovalPending", ready());
    fireEvent.click(button("retry"));
    await flush();
    expect(button("approve")).toBeTruthy();
  });

  it("运行中送达：先显示正在获取，再换成同意内容；关掉之后迟到的结果不再弹回", async () => {
    await renderWith(null);
    let resolve: (value: unknown) => void = () => {};
    commandMock("oauthApprovalPending").mockImplementationOnce(
      () => new Promise((r) => { resolve = r; }),
    );
    act(() => emitEvent("oauthApprovalReceived", {}));
    expect(screen.getByRole("status").textContent).toBe(t("cloud:oauth_approval.loading"));
    await act(async () => resolve(ready()));
    expect(button("approve")).toBeTruthy();

    // 再来一条，取数途中按 Esc 关掉。
    commandMock("oauthApprovalPending").mockImplementationOnce(
      () => new Promise((r) => { resolve = r; }),
    );
    act(() => emitEvent("oauthApprovalReceived", {}));
    fireEvent.keyDown(document, { key: "Escape" });
    expect(commandMock("oauthApprovalDismiss")).toHaveBeenCalled();
    await act(async () => resolve(ready()));
    expect(screen.queryByRole("dialog")).toBeNull();
  });

  it("取数途中又送达一条：取完再取一次，显示后到的那条", async () => {
    await renderWith(null);
    let resolve: (value: unknown) => void = () => {};
    commandMock("oauthApprovalPending").mockImplementationOnce(
      () => new Promise((r) => { resolve = r; }),
    );
    setCommandReply("oauthApprovalPending", ready(null, { client_name: "Claude" }));
    act(() => emitEvent("oauthApprovalReceived", {}));
    act(() => emitEvent("oauthApprovalReceived", {}));
    await act(async () => resolve(ready()));
    await flush();
    expect(commandMock("oauthApprovalPending")).toHaveBeenCalledTimes(3);
    expect(screen.getByRole("dialog", { name: t("cloud:oauth_approval.title_named", { name: "Claude" }) })).toBeTruthy();
  });
});
