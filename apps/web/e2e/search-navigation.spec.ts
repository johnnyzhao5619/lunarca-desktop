import { expect, test } from "@playwright/test";
import { ACCOUNTS } from "./global-setup";
import { mainPane, openVault, signIn, treeItem, waitSaved, zh } from "./helpers";

test("同名长笔记：从第二个片段进入对应文件和行，返回后保留查询与焦点", async ({ page }) => {
  await signIn(page, ACCOUNTS[0]);
  await openVault(page);
  const note = mainPane(page);
  const editor = note.getByTestId("note-editor");
  const body = Array.from({ length: 180 }, (_, i) => `第 ${i + 1} 行内容`);
  body[9] = "行定位样本 · 起点";
  body[169] = "行定位样本 · 终点";
  for (const folder of ["写作", "项目"]) {
    await treeItem(page, folder).click();
    await page.getByRole("button", { name: zh.nav.newNote }).click();
    await expect(editor).toHaveAttribute("data-note-path", new RegExp(`^${folder}/未命名_`));
    await note.locator(".cm-content").click();
    await page.keyboard.insertText(body.join("\n"));
    await waitSaved(note);
    await note.getByRole("button", { name: zh.note.actions.rename, exact: true }).click();
    const rename = page.getByRole("dialog", { name: zh.note.rename.title });
    await rename.getByLabel(zh.note.rename.label).fill("同名长笔记");
    await rename.getByRole("button", { name: zh.note.rename.confirm }).click();
    await expect(editor).toHaveAttribute("data-note-path", `${folder}/同名长笔记.md`);
  }
  await page.setViewportSize({ width: 390, height: 844 });
  const back = page.getByRole("button", { name: zh.reader.back });
  await back.click();
  await page.getByRole("button", { name: zh.search.fulltext }).click();
  await page.getByRole("button", { name: zh.fulltext.start }).click();
  const query = page.getByPlaceholder(zh.search.fulltextPlaceholder);
  await query.fill("行定位样本");
  const hits = page.getByTestId("fulltext-results");
  await expect(hits.getByRole("button")).toHaveCount(4);
  for (const folder of ["写作", "项目"]) {
    const hit = hits.getByRole("button", { name: new RegExp(`${folder}/同名长笔记.*终点`) });
    await hit.press("Enter");
    await expect(editor).toHaveAttribute("data-note-path", `${folder}/同名长笔记.md`);
    const active = note.locator(".cm-activeLine");
    await expect(active).toHaveText(body[169]);
    await expect(active).toBeInViewport();
    await back.click();
    await expect(query).toHaveValue("行定位样本");
    await expect(hit).toBeFocused();
  }
  await page.getByRole("banner").getByRole("button", { name: zh.header.account }).click();
  await page.getByTestId("account-page").getByRole("button", { name: zh.account.signOut, exact: true }).click();
  await expect(page.getByRole("button", { name: zh.signin.submit })).toBeVisible();
});
