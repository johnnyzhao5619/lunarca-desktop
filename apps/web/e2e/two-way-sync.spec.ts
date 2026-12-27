/**
 * 网页 ⇄ 桌面双向同步（TDD-17 §8）：一头是真浏览器，另一头是真的桌面同步引擎加一份真实文件夹
 * （`web_e2e_seed desktop-sync`，编进去的就是应用里的引擎与适配器）。任何一边的新建、修改、改名、移动、删除
 * 都要完整到达另一边；两边同时改同一篇时谁的字都不丢。
 *
 * 用自己的账户，不与其他用例共用文件。桌面什么时候同步由用例决定，所以「谁先谁后」是确定的。
 */

import { mkdtempSync, readFileSync, rmSync, utimesSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { expect, test, type BrowserContext, type Page } from "@playwright/test";
import { ACCOUNTS } from "./global-setup";
import {
  accountMenu,
  cspViolations,
  DesktopFolder,
  editorText,
  giveFiles,
  mainPane,
  newNoteButton,
  noteAction,
  noteMenuButton,
  openVault,
  openWritingNote,
  signIn,
  switchMode,
  treeItem,
  typeAfter,
  typeAtEnd,
  waitSaved,
  watchCsp,
  zh,
} from "./helpers";

const ACCOUNT = 3;

test.describe("网页与桌面双向同步", () => {
  test.describe.configure({ mode: "serial" });
  let context: BrowserContext;
  let page: Page;
  let parent: string;
  let desktop: DesktopFolder;

  test.beforeAll(async ({ browser }) => {
    parent = mkdtempSync(join(tmpdir(), "lunarca-e2e-desktop-"));
    desktop = new DesktopFolder(ACCOUNT, join(parent, "库"));
    desktop.write("本机先有的.md", "# 本机先有的\n");
    desktop.sync();
    context = await browser.newContext({ locale: "zh-CN", extraHTTPHeaders: { "X-Forwarded-For": "198.51.100.90" } });
    await watchCsp(context);
    page = await context.newPage();
    await signIn(page, ACCOUNTS[ACCOUNT]);
    await openVault(page);
  });

  test.afterAll(async () => {
    await context.close();
    rmSync(parent, { recursive: true, force: true });
  });

  /** 打开这一篇，等编辑器里就是它。 */
  async function openNote(name: string, path: string): Promise<void> {
    await treeItem(page, name).click();
    await expect(mainPane(page).getByTestId("note-editor")).toHaveAttribute("data-note-path", path);
  }

  test("第一次同步：云端的全到文件夹，文件夹里先有的全到网页", async () => {
    expect(desktop.read("写作/保存.md")).toContain("第一段。");
    expect(desktop.read("附件/说明.pdf")).toContain("%PDF-1.4");
    expect(desktop.read("录音/会议.m4a")).not.toBeNull();
    await expect(treeItem(page, "本机先有的.md")).toBeVisible();
  });

  test("网页改 → 文件夹里逐字节相同；文件夹改 → 网页打开着的那篇自动换新", async () => {
    await openWritingNote(page, "保存");
    await typeAtEnd(page, mainPane(page), "\n网页写的 English ✓");
    await waitSaved(mainPane(page));
    desktop.sync();
    const written = await editorText(mainPane(page));
    expect(desktop.read("写作/保存.md")).toBe(written);

    desktop.write("写作/保存.md", `${written}\n桌面写的\n`);
    desktop.sync();
    await expect.poll(() => editorText(mainPane(page)), { timeout: 30_000 }).toBe(`${written}\n桌面写的\n`);
  });

  test("两边同时改不同段：两处都在，两边一致", async () => {
    await openWritingNote(page, "合并");
    desktop.write("写作/合并.md", "# 合并\n\n第一段。（桌面加的）\n\n第二段。\n\n第三段。\n");
    await typeAfter(page, mainPane(page), "第三段。", "（网页加的）");
    await waitSaved(mainPane(page));
    expect(desktop.sync()).toMatchObject({ merged: 1, conflict_copies: 0 });
    const merged = "# 合并\n\n第一段。（桌面加的）\n\n第二段。\n\n第三段。（网页加的）\n";
    expect(desktop.read("写作/合并.md")).toBe(merged);
    await expect.poll(() => editorText(mainPane(page)), { timeout: 30_000 }).toBe(merged);
  });

  test("两边同时改同一段：两份内容在两边都找得到，没有冲突标记", async () => {
    await openWritingNote(page, "冲突");
    desktop.write("写作/冲突.md", "# 冲突\n\n第一段。\n\n第二段。桌面的说法\n\n第三段。\n");
    await typeAfter(page, mainPane(page), "第二段。", "网页的说法");
    await waitSaved(mainPane(page));
    expect(desktop.sync()).toMatchObject({ conflict_copies: 1 });
    const names = desktop.list("写作").filter((name) => name.startsWith("冲突"));
    expect(names).toHaveLength(2);
    const texts = names.map((name) => desktop.read(`写作/${name}`) ?? "");
    expect(texts.some((text) => text.includes("网页的说法"))).toBe(true);
    expect(texts.some((text) => text.includes("桌面的说法"))).toBe(true);
    for (const text of texts) expect(text).not.toMatch(/<{7}|>{7}|={7}/);
    for (const name of names) {
      await openNote(name, `写作/${name}`);
      await expect.poll(() => editorText(mainPane(page)), { timeout: 30_000 }).toBe(desktop.read(`写作/${name}`));
    }
  });

  test("网页新建、上传、移动、删除 → 文件夹里跟着出现、换位置、消失", async () => {
    await openWritingNote(page, "上传");
    await mainPane(page).locator(".cm-content").click();
    await page.keyboard.press("ControlOrMeta+End");
    await giveFiles(page, "drop", [{ name: "数据表.txt", type: "text/plain", bytes: [...Buffer.from("从网页上传")] }]);
    await expect.poll(() => editorText(mainPane(page))).toContain("(../附件/数据表.txt)");
    await expect(mainPane(page).getByTestId("save-status")).toHaveText(zh.note.status.saved, { timeout: 30_000 });
    await newNoteButton(page).click();
    await expect(mainPane(page).getByTestId("note-editor")).toHaveAttribute("data-note-path", /未命名_/);
    await typeAtEnd(page, mainPane(page), "网页新建的");
    await waitSaved(mainPane(page));
    const created = (await mainPane(page).getByTestId("note-editor").getAttribute("data-note-path")) ?? "";

    await openWritingNote(page, "移动");
    await noteAction(page, zh.note.actions.move);
    const move = page.getByRole("dialog", { name: zh.note.move.title });
    await move.getByLabel(zh.note.move.label).selectOption("项目");
    await move.getByRole("button", { name: zh.note.move.confirm }).click();
    await expect(mainPane(page).getByTestId("note-editor")).toHaveAttribute("data-note-path", "项目/移动.md");

    await openWritingNote(page, "删除");
    await noteAction(page, zh.note.actions.delete);
    await expect(treeItem(page, "删除.md")).toHaveCount(0);

    expect(desktop.sync()).toMatchObject({ deleted_local: 1, held_deletions: 0 });
    expect(desktop.read("附件/数据表.txt")).toBe("从网页上传");
    expect(desktop.read(created)).toBe("网页新建的");
    expect(desktop.read("写作/移动.md")).toBeNull();
    expect(desktop.read("项目/移动.md")).toContain("# 移动");
    expect(desktop.read("写作/删除.md")).toBeNull();
  });

  test("文件夹里新建、改名、删除 → 网页的树跟着变，打开着的那篇换到新路径", async () => {
    await openWritingNote(page, "改名");
    desktop.write("写作/桌面新建.md", "# 桌面新建\n");
    desktop.move("写作/改名.md", "写作/桌面改过名.md");
    desktop.remove("写作/历史.md");
    desktop.sync();
    await expect(treeItem(page, "桌面新建.md")).toBeVisible({ timeout: 30_000 });
    await expect(treeItem(page, "历史.md")).toHaveCount(0);
    await expect(mainPane(page).getByTestId("note-editor")).toHaveAttribute("data-note-path", "写作/桌面改过名.md");
  });

  /** 从树里一行的菜单选一项。 */
  async function rowAction(name: string, action: string): Promise<void> {
    await treeItem(page, name).click({ button: "right" });
    await page.getByRole("menu").getByRole("menuitem", { name: action, exact: true }).click();
  }

  async function renameTo(name: string): Promise<void> {
    const dialog = page.getByRole("dialog", { name: zh.note.rename.title });
    await dialog.getByRole("textbox").fill(name);
    await dialog.getByRole("button", { name: zh.note.rename.confirm, exact: true }).click();
    await expect(dialog).toHaveCount(0);
  }

  test("网页改名被引用的笔记：两边的链接都跟着变，引用它的那篇正开着、刚打的字也在", async () => {
    desktop.write("链接/旧名.md", "# 旧名\n\n![[图.png]]\n");
    desktop.write("链接/图.png", "图");
    desktop.write("链接/引用.md", "见 [[旧名]]、[[旧名|别名]] 与 [这篇](旧名.md#标题)。\n");
    desktop.sync();
    await expect(treeItem(page, "链接")).toBeVisible({ timeout: 30_000 });
    await treeItem(page, "链接").click();
    await openNote("引用.md", "链接/引用.md");
    await typeAtEnd(page, mainPane(page), "没等保存就改名");
    await rowAction("旧名.md", zh.note.actions.rename);
    await renameTo("新名");
    const relinked = "见 [[新名]]、[[新名|别名]] 与 [这篇](新名.md#标题)。\n没等保存就改名";
    await expect.poll(() => editorText(mainPane(page)), { timeout: 30_000 }).toBe(relinked);
    await typeAtEnd(page, mainPane(page), "，改完接着写");
    await waitSaved(mainPane(page));
    expect(desktop.sync()).toMatchObject({ conflict_copies: 0 });
    expect(desktop.read("链接/旧名.md")).toBeNull();
    expect(desktop.read("链接/新名.md")).toContain("# 旧名");
    expect(desktop.read("链接/引用.md")).toBe(`${relinked}，改完接着写`);
  });

  test("在树里把笔记拖进另一个文件夹：位置变了，两边指向它的链接跟着改，打开引用它的那篇点链接仍到得了它", async () => {
    desktop.write("拖拽/被拖走.md", "# 被拖走\n");
    desktop.write("拖拽/指向它.md", "见 [去这篇](被拖走.md)\n");
    desktop.write("落点/占位.md", "# 占位\n");
    desktop.sync();
    await expect(treeItem(page, "落点")).toBeVisible({ timeout: 30_000 });
    await treeItem(page, "拖拽").click();
    await treeItem(page, "被拖走.md").dragTo(treeItem(page, "落点"));
    // 拖完它就不在原来的文件夹里了；展开落点能看到它。
    await expect(treeItem(page, "被拖走.md")).toHaveCount(0);
    await treeItem(page, "落点").click();
    await expect(treeItem(page, "被拖走.md")).toBeVisible();
    expect(desktop.sync()).toMatchObject({ conflict_copies: 0 });
    expect(desktop.read("拖拽/被拖走.md")).toBeNull();
    expect(desktop.read("落点/被拖走.md")).toContain("# 被拖走");
    expect(desktop.read("拖拽/指向它.md")).toBe("见 [去这篇](../落点/被拖走.md)\n");
    await openNote("指向它.md", "拖拽/指向它.md");
    await switchMode(page, "reading");
    await mainPane(page).getByRole("button", { name: "去这篇", exact: true }).click();
    await expect(mainPane(page).getByTestId("note-editor")).toHaveAttribute("data-note-path", "落点/被拖走.md");
    // 阅读模式是记住的：改回去，下一个用例接着用「链接/引用.md」。
    await switchMode(page, "live");
    await openNote("引用.md", "链接/引用.md");
  });

  test("网页把文件夹改名、搬走、复制一份、删除 → 文件夹里整棵跟着变，链接仍指得到", async () => {
    desktop.write("首页.md", "[去看](链接/新名.md) ![图](链接/图.png)\n");
    desktop.sync();
    await expect(treeItem(page, "首页.md")).toBeVisible({ timeout: 30_000 });
    await rowAction("链接", zh.note.actions.rename);
    await renameTo("资料");
    await rowAction("资料", zh.note.actions.move);
    const move = page.getByRole("dialog", { name: zh.note.move.title });
    await move.getByLabel(zh.note.move.label).selectOption("项目");
    await move.getByRole("button", { name: zh.note.move.confirm, exact: true }).click();
    await expect(move).toHaveCount(0);
    await expect(mainPane(page).getByTestId("note-editor")).toHaveAttribute("data-note-path", "项目/资料/引用.md");
    await rowAction("引用.md", zh.note.actions.duplicate);
    await expect(mainPane(page).getByTestId("note-editor")).toHaveAttribute("data-note-path", `项目/资料/引用 ${zh.note.duplicate.suffix}.md`);
    expect(desktop.sync()).toMatchObject({ conflict_copies: 0, held_deletions: 0 });
    expect(desktop.list("链接").filter((name) => !name.startsWith("."))).toEqual([]);
    expect(desktop.list("项目/资料").sort()).toEqual(["图.png", "引用 副本.md", "引用.md", "新名.md"].sort());
    expect(desktop.read("首页.md")).toBe("[去看](项目/资料/新名.md) ![图](项目/资料/图.png)\n");
    expect(desktop.read("项目/资料/引用 副本.md")).toBe(desktop.read("项目/资料/引用.md"));

    await rowAction("资料", zh.note.actions.delete);
    await expect(treeItem(page, "资料")).toHaveCount(0);
    desktop.sync();
    expect(desktop.list("项目/资料").filter((name) => !name.startsWith("."))).toEqual([]);
  });

  test("多选几篇一起移动、一起删除 → 文件夹里跟着变", async () => {
    for (const name of ["甲", "乙", "丙"]) desktop.write(`批量/${name}.md`, `# ${name}\n`);
    desktop.write("批量/目录.md", "[[甲]] [乙](乙.md)\n");
    desktop.sync();
    await treeItem(page, "批量").click({ timeout: 30_000 });
    await treeItem(page, "甲.md").click({ modifiers: ["ControlOrMeta"] });
    await treeItem(page, "乙.md").click({ modifiers: ["ControlOrMeta"] });
    const batch = page.getByRole("toolbar", { name: zh.nav.selected.replace("{{count}}", "2") });
    await batch.getByRole("button", { name: zh.note.actions.move, exact: true }).click();
    const move = page.getByRole("dialog", { name: zh.note.move.many.replace("{{count}}", "2") });
    await move.getByLabel(zh.note.move.label).selectOption("项目");
    await move.getByRole("button", { name: zh.note.move.confirm, exact: true }).click();
    await expect(move).toHaveCount(0);
    desktop.sync();
    expect(desktop.read("项目/甲.md")).toBe("# 甲\n");
    expect(desktop.read("批量/甲.md")).toBeNull();
    expect(desktop.read("批量/目录.md")).toBe("[[甲]] [乙](../项目/乙.md)\n");

    await treeItem(page, "丙.md").click({ modifiers: ["ControlOrMeta"] });
    await treeItem(page, "目录.md").click({ modifiers: ["Shift"] });
    await page.getByRole("toolbar").getByRole("button", { name: zh.note.actions.delete, exact: true }).click();
    await expect(treeItem(page, "批量")).toHaveCount(0);
    desktop.sync();
    expect(desktop.list("批量").filter((name) => !name.startsWith("."))).toEqual([]);
  });

  test("点链接到标题、点还没有的链接就新建、点标签列出笔记、双向链接与快速打开", async () => {
    const long = Array.from({ length: 80 }, (_, index) => `第 ${index} 行`).join("\n\n");
    desktop.write("导航/目标.md", `# 目标\n\n${long}\n\n## 结论\n\n到这里 #导航标签\n`);
    desktop.write("导航/起点.md", "看 [[目标#结论]]\n\n还有 [[还没写]]，例会见 [[周会]]\n\n#导航标签\n");
    desktop.write("导航/例会.md", "---\naliases: [周会]\n---\n议程\n");
    desktop.sync();
    await treeItem(page, "导航").click({ timeout: 30_000 });
    await openNote("起点.md", "导航/起点.md");
    const pane = mainPane(page);
    await pane.locator(".luna-wiki-link", { hasText: "目标#结论" }).click();
    await expect(pane.getByTestId("note-editor")).toHaveAttribute("data-note-path", "导航/目标.md");
    await expect(pane.getByText("到这里")).toBeInViewport();

    await noteMenuButton(page).click();
    await page.getByRole("menuitemcheckbox", { name: zh.note.actions.info, exact: true }).click();
    const info = page.getByTestId("note-info");
    await expect(info.getByTestId("note-outline").getByRole("button")).toHaveText(["目标", "结论"]);
    // 前面改名时已经建好了全文索引，这里直接就有。
    await info.getByTestId("note-backlinks").getByRole("button", { name: "起点.md" }).click({ timeout: 30_000 });
    await expect(pane.getByTestId("note-editor")).toHaveAttribute("data-note-path", "导航/起点.md");
    await expect(info.getByTestId("note-outgoing").getByRole("button")).toHaveText(["例会.md", "目标.md"]);

    await pane.locator(".cm-content").getByText("#导航标签").click();
    await expect(page.getByRole("tab", { name: zh.nav.tags, exact: true })).toHaveAttribute("aria-selected", "true");
    // 标签下的笔记：名字不带 .md，悬停提示是完整路径。
    const tagged = page.getByTestId("tag-notes").getByRole("button", { name: /^目标/u });
    await expect(tagged).toBeVisible();
    await expect(tagged).toHaveAttribute("title", /目标\.md$/u);
    await page.getByRole("tab", { name: zh.nav.tree, exact: true }).click();

    // 别名指得到的不新建空笔记。
    await pane.locator(".luna-wiki-link", { hasText: "周会" }).click();
    await expect(pane.getByTestId("note-editor")).toHaveAttribute("data-note-path", "导航/例会.md");
    await openNote("起点.md", "导航/起点.md");

    await pane.locator(".luna-wiki-link", { hasText: "还没写" }).click();
    await expect(pane.getByTestId("note-editor")).toHaveAttribute("data-note-path", "还没写.md");
    desktop.sync();
    expect(desktop.read("还没写.md")).toBe("");

    await page.keyboard.press("ControlOrMeta+o");
    const quick = page.getByRole("dialog", { name: zh.quickOpen.title });
    await quick.getByRole("combobox").fill("起点");
    await page.keyboard.press("Enter");
    await expect(quick).toHaveCount(0);
    await expect(pane.getByTestId("note-editor")).toHaveAttribute("data-note-path", "导航/起点.md");
  });

  test("录音能播放、笔记能下载与打印、明暗选了就记住", async () => {
    // 0.1 秒静音：8 kHz 单声道 8 位的 WAV。
    const samples = Buffer.alloc(800, 128);
    const head = Buffer.from("RIFF\0\0\0\0WAVEfmt \x10\0\0\0\x01\0\x01\0\x40\x1f\0\0\x40\x1f\0\0\x01\0\x08\0data\0\0\0\0", "latin1");
    head.writeUInt32LE(36 + samples.length, 4);
    head.writeUInt32LE(samples.length, 40);
    desktop.write("录音/静音.wav", Buffer.concat([head, samples]));
    // 刚写下的录音桌面会先等它写完（`is_settling`）：当作早就录好的。
    utimesSync(join(desktop.root, "录音/静音.wav"), new Date("2026-01-01"), new Date("2026-01-01"));
    desktop.sync();
    const row = treeItem(page, "静音.wav");
    await treeItem(page, "录音").click();
    await row.click({ timeout: 30_000 });
    await page.getByTestId("media-placeholder").getByRole("button", { name: zh.reader.play, exact: true }).click();
    const audio = page.locator("audio");
    await expect.poll(() => audio.evaluate((node: HTMLAudioElement) => node.duration)).toBeCloseTo(0.1, 1);

    await openNote("起点.md", "导航/起点.md");
    const pane = mainPane(page);
    const menu = noteMenuButton(page);
    await menu.click();
    const downloading = page.waitForEvent("download");
    await page.getByRole("menuitem", { name: zh.note.actions.download, exact: true }).click();
    const file = await downloading;
    expect(file.suggestedFilename()).toBe("起点.md");
    expect(readFileSync(await file.path(), "utf8")).toBe(desktop.read("导航/起点.md"));

    await page.evaluate(() => {
      window.print = () => {
        document.body.dataset.printed = document.querySelector(".luna-web-reader__note")?.textContent ?? "";
      };
    });
    await menu.click();
    await page.getByRole("menuitem", { name: zh.note.actions.print, exact: true }).click();
    await expect(page.locator("body")).toHaveAttribute("data-printed", /目标#结论/);
    await expect(pane.locator(".cm-content")).toBeVisible();
    await page.emulateMedia({ media: "print" });
    await expect(page.getByRole("navigation", { name: zh.nav.label })).toBeHidden();
    await page.emulateMedia({ media: null });

    await accountMenu(page, "account");
    await page.getByTestId("theme-setting").selectOption("dark");
    await expect(page.locator("html")).toHaveAttribute("data-theme", "dark");
    expect(await page.evaluate(() => window.localStorage.getItem("luna:web-theme"))).toBe("dark");
    expect(await cspViolations(page)).toEqual([]);
  });
});
