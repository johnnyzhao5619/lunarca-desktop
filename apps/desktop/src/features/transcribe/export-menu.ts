import { commands, type TranscriptExportFormat } from "../../ipc/bindings";
import type { ContextMenuItem } from "../../lib/context-menu";
import { requestExportOptions } from "../../lib/app-events";
import { TRANSCRIPT_EXPORT_FORMATS, currentExportOptions, exportOptionsCustomized } from "./export-options";

type Translate = (key: string, params?: Record<string, unknown>) => string;

/** 导出格式清单 + 末尾的「导出选项…」（时移 / 折行 / BOM / 说话人前缀，PRD-11-004/007）。 */
export function exportFormatItems(t: Translate, onPick: (format: TranscriptExportFormat) => void): ContextMenuItem[] {
  return [
    ...TRANSCRIPT_EXPORT_FORMATS.map((format) => ({
      kind: "action" as const,
      id: `export-${format}`,
      label: t(`transcribe:format.${format}`),
      onSelect: () => onPick(format),
    })),
    {
      kind: "action",
      id: "export-options",
      label: t(
        exportOptionsCustomized(currentExportOptions())
          ? "transcribe:exportOptions.menuCustomized"
          : "transcribe:exportOptions.menu",
      ),
      onSelect: () => requestExportOptions(),
    },
  ];
}

/**
 * 「导出全部 / 导出所选 ▸」（PRD-05-021）：导入 10 个文件后一次拿到 10 份 SRT，而不是逐篇点保存。
 *
 * 选格式 → Rust 弹目录选择 → 每篇写 `<笔记名>.<扩展名>`；一篇无转写段不中断整批。内容取**原文**，
 * 双语走单篇导出。`selected` = 这一批是用户选中的，标题据此说清作用域。
 */
export function batchExportMenu(
  noteRels: string[],
  selected: boolean,
  t: Translate,
  onStatus: (message: string) => void,
): ContextMenuItem {
  async function runExport(format: TranscriptExportFormat) {
    onStatus(t("transcribe:exporting"));
    const result = await commands.exportTranscripts(noteRels, format, "source", currentExportOptions());
    if (result.status === "error") {
      onStatus(t("transcribe:exportFailed", { error: result.error }));
      return;
    }
    // 0 = 用户取消目录选择。
    onStatus(result.data > 0 ? t("transcribe:exportDone", { count: result.data }) : "");
  }
  return {
    kind: "submenu",
    id: "export_batch",
    label: t(selected ? "transcribe:exportSelected" : "transcribe:exportAll", { count: noteRels.length }),
    disabled: noteRels.length === 0,
    items: exportFormatItems(t, (format) => void runExport(format)),
  };
}
