import { expect, test } from "@playwright/test";
import { ACCOUNTS } from "./global-setup";
import { editorText, mainPane, newNoteButton, openVault, signIn, treeRows, zh } from "./helpers";

test("新建笔记后光标就在正文里：直接打字、不多出笔记；连点两下只建一篇", async ({ page }) => {
  await signIn(page, ACCOUNTS[0]);
  await openVault(page);
  const note = mainPane(page);
  const before = await treeRows(page).count();

  await newNoteButton(page).click();
  await expect(note.getByTestId("note-editor")).toHaveAttribute("data-note-path", /未命名_/);
  await expect(note.locator(".cm-editor.cm-focused")).toBeVisible();
  await page.keyboard.type("# 直接打字\n第一句。");
  await expect.poll(() => editorText(note)).toContain("第一句。");
  await expect(note.getByTestId("save-status")).toHaveText(zh.note.status.saved, { timeout: 30_000 });
  await expect(treeRows(page)).toHaveCount(before + 1);

  await newNoteButton(page).dblclick();
  await expect(note.getByTestId("note-editor")).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await expect(note.locator(".cm-editor.cm-focused")).toBeVisible();
  await expect(treeRows(page)).toHaveCount(before + 2);
});

test("快速打开搜不到：第一行「新建「…」」，回车就建、正文首行是查询词、光标在正文里", async ({ page }) => {
  await signIn(page, ACCOUNTS[0]);
  await openVault(page);
  const note = mainPane(page);
  await page.keyboard.press("Control+o");
  const dialog = page.getByRole("dialog", { name: zh.quickOpen.title });
  await dialog.getByRole("combobox").fill("U9 凭空起的名字");
  const create = dialog.getByTestId("quick-create");
  await expect(create).toHaveText(zh.quickOpen.create.replace("{{name}}", "U9 凭空起的名字"));
  await expect(dialog.locator(".luna-web-quick__keys")).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect(note.getByTestId("note-editor")).toHaveAttribute("data-note-path", /U9-凭空起的名字\.md$/);
  await expect(note.locator(".cm-editor.cm-focused")).toBeVisible();
  await page.keyboard.type("接着写");
  await expect.poll(() => editorText(note)).toMatch(/^# U9 凭空起的名字\n+接着写/);
});
