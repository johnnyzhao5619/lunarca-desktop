/** 一篇笔记可以给出几段依据：清单与篇数都按篇算，取每篇的第一段。 */
export function onePerNote<T extends { path: string }>(sources: readonly T[]): T[] {
  const seen = new Set<string>();
  return sources.filter((source) => !seen.has(source.path) && seen.add(source.path));
}
