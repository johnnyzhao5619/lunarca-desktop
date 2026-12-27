/**
 * 拖到正文以外的文件一律不许放（PRD-21-025）：浏览器缺省会打开那个文件（另开标签页，或换掉这一页）。正文自己接下的那一下
 * （`uploadExtension`）已经拦过缺省动作，不碰。回一个取消函数。
 */
export function blockStrayFileDrops(): () => void {
  const block = (event: DragEvent) => {
    if (event.defaultPrevented || !event.dataTransfer?.types.includes("Files")) return;
    event.preventDefault();
    event.dataTransfer.dropEffect = "none";
  };
  window.addEventListener("dragover", block);
  window.addEventListener("drop", block);
  return () => {
    window.removeEventListener("dragover", block);
    window.removeEventListener("drop", block);
  };
}
