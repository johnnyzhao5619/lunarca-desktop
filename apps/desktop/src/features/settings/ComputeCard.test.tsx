/**
 * 「AI 在哪跑」卡片守护。
 *
 * **拦的是三类静默失败**：
 *
 * 1. 严格本地下渲染出「录音转写也交给服务端」勾选框。它此刻恒为假（Rust 侧 `location`
 *    为 `strict_local` 时 `transcription_on_server` 必为 false），于是界面呈现的是一个
 *    勾不动、也解释不了为什么勾不动的开关——用户读到的是"软件坏了"。
 * 2. 落点新增一种而文案没跟上：`LOCATION_COPY` 的穷尽性由 tsc 保证，**键在不在资源包里**
 *    只有这里能验。缺 key 时 i18next 回落成裸 key，界面上是一行 `compute_card.xxx`。
 * 3. 落在本机却缺模型时不给警示：用户点下去才发现用不了，而这里是唯一的预告位。
 */

import { createElement } from "react";
import { describe, expect, it } from "vitest";

import en from "../../i18n/locales/en-US/settings.json";
import zh from "../../i18n/locales/zh-CN/settings.json";
import {
  ComputeCardView,
  LOCAL_ONLY_COPY,
  SETUP_INCOMPLETE_COPY,
  LOCATION_COPY,
  runsOnServer,
} from "./ComputeCard";
import { TRANSCRIPTION_CONSENT_KEY } from "./TranscriptionConsentRow";
import {
  createSettingSpecFixture,
  renderWithSettingsHosts,
  translateForTest,
} from "./settings-test-fixture";
import type {
  ComputeLocation,
  ComputeRouteDto,
  ComputeStatusDto,
  LocalCandidateDto,
} from "../../ipc/bindings";

/** 造一条路由行：在哪跑、为什么由 Rust 逐条下发（ADR-059 ④）。 */
function route(
  capability: string,
  location: ComputeRouteDto["location"],
  reason: ComputeRouteDto["reason"],
): ComputeRouteDto {
  return { capability, location, reason };
}

function localCandidate(
  capability: LocalCandidateDto["capability"],
  overrides: Partial<LocalCandidateDto> = {},
): LocalCandidateDto {
  return {
    capability,
    model_name: capability === "transcription" ? "Whisper Small" : "Qwen3 0.6B",
    readiness: "ready",
    ...overrides,
  };
}

function status(overrides: Partial<ComputeStatusDto> = {}): ComputeStatusDto {
  return {
    location: "on_device",
    routes: [
      route("chat", "device", "device_policy"),
      route("embedding", "device", "device_policy"),
      route("transcription", "device", "device_policy"),
    ],
    local_candidates: [
      localCandidate("chat"),
      localCandidate("embedding", { model_name: null, readiness: "not_applicable" }),
      localCandidate("transcription"),
    ],
    chat_route_kind: "on_device",
    transcription_server_blocker: null,
    transcription_offer: false,
    mode: "auto",
    cloud_modes: "available",
    exhausted: [],
    server_setup_incomplete: false,
    ...overrides,
  };
}

/**
 * 转写同意那一键的注册表声明。
 *
 * 走仓库既有的 spec 夹具工厂，只覆盖这一项与别处不同的几个字段——手搓一份带
 * `as unknown` 的等于第二个事实源。控件形态刻意用注册表说的 `toggle`（ADR-122 ⑤）：
 * 夹具里写死别的 kind，就是在测一件注册表没说过的事。
 */
const CONSENT_SPEC = createSettingSpecFixture({
  key: TRANSCRIPTION_CONSENT_KEY,
  page: "ai",
  section: "compute",
  surface: { kind: "panel", route: "settings://ai/provider.remote_asr_enabled" },
  current_value: { kind: "bool", value: true },
  i18n_key: "settings:provider.remote_asr_enabled",
  desc_i18n_key: "settings:provider.remote_asr_enabled_desc",
});

/**
 * 服务端形态的完整夹具：落点在服务端时三条路由**也**在服务端。
 *
 * 只改 `location` 而留着 `device` 路由的夹具描述的是「全部显式钉在本机」，
 * 而本机备用只对「这条能力在服务端跑」才有意义——两者混用会让用例测到一件
 * 线上不成立的组合。
 */
function serverStatus(overrides: Partial<ComputeStatusDto> = {}): ComputeStatusDto {
  return status({
    location: "official_cloud",
    routes: [
      route("chat", "server", "server_default"),
      route("embedding", "server", "server_default"),
      route("transcription", "server", "server_default"),
    ],
    ...overrides,
  });
}

/**
 * 运行方式那一行的注册表声明。
 *
 * 它与同意项**必须是两份**：`specOf` 此前对任何 key 都回同一个 spec，于是卡上那两行
 * 渲染出同一个标签与同一句说明——「这两行说的是不是同一件事」这类断言在那种夹具下
 * 一概失效（写本轮的负向断言时当场撞上）。
 */
const MODE_SPEC = createSettingSpecFixture({
  key: "ai.compute_mode",
  page: "ai",
  section: "compute",
  surface: { kind: "panel", route: "settings://ai/ai.compute_mode" },
  current_value: { kind: "str", value: "auto" },
  default_value: { kind: "str", value: "auto" },
  i18n_key: "settings:ai.compute_mode",
  desc_i18n_key: "settings:ai.compute_mode_desc",
  control: { kind: "select", options: ["local", "auto", "cloud", "custom"], style: "segmented" },
});

const customSpec = (group: string) =>
  createSettingSpecFixture({
    key: `ai.compute_custom_${group}`,
    page: "ai",
    section: "compute",
    surface: { kind: "panel", route: `settings://ai/ai.compute_custom_${group}` },
    current_value: { kind: "str", value: "auto" },
    i18n_key: `settings:ai.compute_custom_${group}`,
    desc_i18n_key: `settings:ai.compute_custom_${group}_desc`,
    control: { kind: "select", options: ["local", "auto", "cloud"], style: "segmented" },
  });

const SPECS = new Map(
  [CONSENT_SPEC, MODE_SPEC, ...["quick", "organize", "interactive"].map(customSpec)].map((spec) => [
    spec.key,
    spec,
  ]),
);

function render(dto: ComputeStatusDto, serverName: string | null = null): string {
  return renderWithSettingsHosts(
    createElement(ComputeCardView, {
      status: dto,
      setValue: async (_key, value) => value,
      specOf: (key) => SPECS.get(key),
      serverName,
    }),
  );
}

/**
 * 「这段文案真的在屏幕上」——**并且它真的是一段文案**。
 *
 * 裸 `toContain(translateForTest(key))` 有一个静默失效档：key 被删掉时 i18next 回落成
 * key 本身，而界面渲染的也是同一个回落串，于是断言照样绿、用户看到的是一行裸 key。
 * 本轮就撞上了——`compute_card.transcription_consent` 删掉之后，那条断言靠
 * `…_consent_hint` 这个回落串的前缀继续通过。故先证明它译得出来，再证明它在屏幕上。
 */
function expectRealCopy(html: string, key: string): void {
  const text = translateForTest(key);
  expect(text, `${key} 在资源包里不存在——断言比对的是回落的裸 key`).not.toContain(key.split(":")[1]);
  expect(html, `屏幕上没有 ${key}`).toContain(text);
}

/** 资源包里按点号路径取值；缺任何一段即视为缺 key。 */
function lookup(bundle: unknown, path: string): unknown {
  return path.split(".").reduce<unknown>((node, part) => {
    if (node === null || typeof node !== "object") return undefined;
    return (node as Record<string, unknown>)[part];
  }, bundle);
}

describe("算力落点卡片", () => {
  it("全本机时卡头说在这台电脑上运行，不再把每种能力列一遍", () => {
    const html = render(status({ location: "on_device" }));
    expectRealCopy(html, "settings:compute_card.on_device");
    expect(html).not.toContain("luna-compute-card__summary");
  });

  it("每种落点的标题与说明在中英资源包里都存在", () => {
    for (const [location, copy] of [
      ...Object.entries(LOCATION_COPY),
      ["local_only", LOCAL_ONLY_COPY] as const,
      ["setup_incomplete", SETUP_INCOMPLETE_COPY] as const,
    ]) {
      expect(lookup(zh, copy), `zh-CN 缺 ${copy}（落点 ${location}）`).toBeTypeOf("string");
      expect(lookup(en, copy), `en-US 缺 ${copy}（落点 ${location}）`).toBeTypeOf("string");
    }
  });

  /**
   * **两种服务落点的说明不得雷同**（ADR-125 ①）。
   *
   * 它们此前中英四份逐字相同，而 PRD-13 §1.4
   * 要官方云讲「零留存 / 不训练」、§1.7 ④
   * 要私有化讲「政策归部署方」且**绝不套用**官方云的承诺。复制粘贴回来时这条先红。
   */
  it("官方云与组织服务端各讲各的隐私承诺，不共用一句话", () => {
    for (const bundle of [zh, en]) {
      expect(lookup(bundle, "compute_card.official_cloud_body")).not.toBe(
        lookup(bundle, "compute_card.organization_body"),
      );
    }
  });

  it("严格本地下不渲染转写同意勾选框——那是个勾不动的开关", () => {
    const html = render(status({ location: "strict_local" }));
    expect(html).not.toContain('type="checkbox"');
    expect(html).toContain(translateForTest("settings:compute_card.strict_local"));
  });

  /**
   * 纯本机形态下卡上**没有**「接入组织服务端」这颗按钮：紧挨着的「连接服务端」卡本身
   * 就是那个入口，此前同屏上下相邻两颗按钮做同一件事。
   */
  it("纯本机形态下不渲染同意勾选框——没有服务器可交", () => {
    const html = render(status({ location: "on_device" }));
    expect(html).not.toContain('type="checkbox"');
  });

  /**
   * 严格本地下运行方式各档全部无意义：行照常呈现但不可用，原因写在说明里——
   * 与转写同意勾不动时同一形制，而不是一个改了没反应的下拉。
   */
  it("严格本地下运行方式那一行不可用，并说明原因", () => {
    const html = render(status({ location: "strict_local" }));
    expect(html).toContain('data-setting-key="ai.compute_mode"');
    expect(html).toContain('data-disabled="true"');
    expectRealCopy(html, "settings:compute_card.strategy_strict_local");
  });

  /**
   * 有下一步动作的状态都得给按钮。
   *
   * 严格本地下此前只有一句「先到『存储与隐私』里关闭它」而**没有入口**——用户得自己
   * 认出那是个分组名再去侧栏找。同一个仓库里 `SemanticIndexPanel` 早就在用完整的
   * 设置深链（切组 + 揭示高级 + 滚动 + 聚焦），卡片没有理由只做其中一段。
   */
  it("严格本地给出回到隐私档的入口，而不是让用户自己去找那个分组", () => {
    const html = render(status({ location: "strict_local" }));
    expect(html).toContain(translateForTest("settings:compute_card.action.strict_local"));
  });

  it("已经在服务端上且账户可用时不给多余的动作按钮——此刻没有「下一步」可言", () => {
    for (const location of ["official_cloud", "organization"] as const) {
      const html = render(status({ location, transcription_server_blocker: null }));
      expect(html, location).not.toContain("luna-compute-card__actions");
    }
  });

  it("服务端形态下渲染同意勾选框，且反映当前值", () => {
    const html = render(
      status({
        location: "official_cloud",
        routes: [
          route("chat", "server", "server_default"),
          route("embedding", "server", "server_default"),
          route("transcription", "server", "server_default"),
        ],
      }),
    );
    // 与全应用设置行同一枚开关**和同一枚行外壳**（ADR-122 ⑤ / ADR-125 ⑱）：
    // 注册表声明 `toggle`，标签与说明也取注册表那一份——卡上另造一套名字与说明，
    // 会与搜索结果里显示的那一份分叉。
    expect(html).toContain('role="switch"');
    expect(html).toContain('aria-checked="true"');
    expect(html, "面板自造了原生控件").not.toContain('type="checkbox"');
    expect(html, "同意项没走设置行外壳").toContain("luna-settings-field--group");
    expectRealCopy(html, "settings:provider.remote_asr_enabled");
    expectRealCopy(html, "settings:provider.remote_asr_enabled_desc");
  });

  it("落在本机却缺模型的能力在折叠表之外常显，并给出本地模型去处（F15/F16）", () => {
    const html = render(
      status({
        local_candidates: [
          localCandidate("chat", { readiness: "model_missing", model_name: null }),
          localCandidate("embedding", { model_name: null, readiness: "not_applicable" }),
          localCandidate("transcription"),
        ],
      }),
    );
    const names = translateForTest("settings:compute_card.route.inline.chat");
    expect(html).toContain(
      translateForTest("settings:compute_card.summary.unready_model_missing", { names }),
    );
    expect(html).toContain(translateForTest("settings:compute_card.action.local_models"));
  });

  it("在服务端跑的能力不因本机备用缺模型而报「还不能用」", () => {
    const html = render(
      serverStatus({
        local_candidates: [
          localCandidate("chat", { readiness: "model_missing", model_name: null }),
          localCandidate("embedding", { model_name: null, readiness: "not_applicable" }),
          localCandidate("transcription"),
        ],
      }),
    );
    expect(html).not.toContain("luna-compute-card__unready");
  });

  /**
   * 选了「本机」+ 连着服务端：卡头不能再说「请求发往云」，同意开关要说清为什么勾不动。
   */
  it("选了「本机」时卡头改口，转写同意按这个原因禁用", () => {
    const html = render(
      status({
        location: "official_cloud",
        mode: "local",
        transcription_server_blocker: "local_mode",
        routes: [
          route("chat", "device", "mode_local"),
          route("embedding", "device", "mode_local"),
          route("transcription", "device", "mode_local"),
        ],
      }),
    );
    expectRealCopy(html, "settings:compute_card.local_only");
    expect(html).not.toContain(translateForTest("settings:compute_card.official_cloud"));
    expect(html).toContain('data-disabled="true"');
    expectRealCopy(html, "settings:compute_card.transcription_local_only");
  });

  it("云端额度用完：卡头改口、说恢复日期、给下一步；云端与自定义置灰（ADR-193 ③）", () => {
    const resets = "2026-12-31T16:00:00Z";
    const html = render(
      serverStatus({ exhausted: [{ group: "text", reason: "quota", resets_at: resets }] }),
    );
    const date = new Date(resets).toLocaleDateString("zh-CN");
    expectRealCopy(html, "settings:compute_card.exhausted_head");
    expectRealCopy(html, "settings:compute_card.exhausted.text");
    expect(html).toContain(translateForTest("settings:compute_card.exhausted.resets", { date }));
    const reason = translateForTest("settings:compute_card.mode_blocked.exhausted_until", { date });
    expect(html.split(`title="${reason}"`)).toHaveLength(3);
  });

  it("只有转写用完时卡头不改口，也不挡运行方式；组织形态请管理员加额度", () => {
    const html = render(
      serverStatus({
        location: "organization",
        exhausted: [{ group: "transcription", reason: "quota", resets_at: null }],
      }),
    );
    expect(html).not.toContain(translateForTest("settings:compute_card.exhausted_head"));
    expectRealCopy(html, "settings:compute_card.exhausted.transcription");
    expectRealCopy(html, "settings:compute_card.exhausted.ask_admin");
    expect(html).not.toContain(`title="${translateForTest("settings:compute_card.mode_blocked.exhausted")}"`);
  });

  it("套餐不含时置灰并说明；「自定义」才展开三格", () => {
    const blocked = render(serverStatus({ cloud_modes: "not_in_plan" }));
    expectRealCopy(blocked, "settings:compute_card.mode_blocked.not_in_plan");
    expect(blocked).not.toContain("ai.compute_custom_quick");
    const custom = render(serverStatus({ mode: "custom" }));
    for (const group of ["quick", "organize", "interactive"]) {
      expect(custom).toContain(`data-setting-key="ai.compute_custom_${group}"`);
    }
    // 没连服务端：三格都在本机跑，没有可选的。
    expect(render(serverStatus({ location: "on_device", cloud_modes: "no_server", mode: "custom" }))).not.toContain(
      "ai.compute_custom_quick",
    );
  });

  /**
   * 服务端一个上游都没配（ADR-041 ①）：卡头说「它尚未配置算力」，不说「请求发往云」；转写同意
   * 按这个原因禁用。它压过「本机」档——请求本来就到不了那台服务端。
   */
  it("服务端尚未配置算力时卡头如实说，转写同意跟着改口", () => {
    const html = render(
      status({
        location: "official_cloud",
        server_setup_incomplete: true,
        mode: "local",
        transcription_server_blocker: "local_mode",
        routes: [
          route("chat", "device", "server_not_configured"),
          route("embedding", "device", "server_not_configured"),
          route("transcription", "device", "server_not_configured"),
        ],
      }),
    );
    expectRealCopy(html, "settings:compute_card.setup_incomplete");
    expect(html).not.toContain(translateForTest("settings:compute_card.official_cloud"));
    expect(html).not.toContain(translateForTest("settings:compute_card.local_only"));

    const blocked = render(
      status({
        location: "official_cloud",
        server_setup_incomplete: true,
        transcription_server_blocker: "server_not_configured",
        routes: [route("transcription", "device", "server_not_configured")],
      }),
    );
    expect(blocked).toContain('data-disabled="true"');
    expectRealCopy(blocked, "settings:compute_card.reason.server_not_configured");
  });

  /**
   * 判据是 `location`，**不是「有没有服务器名」**：官方云背后是内置默认值，真机上它是一个
   * `10.0.0.x`——贴出来就成了「AI 请求发往 Lunarca 云」后面紧跟一台内网机器。
   */
  it("组织形态写出是哪一台，官方云不写——云没有「地址」这个概念", () => {
    const org = render(status({ location: "organization" }), "Corp · https://ai.corp.example");
    expect(org).toContain("https://ai.corp.example");
    const cloud = render(status({ location: "official_cloud" }), "https://10.0.0.62:8443");
    expect(cloud, "官方云贴出了内置默认地址").not.toContain("https://10.0.0.62:8443");
  });

  /** 未登录 = 全在本机：给一个去账户页的入口（登录是唯一入口，ADR-155）。 */
  it("未登录时只给去账户页登录这一颗", () => {
    const html = render(status({ location: "on_device" }));
    expectRealCopy(html, "settings:compute_card.action.sign_in");
  });

  it("账户可用时同意项正常可勾，且不再提登录", () => {
    const html = render(
      status({ location: "official_cloud", transcription_server_blocker: null }),
    );
    expect(html).toContain('data-disabled="false"');
    expect(html).not.toContain(translateForTest("settings:compute_card.action.sign_in"));
  });

  it("落点归类不漏：只有两种服务端形态算作「算力出这台设备」", () => {
    const locations = Object.keys(LOCATION_COPY) as ComputeLocation[];
    expect(locations.filter(runsOnServer).sort()).toEqual(["official_cloud", "organization"]);
  });
});
