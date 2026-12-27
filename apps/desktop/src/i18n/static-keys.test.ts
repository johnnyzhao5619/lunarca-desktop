import { describe, expect, it } from "vitest";

/**
 * **静态 `t("…")` 键必须真的存在**——本仓被这一类漏法咬过三次。
 *
 * 中英 parity 守护（`locale-parity.test.ts`）只保证**两边一样**，而漏写文案时两边
 * **同样地缺**，于是 typecheck / lint / parity 全绿，用户看到的是一整块裸 key：
 * 批次 4 的语义索引面板整块显示 `semantic.indexed` / `semantic.build`（2026-07-29 真机
 * 第一轮撞上）、批次 2/3/4 的用量 origin 标签也是同一种漏法。
 *
 * 判据只能是「**组件里写的 key** ↔ **语言文件里有的 key**」，故这条守护同时读源码与
 * 真实语言文件：
 * - namespace 由同文件的 `useTranslation("<ns>")` 决定，改了名的（`{ t: tWorkspace }`）各认各的；带 `ns:`
 *   前缀的 key 以前缀为准；
 * - 只查**字面量** `t("…")`——模板串 `t(\`a.${x}\`)` 与变量 `t(key)` 是动态查表，
 *   它们各自有专属守护（图谱类型过滤器、体检卡、队列阶段…），静态扫描看不到也不该假装看得到。
 */

// 共享包里不是组件的模块也要查：编辑器的组装（`markdown-editor.ts`）以带前缀的字面量取包自带的文案。
const SOURCES = import.meta.glob(
  [
    "../{app,components,features,lib}/**/*.{ts,tsx}",
    "../../../../packages/*/src/**/*.{ts,tsx}",
    "!../**/*.test.{ts,tsx}",
    "!../../../../packages/*/src/**/*.test.{ts,tsx}",
  ],
  {
    eager: true,
    query: "?raw",
    import: "default",
  },
) as Record<string, string>;

const LOCALES = import.meta.glob(["./locales/*/*.json", "../features/*/locales/*/*.json", "../../../../packages/*/src/locales/*/*.json"], { eager: true }) as Record<
  string,
  { default: Record<string, unknown> }
>;

/** locale → namespace → 扁平键集。 */
function bundles(): Map<string, Map<string, Set<string>>> {
  const out = new Map<string, Map<string, Set<string>>>();
  const flatten = (node: Record<string, unknown>, prefix: string): string[] =>
    Object.entries(node).flatMap(([key, value]) =>
      typeof value === "object" && value !== null
        ? flatten(value as Record<string, unknown>, `${prefix}${key}.`)
        : [`${prefix}${key}`],
    );
  for (const [path, mod] of Object.entries(LOCALES)) {
    const match = /\/locales\/([^/]+)\/([^/]+)\.json$/.exec(path);
    if (!match) {
      continue;
    }
    const [, locale, ns] = match;
    if (!out.has(locale!)) {
      out.set(locale!, new Map());
    }
    // 功能自带的词条并进同名命名空间（与 feature-locales.ts 的运行时合并同一口径）。
    const keys = out.get(locale!)!.get(ns!) ?? new Set<string>();
    for (const key of flatten(mod.default, "")) keys.add(key);
    out.get(locale!)!.set(ns!, keys);
  }
  return out;
}

/** 一处静态用法：哪个文件、哪个 namespace、哪个 key。 */
interface Usage {
  file: string;
  /** 可能的 namespace：同一个文件里两个组件各用一个 `t` 时不止一个，有一个查得到就算。 */
  ns: string[];
  key: string;
}

function collectUsages(): Usage[] {
  const out: Usage[] = [];
  for (const [file, source] of Object.entries(SOURCES)) {
    // 一个组件可能 `useTranslation("workspace")`，也可能不用（纯展示组件）。
    const names = new Map<string, string[]>();
    for (const [, alias = "t", ns] of source.matchAll(
      /\{\s*t\b(?:\s*:\s*(\w+))?[^}]*\}\s*=\s*useTranslation\(\s*\[?\s*"([\w-]+)"/g,
    )) {
      names.set(alias, [...(names.get(alias) ?? []), ns!]);
    }
    for (const [, name, raw] of source.matchAll(/\b(t|t[A-Z]\w*)\(\s*"([^"`$]+)"/g)) {
      const key = raw!;
      const [maybeNs, ...rest] = key.split(":");
      const ns = names.get(name!);
      if (rest.length > 0) {
        out.push({ file, ns: [maybeNs!], key: rest.join(":") });
      } else if (ns) {
        out.push({ file, ns, key });
      }
      // 没有 namespace 又没前缀 → 无从判定，跳过（不猜）。
    }
  }
  return out;
}

describe("组件里写死的 i18n key 必须在两个语言文件里都存在", () => {
  const locales = bundles();
  const usages = collectUsages();

  it("扫到了足够多的用法（守护自身不能空转）", () => {
    // 静态用法在本仓是几百条量级；扫不到说明 glob 或正则坏了，而那会让这条守护
    // 变成一个永远绿的摆设。
    expect(usages.length).toBeGreaterThan(200);
    // 改了名的 `t`、应用外壳里的组件都要扫到。
    expect(usages.some((usage) => usage.file.endsWith("/chat/ChatHistoryList.tsx") && usage.ns.includes("workspace"))).toBe(true);
    expect(usages.some((usage) => usage.file.endsWith("/app/WorkspaceApp.tsx"))).toBe(true);
    // 共享渲染包里的组件同样要查（它的文案在包自带的 `editor-core` 命名空间里）。
    expect(usages.some((usage) => usage.ns.includes("editor-core")), "共享渲染包不在扫描面里").toBe(true);
    expect(usages.some((usage) => usage.key.startsWith("editor.") && usage.ns.includes("editor-core")), "编辑器组装的文案不在扫描面里").toBe(true);
  });

  it("每一处静态 key 都能查到文案", () => {
    const missing: string[] = [];
    for (const [locale, byNs] of locales) {
      for (const usage of usages) {
        // 带数量的条目在英文里分 `_one` / `_other` 两条。
        if (!usage.ns.some((ns) => byNs.get(ns)?.has(usage.key) || byNs.get(ns)?.has(`${usage.key}_other`))) {
          missing.push(`${locale}/${usage.ns.join("|")}.json 缺 ${usage.key}（${usage.file}）`);
        }
      }
    }
    expect(missing, `共 ${missing.length} 处裸 key`).toEqual([]);
  });
});
