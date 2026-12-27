/**
 * 正文是否以一级 ATX 标题（`# …`）开头：前面可以有 frontmatter 与空行。是的话笔记页不再画大标题，免得同一个名字上下出现两次。
 * 只看开头几行、只管显示；没闭合的 frontmatter 不算 frontmatter（于是不会被当成以标题开头）。
 */
export function startsWithH1(text: string): boolean {
  const body = text.replace(/^---[ \t]*\r?\n[\s\S]*?\r?\n---[ \t]*(?:\r?\n|$)/, "");
  return /^(?:[ \t]*\r?\n)*[ ]{0,3}#[ \t]+\S/.test(body);
}
