/** 空转写结果的通知与录音列表说同一句话，且不再提文稿已就绪、也不提整理。 */
import { expect, it } from "vitest";
import enNotifications from "../../i18n/locales/en-US/notifications.json";
import enWorkspace from "../../i18n/locales/en-US/workspace.json";
import zhNotifications from "../../i18n/locales/zh-CN/notifications.json";
import zhWorkspace from "../../i18n/locales/zh-CN/workspace.json";
import { t } from "../../i18n/i18n-test-fixture";

it("后端给的 no_speech 变体取到自己的标题、正文与按钮", () => {
  for (const part of ["title", "body", "action"]) {
    const key = `notifications:transcript_ready.${part}`;
    expect(t(key, { context: "no_speech" })).not.toBe(t(key));
  }
});

it("两种语言里，通知标题与列表上的说法一致", () => {
  expect(zhNotifications.transcript_ready.title_no_speech).toBe(zhWorkspace.archive.status.no_speech);
  expect(enNotifications.transcript_ready.title_no_speech).toBeTruthy();
  expect(enNotifications.transcript_ready.title_no_speech).toBe(enWorkspace.archive.status.no_speech);
});
