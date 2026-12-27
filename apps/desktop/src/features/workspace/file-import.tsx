/**
 * 「新建 ▸ 导入 ▸ 文件」与文件夹右键「导入 ▸ 文件…」（PRD-06-065）：选文件 → 看清放进哪里 → 入队。
 *
 * 哪些是文档、哪些是音视频、默认各进哪个文件夹都由 Rust 给（`material_import_plan`）。
 */

import { useState } from "react";
import { i18n } from "../../i18n/i18n";
import { commands, type MaterialPlanDto } from "../../ipc/bindings";
import { pickedName } from "../transcribe/media-import-options";
import { useImportCard } from "./import-card";

export interface FileImport {
  /** 选择框或卡开着、命令未返回（按钮禁用用）。 */
  importing: boolean;
  /** `into` = 默认放进这个文件夹。返回入队件数（0 = 取消或没有能导入的）；失败经 `onError` 回流。 */
  start: (into?: string) => Promise<number>;
}

export function useFileImport(onError: (message: string) => void): FileImport {
  const [importing, setImporting] = useState(false);
  const askCard = useImportCard();

  async function run(into?: string): Promise<number> {
    const picked = await commands.pickMaterialFiles();
    if (picked.status === "error") {
      onError(picked.error);
      return 0;
    }
    if (picked.data.length === 0) return 0;
    const planned = await commands.materialImportPlan(picked.data);
    if (planned.status === "error") {
      onError(planned.error);
      return 0;
    }
    const plan = planned.data;
    const paths = [...plan.documents, ...plan.media];
    if (paths.length === 0) return 0;
    const both = plan.documents.length > 0 && plan.media.length > 0;
    const started = await askCard(
      {
        title: i18n.t("workspace:folderImport.files", { count: paths.length }),
        summary: (moved) => summary(plan, both && !moved),
        usual: both
          ? { dir: plan.documents_dir, label: i18n.t("workspace:folderImport.split") }
          : { dir: plan.documents.length > 0 ? plan.documents_dir : plan.media_dir },
        into,
        media: plan.media,
      },
      (choice) => commands.importMaterialPaths(paths, choice.into, choice.options),
    );
    if (started === null) return 0;
    if (started.status === "error") {
      onError(started.error);
      return 0;
    }
    return started.data;
  }

  async function start(into?: string): Promise<number> {
    if (importing) return 0;
    setImporting(true);
    try {
      return await run(into);
    } finally {
      setImporting(false);
    }
  }

  return { importing, start };
}

/** 一份写文件名，几份写数目；各进各的文件夹时写明各自进哪。 */
function summary(plan: MaterialPlanDto, split: boolean): string {
  const t = i18n.getFixedT(null, "workspace");
  const paths = [...plan.documents, ...plan.media];
  if (paths.length === 1) return pickedName(paths[0]);
  if (split) {
    return [
      t("folderImport.documentsInto", { count: plan.documents.length, dir: plan.documents_dir }),
      t("folderImport.mediaInto", { count: plan.media.length, dir: plan.media_dir }),
    ].join(t("folderImport.comma"));
  }
  return importCounts(plan.documents.length, plan.media.length);
}

/** 「文档 2 份 · 音视频 1 份」。 */
export function importCounts(documents: number, media: number): string {
  return [
    documents > 0 && i18n.t("workspace:folderImport.documents", { count: documents }),
    media > 0 && i18n.t("workspace:folderImport.media", { count: media }),
  ]
    .filter(Boolean)
    .join(" · ");
}
