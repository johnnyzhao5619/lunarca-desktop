import { expect, test } from "@playwright/test";
import { readFileSync } from "node:fs";
import { ACCOUNTS } from "./global-setup";
import { accountMenu, mainPane, editTitle, newNoteButton, noteAction, openVault, zh } from "./helpers";

const en: typeof zh = JSON.parse(readFileSync(new URL("../src/i18n/locales/en-US/web.json", import.meta.url), "utf8"));

for (const [locale, copy, destination] of [["en-US", en, "附件"], ["zh-CN", zh, "写作"]] as const) {
  test(`大标题改名与弹窗移动 ${locale}：原地纠错，保留输入和目的地`, async ({ page }, info) => {
    await page.goto("/");
    await page.getByRole("combobox").selectOption(locale);
    await page.getByLabel(copy.signin.email, { exact: true }).fill(ACCOUNTS[1].email);
    await page.getByLabel(copy.signin.password, { exact: true }).fill(ACCOUNTS[1].password);
    await page.getByRole("button", { name: copy.signin.submit, exact: true }).click();
    await openVault(page);
    await newNoteButton(page, copy).click();
    const pane = mainPane(page);
    const name = await editTitle(page, copy);
    await expect(name).toBeFocused();
    const dialog = page.getByRole("dialog");
    for (const [input, problem] of [["a/b", copy.error.invalid_name_separator], ["欢迎", copy.error.path_taken]]) {
      await name.fill(input);
      await name.press("Enter");
      await expect(pane.getByRole("alert")).toHaveText(problem);
      await expect(name).toHaveValue(input);
      await expect(name).toBeFocused();
    }
    await name.fill("计划");
    await name.press("Enter");
    await expect(pane.getByTestId("note-editor")).toHaveAttribute("data-note-path", "计划.md");
    await expect(pane.getByRole("heading", { level: 1 })).toHaveText("计划");
    await expect(pane.locator(".cm-content")).toBeFocused();
    await noteAction(page, copy.note.actions.move, copy);
    await expect(dialog).toContainText(copy.note.currentPath.replace("{{path}}", "计划.md"));
    const select = dialog.getByRole("combobox");
    await select.selectOption("项目");
    await dialog.getByRole("button", { name: copy.note.move.confirm, exact: true }).click();
    await expect(dialog.getByRole("alert")).toHaveText(copy.note.move.occupied);
    await expect(select).toHaveValue("项目");
    await expect(select).toBeFocused();
    const screenshot = info.outputPath("move-collision.png");
    await page.screenshot({ path: screenshot });
    await select.selectOption(destination);
    await dialog.getByRole("button", { name: copy.note.move.confirm, exact: true }).click();
    await expect(pane.getByTestId("note-editor")).toHaveAttribute("data-note-path", `${destination}/计划.md`);
    await accountMenu(page, "signOut", copy);
    await expect(page.getByRole("button", { name: copy.signin.submit, exact: true })).toBeVisible();
  });
}
