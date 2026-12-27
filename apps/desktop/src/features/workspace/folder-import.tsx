/**
 * 「新建 ▸ 导入 ▸ 文件夹…」与文件夹右键「导入 ▸ 文件夹…」（PRD-06-065、ADR-164 ⑭）：选文件夹 → 清单 →
 * 额度预估 → 入队。
 *
 * 哪些能导入、跳过的原因、默认放进哪里、上限全由 Rust 盘点；这里只把清单给用户看，把改过的落点
 * 与转写设置原样交回去。不能导入时在同一处说明原因，可以接着换一个文件夹。
 */

import { useCallback } from "react";
import { useTranslation } from "react-i18next";
import { useConfirm } from "../../components/ConfirmHost";
import { filesIn, ReasonGroups } from "../../components/ReasonGroups";
import { i18n } from "../../i18n/i18n";
import { commands, type ReasonGroupDto } from "../../ipc/bindings";
import { vaultErrorText } from "../../lib/vault-error";
import { importCounts } from "./file-import";
import { useImportCard } from "./import-card";

/** 交回的函数带 `into` = 默认放进这个文件夹。 */
export function useFolderImport(onQueued: () => void): (into?: string) => Promise<void> {
  const ask = useConfirm();
  const askCard = useImportCard();

  return useCallback(async (into) => {
    /** 说明为什么不能导入；`true` = 换一个文件夹。 */
    const another = (title: string, description?: string, skipped: ReasonGroupDto[] = []) =>
      ask({
        title: i18n.t(title),
        description,
        content: skipped.length > 0 && <Skipped groups={skipped} />,
        confirmLabel: i18n.t("workspace:folderImport.another"),
        destructive: false,
      });
    const blocked = (error: string) => another("workspace:folderImport.blocked", vaultErrorText(error));

    /** 走一遍；`true` = 要换一个文件夹再来。 */
    async function once(): Promise<boolean> {
      const picked = await commands.pickFolder(null);
      if (picked.status === "error") return blocked(picked.error);
      const path = picked.data;
      if (path === null) return false;
      const scanned = await commands.scanImportFolder(path, null);
      if (scanned.status === "error") return blocked(scanned.error);
      const scan = scanned.data;
      if (scan.documents + scan.media.length === 0) {
        return another("workspace:folderImport.nothing", undefined, scan.skipped);
      }
      const started = await askCard(
        {
          title: i18n.t("workspace:folderImport.title", { name: scan.name }),
          summary: () => importCounts(scan.documents, scan.media.length),
          // 盘点给的是「落点 / 文件夹名」。
          usual: { dir: scan.folder.slice(0, scan.folder.lastIndexOf("/")) },
          into,
          tail: scan.name,
          media: scan.media,
          footer: scan.skipped.length > 0 && <Skipped groups={scan.skipped} />,
        },
        (choice) => commands.importFolder(path, choice.into, choice.options),
      );
      if (started === null) return false;
      if (started.status === "error") return blocked(started.error);
      onQueued();
      return false;
    }

    while (await once());
  }, [ask, askCard, onQueued]);
}

function Skipped({ groups }: { groups: ReasonGroupDto[] }) {
  const { t } = useTranslation("workspace");
  return (
    <div>
      <p>{t("folderImport.skipped", { count: filesIn(groups) })}</p>
      <ReasonGroups groups={groups} />
    </div>
  );
}
