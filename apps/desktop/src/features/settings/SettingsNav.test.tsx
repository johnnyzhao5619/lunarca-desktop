/**
 * 设置导航渲染守护（ADR-037 / PRD-09 §5）：信息架构里有某一页，不等于侧栏真的渲染出了入口。
 * 断言贴着「用户看得见什么」：文案取自真资源包、每条都有图标、搜索时不留死入口。
 */

import { createElement } from "react";
import { describe, expect, it } from "vitest";

import { SettingsNav } from "./SettingsNav";
import { SETTINGS_PAGES } from "./settings-information-architecture";
import {
  ACCOUNT_ENTRY_LABEL,
  createSettingSpecFixture,
  createSettingsControllerFixture,
  renderWithSettingsHosts,
  translateForTest,
} from "./settings-test-fixture";

const nav = (overrides = {}) =>
  renderWithSettingsHosts(
    createElement(SettingsNav, { controller: createSettingsControllerFixture(overrides) }),
  );

describe("设置导航", () => {
  it("每一页都是一条带图标的入口，文案取 i18n key", () => {
    const buttons = nav().split("<button").slice(1);
    for (const page of SETTINGS_PAGES) {
      const label = translateForTest(`settings:group.${page}`);
      const button = buttons.find((chunk) => chunk.includes(`>${label}<`));
      expect(button, `${page} 没有入口`).toBeDefined();
      expect(button).toContain("<svg");
    }
  });

  it("搜索态按命中过滤：命中的页仍在，没命中的收起", () => {
    const html = nav({ specs: [createSettingSpecFixture()], query: "privacy.strict_local" });
    expect(html).toContain(translateForTest("settings:group.privacy").replace("&", "&amp;"));
    // 搜索态下留着与查询无关的页，用户会以为它也是搜出来的。
    expect(html).not.toContain(ACCOUNT_ENTRY_LABEL);
  });
});
