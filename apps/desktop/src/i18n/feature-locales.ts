/// <reference types="vite/client" />
/**
 * 功能目录自带的词条：`features/<功能>/locales/<语言>/<命名空间>.json` 按命名空间深合并进共享资源包，
 * 键路径不变。只在官方源码树里的模块（ADR-182 ②）把词条放在自己目录里，公开源码树里随目录一起不在。
 * 同一个键两边都写即抛错——合并不许悄悄覆盖。
 */

type Dict = Record<string, unknown>;

const FILES = import.meta.glob<Dict>("../features/*/locales/*/*.json", { eager: true, import: "default" });

const isDict = (value: unknown): value is Dict => typeof value === "object" && value !== null && !Array.isArray(value);

function merge(base: Dict, extra: Dict, at: string): Dict {
  const out: Dict = { ...base };
  for (const [key, value] of Object.entries(extra)) {
    const here = out[key];
    if (here === undefined) {
      out[key] = value;
    } else if (isDict(here) && isDict(value)) {
      out[key] = merge(here, value, `${at}${key}.`);
    } else {
      throw new Error(`词条重复：${at}${key}`);
    }
  }
  return out;
}

/** 给定语言的共享资源包并上各功能自带的词条。 */
export function withFeatureLocales<T extends Record<string, unknown>>(language: string, bundles: T): T {
  const out: Record<string, unknown> = { ...bundles };
  for (const [path, dict] of Object.entries(FILES)) {
    const match = /\/locales\/([^/]+)\/([^/]+)\.json$/.exec(path);
    if (!match || match[1] !== language) continue;
    const ns = match[2]!;
    out[ns] = merge(isDict(out[ns]) ? out[ns] : {}, dict, `${ns}:`);
  }
  return out as T;
}

/** 合并本身（撞键抛错）；测试直接钉这一条。 */
export { merge as mergeLocales };
