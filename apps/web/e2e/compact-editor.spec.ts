import { expect, test, type Locator } from "@playwright/test";
import { readFileSync } from "node:fs";
import { ACCOUNTS } from "./global-setup";
import { accountMenu, mainPane, openVault, treeItem, zh } from "./helpers";

const en = JSON.parse(readFileSync(new URL("../src/i18n/locales/en-US/web.json", import.meta.url), "utf8"));

async function expectWithinViewport(controls: Locator, width: number) {
  for (const control of await controls.all()) {
    const bounds = await control.boundingBox();
    expect(bounds).not.toBeNull();
    expect(bounds!.x).toBeGreaterThanOrEqual(0);
    expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(width + 1);
  }
}

for (const [locale, copy] of [["en-US", en], ["zh-CN", zh]] as const) {
  test(`窄屏编辑器 ${locale}：页头、文件菜单与读写切换`, async ({ page }) => {
    await page.goto("/");
    await page.getByRole("combobox").selectOption(locale);
    for (const [text, href] of [[copy.footer.terms, copy.footer.termsUrl], [copy.footer.privacy, copy.footer.privacyUrl]]) {
      const link = page.getByRole("link", { name: text, exact: true });
      await expect(link).toBeVisible();
      await expect(link).toHaveAttribute("href", href);
      await expect(link).toHaveAttribute("target", "_blank");
    }
    await page.getByLabel(copy.signin.email, { exact: true }).fill(ACCOUNTS[1].email);
    await page.getByLabel(copy.signin.password, { exact: true }).fill(ACCOUNTS[1].password);
    await page.getByRole("button", { name: copy.signin.submit, exact: true }).click();
    await openVault(page);
    await treeItem(page, "欢迎.md").click();
    const note = mainPane(page);
    await expect(note.getByTestId("save-status")).toHaveText(copy.note.status.saved);
    const banner = page.getByRole("banner");
    const fileMenu = note.getByRole("button", { name: copy.note.actions.menu, exact: true });
    const sidebar = page.getByRole("navigation", { name: copy.nav.label });
    const vaultSwitcher = sidebar.getByRole("button", { name: new RegExp(copy.vaults.switch, "u") });
    // 仅替换显示文本，模拟长库名，覆盖静态种子无法建出的布局：库名在侧栏顶上省略号截断，不撑宽侧栏。
    await vaultSwitcher.locator(".luna-web-vault-switcher__name").evaluate((name) => { name.textContent = "长期项目 Long research vault ".repeat(10); });
    const sidebarBox = (await sidebar.boundingBox())!;
    await expectWithinViewport(vaultSwitcher, sidebarBox.x + sidebarBox.width);
    await expectWithinViewport(banner.getByRole("button"), 1280);
    for (const width of [320, 390, 768]) {
      await page.setViewportSize({ width, height: 844 });
      // 文件菜单宽窄屏都有：等窄屏那颗「阅读」出来，页头才是窄屏的样子。
      await expect(note.getByRole("button", { name: copy.note.mode.read, exact: true })).toBeVisible();
      await expect(fileMenu).toBeVisible();
      await expectWithinViewport(banner.getByRole("button"), width);
      await expectWithinViewport(note.locator("header").getByRole("button"), width);
      await fileMenu.press("Enter");
      const source = page.getByRole("menuitem", { name: copy.note.mode.source, exact: true });
      await expect(source).toBeFocused();
      await expectWithinViewport(page.getByRole("menuitem"), width);
      await source.press("Escape");
      await expect(fileMenu).toBeFocused();
    }
    await fileMenu.press("Enter");
    await page.getByRole("menuitem", { name: copy.note.mode.source }).press("Enter");
    await expect(note.locator(".cm-content")).toBeFocused();
    await fileMenu.press("Enter");
    await expect(page.getByRole("menuitem", { name: copy.note.mode.live })).toBeFocused();
    await page.keyboard.press("ArrowDown");
    await expect(page.getByRole("menuitem", { name: copy.history.open })).toBeFocused();
    await page.keyboard.press("Enter");
    await page.getByTestId("history-panel").getByRole("button", { name: copy.history.back }).click();
    await note.getByRole("button", { name: copy.note.mode.read, exact: true }).click();
    await expect(note.getByRole("article")).toBeVisible();
    await note.getByRole("button", { name: copy.note.mode.edit, exact: true }).click();
    await expect(note.locator(".cm-content")).toBeFocused();
    await fileMenu.press("Enter");
    await expect(page.getByRole("menuitem", { name: copy.note.mode.live })).toBeFocused();
    await page.keyboard.press("Escape");
    await accountMenu(page, "account", copy);
    await page.getByTestId("account-page").getByRole("button", { name: copy.account.signOut, exact: true }).click();
    await expect(page.getByRole("button", { name: copy.signin.submit, exact: true })).toBeVisible();
  });
}
