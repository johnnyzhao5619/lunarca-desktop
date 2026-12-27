/**
 * 网页版笔记 AI（PRD-21-060 / 061 / 062，TDD-17 §5.8）的端到端：订阅账户对选区跑一个动作、看着结果流出来、接受、
 * 再撤销；免费账户看到「订阅」标与说明、浏览器一次也没请求推理面；额度用完时说清是哪一种、什么时候恢复。
 *
 * 推理面（`/api/inference/v1/jobs`）、用量（`/api/v1/usage`）与「订阅」这一位（`compute.cloud_modes`）由
 * Playwright 在浏览器里接管：测试服务端的默认策略给了 `cloud_modes`、也没有接上游模型，订阅与否只能在这一位上造。
 * 登录、库、笔记、保存仍走真服务端。
 */

import { expect, test, type Browser, type BrowserContext, type Page, type Route } from "@playwright/test";
import { ACCOUNTS } from "./global-setup";
import { core, cspViolations, desktopPull, editorText, mainPane, openVault, openWritingNote, signIn, watchCsp, zh } from "./helpers";

const SHOTS = process.env.LUNARCA_E2E_SHOTS;
const JOBS = "**/api/inference/v1/jobs";
const ORIGINAL = "第二段。";
const REWRITTEN = "第二段，改写过。";

// 每个用例一个代理来源，不和别的用例共用 127.0.0.1 的会话桶。
let nextDevice = 40;

async function device(browser: Browser, subscribed: boolean): Promise<{ context: BrowserContext; page: Page }> {
  const context = await browser.newContext({
    locale: "zh-CN",
    extraHTTPHeaders: { "X-Forwarded-For": `198.51.100.${nextDevice++}` },
  });
  await watchCsp(context);
  const page = await context.newPage();
  // 真服务端的权益表照原样回，只把「网页可用 AI」这一位改成订阅 / 免费方案的值。
  await page.route("**/api/v1/entitlements", async (route) => {
    const response = await route.fetch();
    const body = (await response.json()) as { entitlements: Array<{ key: string; value: unknown }> };
    const entitlements = body.entitlements.filter((item) => item.key !== "compute.cloud_modes");
    entitlements.push({ key: "compute.cloud_modes", value: subscribed });
    await route.fulfill({ response, json: { ...body, entitlements } });
  });
  await signIn(page, ACCOUNTS[0]);
  await openVault(page);
  await openWritingNote(page, "AI");
  return { context, page };
}

async function selectSecondParagraph(page: Page): Promise<void> {
  await mainPane(page).locator(".cm-line", { hasText: ORIGINAL }).click();
  await page.keyboard.press("End");
  await page.keyboard.press("Shift+Home");
}

async function shot(page: Page, name: string): Promise<void> {
  if (SHOTS) await page.screenshot({ path: `${SHOTS}/${name}.png` });
}

function sse(frames: Array<[string, unknown]>): string {
  return frames.map(([event, data]) => `event: ${event}\ndata: ${JSON.stringify(data)}\n\n`).join("");
}

test("订阅账户：对选区改写，看到结果流出与执行模型，接受落地，撤销回到原样", async ({ browser }) => {
  const { context, page } = await device(browser, true);
  const bodies: Array<{ body: Record<string, unknown>; key: string | null }> = [];
  await page.route(JOBS, async (route: Route) => {
    bodies.push({ body: route.request().postDataJSON() as Record<string, unknown>, key: route.request().headers()["idempotency-key"] ?? null });
    await route.fulfill({
      status: 200,
      headers: { "content-type": "text/event-stream" },
      body: sse([
        ["accepted", { job_id: "job-1", executed_by: { upstream_id: "u1", upstream_name: "测试上游", kind: "openai", model: "test-model-1" } }],
        ["delta", { text: "第二段，" }],
        ["thinking", { text: "不该出现" }],
        ["delta", { text: "改写过。" }],
        ["done", { terminal: "succeeded", usage: {} }],
      ]),
    });
  });
  const pane = mainPane(page);
  await expect(pane.getByTestId("ai-open")).not.toContainText(zh.ai.badge);
  await selectSecondParagraph(page);
  await pane.getByTestId("ai-open").click();
  const panel = pane.getByTestId("ai-panel");
  await expect(panel).toHaveAttribute("data-scope", "selection");
  await expect(panel).toContainText(core.floating.scope.selection);
  await shot(page, "note-ai-composer");
  await panel.getByRole("option", { name: core.floating.action.optimize }).click();
  await expect(panel).toContainText(REWRITTEN);
  await expect(panel).toContainText("test-model-1");
  await expect(panel).not.toContainText("不该出现");
  await shot(page, "note-ai-result");
  expect(bodies).toHaveLength(1);
  expect(bodies[0].key).toBeTruthy();
  expect(JSON.stringify(bodies[0].body)).toContain(ORIGINAL);

  await panel.getByRole("button", { name: core.floating.action.replace }).click();
  await expect(panel).toHaveCount(0);
  await expect.poll(() => editorText(pane)).toContain(REWRITTEN);
  expect(await editorText(pane)).not.toContain(`\n${ORIGINAL}\n`);
  await expect.poll(() => desktopPull(0, "写作/AI.md").bytes?.toString() ?? "", { timeout: 30_000 }).toContain(REWRITTEN);
  await shot(page, "note-ai-landed");
  await page.getByRole("button", { name: core.floating.landed.undo }).click();
  await expect.poll(() => editorText(pane)).toContain(`\n${ORIGINAL}\n`);
  expect(await editorText(pane)).not.toContain(REWRITTEN);
  // 落地与撤销都是普通编辑：各自存回云端，桌面那条路拉回来先是改写版、再是原样（后面的用例接着用这一篇）。
  await expect.poll(() => desktopPull(0, "写作/AI.md").bytes?.toString() ?? "", { timeout: 30_000 }).toContain(`\n${ORIGINAL}\n`);
  expect(await cspViolations(page)).toEqual([]);
  await context.close();
});

test("翻译 ▸ 目标语言：不点名时中文界面的中文译成英文（不原样返回）；点名日文就译成日文", async ({ browser }) => {
  const { context, page } = await device(browser, true);
  const systems: string[] = [];
  await page.route(JOBS, async (route: Route) => {
    const body = route.request().postDataJSON() as { messages: Array<{ content: string }> };
    systems.push(body.messages[0].content);
    await route.fulfill({
      status: 200,
      headers: { "content-type": "text/event-stream" },
      body: sse([
        ["accepted", { job_id: "job-t", executed_by: { upstream_id: "u1", upstream_name: "测试上游", kind: "openai", model: "test-model-1" } }],
        ["delta", { text: "Second paragraph." }],
        ["done", { terminal: "succeeded", usage: {} }],
      ]),
    });
  });
  const pane = mainPane(page);
  await selectSecondParagraph(page);
  await pane.getByTestId("ai-open").click();
  const panel = pane.getByTestId("ai-panel");
  await panel.getByRole("option", { name: core.floating.action.translate }).click();
  await panel.getByRole("option", { name: zh.ai.translateAuto }).click();
  await expect(panel).toContainText("Second paragraph.");
  await panel.getByRole("button", { name: core.floating.action.reject }).click();
  await panel.getByRole("option", { name: core.floating.action.translate }).click();
  await panel.getByRole("option", { name: core.lang.ja }).click();
  await expect(panel).toContainText("Second paragraph.");
  expect(systems).toHaveLength(2);
  expect(systems[0]).toContain("into English");
  expect(systems[1]).toContain("into Japanese");
  expect(await editorText(pane)).toContain(`\n${ORIGINAL}\n`);
  expect(await cspViolations(page)).toEqual([]);
  await context.close();
});

test("免费账户：入口带「订阅」标，打开只说明需要订阅，一次也不请求推理面", async ({ browser }) => {
  const { context, page } = await device(browser, false);
  const inference: string[] = [];
  page.on("request", (request) => {
    if (request.url().includes("/api/inference/")) inference.push(request.url());
  });
  const pane = mainPane(page);
  const open = pane.getByTestId("ai-open");
  await expect(open).toContainText(zh.ai.badge);
  await selectSecondParagraph(page);
  await open.click();
  const plan = pane.getByTestId("ai-subscription");
  await expect(plan).toContainText(zh.ai.subscription.title);
  await expect(plan).toContainText(zh.ai.subscription.body);
  await expect(pane.getByRole("option", { name: core.floating.action.optimize })).toHaveCount(0);
  await shot(page, "note-ai-free");
  // Mod-J 同样只开说明；关掉再开也不发请求。
  await page.keyboard.press("Escape");
  await expect(pane.getByTestId("ai-panel")).toHaveCount(0);
  await pane.locator(".cm-content").click();
  await page.keyboard.press("ControlOrMeta+j");
  await expect(plan).toBeVisible();
  expect(inference).toEqual([]);
  expect(await cspViolations(page)).toEqual([]);
  await context.close();
});

test("额度用完：说清是文本 AI 额度、什么时候恢复、可以升级", async ({ browser }) => {
  const { context, page } = await device(browser, true);
  const resetsAt = "2027-06-15T12:00:00Z";
  await page.route(JOBS, (route) =>
    route.fulfill({ status: 402, json: { error: "quota_exhausted", dimension: "text_tokens" } }),
  );
  await page.route("**/api/v1/usage", (route) =>
    route.fulfill({
      json: {
        ledgers: [],
        spend_cap: null,
        inference: [
          { group: "text", state: "exhausted", reason: "quota", resets_at: resetsAt },
          { group: "transcription", state: "available" },
        ],
      },
    }),
  );
  const pane = mainPane(page);
  await selectSecondParagraph(page);
  await pane.getByTestId("ai-open").click();
  const panel = pane.getByTestId("ai-panel");
  await panel.getByRole("option", { name: core.floating.action.optimize }).click();
  // 恢复时间按界面语言写（与页面同一个 Intl 格式），这里只核对年份与前后两句。
  const [before, after] = (zh.ai.failure.quota_exhausted as string).split("{{reset}}");
  await expect(panel).toContainText(before);
  await expect(panel).toContainText(after);
  await expect(panel).toContainText("2027");
  await shot(page, "note-ai-quota");
  expect(await editorText(pane)).toContain(`\n${ORIGINAL}\n`);
  expect(await cspViolations(page)).toEqual([]);
  await context.close();
});
