/**
 * 账户这一条（TDD-17 §4）：忘记口令凭验证码重设、登录状态下改口令、看容量、删除账户。走真实服务端与真实
 * OPAQUE，全程 CSP 违规为零。
 */

import { expect, test } from "@playwright/test";
import { ACCOUNTS } from "./global-setup";
import { accountButton, accountMenu, cspViolations, operatorResetCode, signIn, submitPassword, watchCsp, zh } from "./helpers";

const index = ACCOUNTS.findIndex((item) => item.email === "account@example.com");
const account = ACCOUNTS[index];

// 单独的来源地址：口令握手按 IP 限流，不与种子和别的用例共一个桶。
test.use({ extraHTTPHeaders: { "X-Forwarded-For": "198.51.100.91" } });

test("忘记口令 → 凭验证码重设 → 改口令 → 删除账户", async ({ context, page }) => {
  await watchCsp(context);
  const reset = "reset passphrase 6";
  const changed = "changed passphrase 7";
  const signedIn = accountButton(page);

  // 重设：码错留在原处说清楚，对了直接进入。
  await page.goto("/");
  await page.getByLabel(zh.signin.email).fill(account.email);
  await page.getByRole("button", { name: zh.signin.forgot }).click();
  await expect(page.getByLabel(zh.signin.email)).toHaveValue(account.email);
  await page.getByRole("button", { name: zh.signup.sendCode }).click();
  await page.getByLabel(zh.signup.code, { exact: true }).fill("ABCDE-ABCDE");
  await page.getByRole("button", { name: zh.signup.verify }).click();
  await expect(page.getByTestId("signup-error")).toHaveText(zh.signup.badCode);
  await page.getByLabel(zh.signup.code, { exact: true }).fill(operatorResetCode(index));
  await page.getByRole("button", { name: zh.signup.verify }).click();
  await page.getByLabel(zh.reset.password, { exact: true }).fill(reset);
  await page.getByRole("button", { name: zh.reset.submit }).click();
  await expect(signedIn).toBeVisible();

  // 改口令：现口令不对不放行；改完这个浏览器还登录着。
  await accountMenu(page, "account");
  await expect(page.getByTestId("account-plan")).toContainText(zh.account.plan.storage);
  await page.getByRole("button", { name: zh.account.password.change }).click();
  const dialog = page.getByRole("alertdialog");
  await dialog.getByLabel(zh.account.password.current).fill("not the password");
  await dialog.getByLabel(zh.account.password.next).fill(changed);
  await dialog.getByRole("button", { name: zh.account.password.change }).click();
  await expect(dialog.getByRole("alert")).toHaveText(zh.account.password.wrong);
  await dialog.getByLabel(zh.account.password.current).fill(reset);
  await dialog.getByRole("button", { name: zh.account.password.change }).click();
  await expect(page.getByText(zh.account.password.changed)).toBeVisible();

  await accountMenu(page, "signOut");
  await signIn(page, { ...account, password: changed } as unknown as typeof account);

  // 删除：先列后果，口令不对什么都不删；删完登不进去。
  await accountMenu(page, "account");
  const remove = page.getByRole("button", { name: zh.account.delete.button });
  await remove.click();
  await expect(page.getByTestId("deletion-consequences")).toContainText(zh.account.delete.local);
  await dialog.getByLabel(zh.account.password.current).fill("not the password");
  await dialog.getByRole("button", { name: zh.account.delete.confirm }).click();
  await expect(page.getByText(zh.account.password.wrong)).toBeVisible();
  await remove.click();
  await dialog.getByLabel(zh.account.password.current).fill(changed);
  await dialog.getByRole("button", { name: zh.account.delete.confirm }).click();
  await expect(page.getByRole("heading", { name: zh.signin.title })).toBeVisible();
  await submitPassword(
    page,
    async () => {
      await page.getByLabel(zh.signin.email).fill(account.email);
      await page.getByLabel(zh.signin.password, { exact: true }).fill(changed);
      await page.getByRole("button", { name: zh.signin.submit }).click();
    },
    page.getByTestId("signin-error").filter({ hasText: zh.error.invalid_credentials }),
  );
  expect(await cspViolations(page)).toEqual([]);
});
