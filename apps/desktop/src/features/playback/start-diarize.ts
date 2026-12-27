import { formatBytes } from "@lunarca/editor-core/format-bytes";
import type { ConfirmFn } from "../../components/ConfirmHost";
import { i18n } from "../../i18n/i18n";
import { commands, type DiarizeAdjustDto } from "../../ipc/bindings";

/**
 * 排一件「区分说话人」（PRD-04-054）。缺模型时先问一次要下载多大，同意了下载与区分是同一件任务
 * （进度、取消、重试都在任务队列里）。`null` = 用户没同意，什么都没做。
 */
export async function startDiarize(noteRel: string, adjust: DiarizeAdjustDto | null, ask: ConfirmFn) {
  const result = await commands.enqueueDiarize(noteRel, adjust, false);
  if (result.status === "error" || result.data === null) return result;
  const go = await ask({
    title: i18n.t("playback:diarize.downloadTitle"),
    description: i18n.t("playback:diarize.downloadBody", { size: formatBytes(result.data, i18n.language) }),
    confirmLabel: i18n.t("playback:diarize.download"),
    destructive: false,
  });
  return go ? commands.enqueueDiarize(noteRel, adjust, true) : null;
}
