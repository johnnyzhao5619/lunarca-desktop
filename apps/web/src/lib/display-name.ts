/** 给人看的文件名：笔记不带 `.md`（完整文件名留在可访问名与悬停提示里），其余文件照常带扩展名。 */
export function displayName(name: string): string {
  return name.replace(/\.md$/i, "") || name;
}
