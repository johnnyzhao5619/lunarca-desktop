import { describe, expect, it } from "vitest";

import zhWorkspace from "./locales/zh-CN/workspace.json";
import enWorkspace from "./locales/en-US/workspace.json";
import zhCloud from "./locales/zh-CN/cloud.json";
import enCloud from "./locales/en-US/cloud.json";
import zhSettings from "./locales/zh-CN/settings.json";
import enSettings from "./locales/en-US/settings.json";

/**
 * 语音克隆的用户词汇门禁（PRD-22-065，TDD-18 §6.7）。
 *
 * 界面用用户的话：「我的声音」「试听」「重新录制」「当前稿」「新稿」「说出」「连接你的助手」……技术词
 * （声线、克隆、供应商、模型、槽、桥、A/B、时延）一个都不出现；接收方名称只出现在数据去向告知里
 * （安装确认、提交确认、「我的声音」页）。
 *
 * 判据是**这一应用的全部文案**：空间（`voiceClone.*`）、商店详情与安装确认（`apps.voice_clone.*`、
 * `apps.can.voice_clone`）、账户页的「我的声音」与注销时的声音清理、已连接的应用，以及设置里属于本应用
 * 的项。应用自己的名字「语音克隆 / Voice Clone」是专名，比对前先拿掉；其余出现一次就红。
 */

type Dict = Record<string, unknown>;

/** 应用名（专名，不算技术词）。 */
const APP_NAMES = ["语音克隆", "Voice Clone"];

const BANNED_ZH = ["声线", "克隆", "供应商", "模型", "槽", "桥", "A/B", "时延"];
const BANNED_EN = [/\bclon(e|es|ed|ing)\b/i, /\bproviders?\b/i, /\bmodels?\b/i, /\bslots?\b/i, /\bbridge\b/i, /A\/B/, /\blatency\b/i];

/** 接收方名称（只许出现在数据去向告知里）。 */
const RECIPIENTS = [/ElevenLabs/, /Cartesia/, /DeepInfra/, /百炼/, /Alibaba Cloud/];

/** 数据去向告知：可以写接收方名称的键（「Model Studio」是阿里云那项服务的正式名，随名称放行）。 */
const RECIPIENT_KEYS = [
  /^workspace:voiceClone\.record\.confirm\.recipient\./,
  /^workspace:voiceClone\.voice\.destination\.recipient\./,
  /^workspace:apps\.voice_clone\.store\.privacy_lead$/,
  /^workspace:apps\.voice_clone\.store\.install\.recipients$/,
];

function flatten(dict: Dict, prefix: string, out: Map<string, string>): Map<string, string> {
  for (const [key, value] of Object.entries(dict)) {
    const path = prefix === "" ? key : `${prefix}.${key}`;
    if (typeof value === "string") out.set(path, value);
    else if (value !== null && typeof value === "object") flatten(value as Dict, path, out);
  }
  return out;
}

function pick(dict: Dict, path: string): Dict | string | undefined {
  return path.split(".").reduce<unknown>(
    (node, part) => (node !== null && typeof node === "object" ? (node as Dict)[part] : undefined),
    dict,
  ) as Dict | string | undefined;
}

/** 本应用的全部文案：`命名空间:键` → 文本。 */
function voiceCloneCopy(workspace: Dict, cloud: Dict, settings: Dict): Map<string, string> {
  const out = new Map<string, string>();
  const take = (ns: string, dict: Dict, path: string) => {
    const node = pick(dict, path);
    if (typeof node === "string") out.set(`${ns}:${path}`, node);
    else if (node !== undefined) for (const [k, v] of flatten(node, path, new Map())) out.set(`${ns}:${k}`, v);
  };
  take("workspace", workspace, "voiceClone");
  take("workspace", workspace, "apps.voice_clone");
  take("workspace", workspace, "apps.can.voice_clone");
  take("cloud", cloud, "voices");
  take("cloud", cloud, "delete.voice");
  take("cloud", cloud, "error.voice_cleanup_pending");
  take("cloud", cloud, "connected_apps");
  for (const [key, value] of flatten(settings, "", new Map())) {
    if (key.includes("voice_clone")) out.set(`settings:${key}`, value);
  }
  return out;
}

function withoutAppName(text: string): string {
  return APP_NAMES.reduce((acc, name) => acc.split(name).join(""), text);
}

function violations(copy: Map<string, string>, banned: (string | RegExp)[]): string[] {
  const found: string[] = [];
  for (const [key, raw] of copy) {
    const recipientKey = RECIPIENT_KEYS.some((re) => re.test(key));
    // 接收方的正式名称在允许处整段放行（「Alibaba Cloud Model Studio」里的 Model 是名字，不是技术词）。
    const text = recipientKey ? withoutAppName(raw).replace(/Alibaba Cloud Model Studio/g, "") : withoutAppName(raw);
    for (const word of banned) {
      if (typeof word === "string" ? text.includes(word) : word.test(text)) found.push(`${key} ⊃ ${String(word)}`);
    }
    if (!recipientKey) {
      for (const name of RECIPIENTS) if (name.test(raw)) found.push(`${key} ⊃ ${String(name)}（接收方名称只许在数据去向里）`);
    }
  }
  return found;
}

const ZH = voiceCloneCopy(zhWorkspace as Dict, zhCloud as Dict, zhSettings as Dict);
const EN = voiceCloneCopy(enWorkspace as Dict, enCloud as Dict, enSettings as Dict);

describe("语音克隆文案只用用户的话", () => {
  it("中文不出现技术词，接收方名称只在数据去向里", () => {
    expect(violations(ZH, BANNED_ZH)).toEqual([]);
  });

  it("英文不出现技术词，接收方名称只在数据去向里", () => {
    expect(violations(EN, BANNED_EN)).toEqual([]);
  });

  it("门禁真的会抓：反向夹具里的每个技术词都被认出", () => {
    const fixture = new Map<string, string>([
      ["workspace:voiceClone.x", "选一条声线"],
      ["workspace:voiceClone.y", "供应商与模型的时延"],
      ["workspace:voiceClone.z", "草稿桥与槽位 A/B"],
      ["workspace:voiceClone.w", "克隆一下"],
      ["workspace:voiceClone.r", "交给 ElevenLabs"],
    ]);
    const found = violations(fixture, BANNED_ZH);
    for (const word of [...BANNED_ZH, "ElevenLabs"]) {
      expect(found.some((line) => line.includes(word))).toBe(true);
    }
    const en = new Map<string, string>([
      ["workspace:voiceClone.a", "Pick a cloned voice from the provider"],
      ["workspace:voiceClone.b", "model latency in slot A/B via the bridge"],
    ]);
    expect(violations(en, BANNED_EN)).toHaveLength(BANNED_EN.length);
  });

  it("应用名是专名，不算技术词；接收方名称在数据去向里放行", () => {
    const fixture = new Map<string, string>([
      ["workspace:voiceClone.title", "语音克隆"],
      ["workspace:voiceClone.record.confirm.recipient.bailian", "接收方：阿里云百炼"],
    ]);
    expect(violations(fixture, BANNED_ZH)).toEqual([]);
  });

  it("覆盖面里真有这些文案（防止改了键名后门禁空转）", () => {
    for (const copy of [ZH, EN]) {
      expect(copy.has("workspace:voiceClone.twin.current.label")).toBe(true);
      expect(copy.has("workspace:apps.voice_clone.store.install.data")).toBe(true);
      expect(copy.has("cloud:voices.delete_description")).toBe(true);
      expect(copy.size).toBeGreaterThan(300);
    }
  });
});
