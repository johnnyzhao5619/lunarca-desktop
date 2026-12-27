/**
 * 从系统拖进来的文档（PRD-07-008）：能转成笔记的先问「转成资料笔记」还是「只存文件」，同一张卡上
 * 能改放进哪里；说过「以后都这样」就直接照做，在文件树的「⋯」里改回。
 *
 * 哪些要问、默认放进哪里、记住的是哪一种都由 Rust 给（`drop_plan`）；其余文件原样交回调用方。
 */

import { useState } from "react";
import { useTranslation } from "react-i18next";
import { useConfirmChoice } from "../../components/ConfirmHost";
import { i18n } from "../../i18n/i18n";
import { commands } from "../../ipc/bindings";
import { vaultErrorText } from "../../lib/vault-error";
import { pickedName } from "../transcribe/media-import-options";
import { ImportInto, importDirs, placePath, type ImportPlace, type UsualPlace } from "./import-card";
import { importReportText } from "./import-report";

export const DROPPED_WAYS = ["ask", "convert", "copy"] as const;

type Way = "convert" | "copy";

export const wayKey = (way: Way | "ask") => `settings:option.vault.dropped_documents.${way}`;

interface Outcomes {
  /** 有文档排进了任务列表。 */
  onQueued: () => void;
  /** 只存了一份：打开它（与拖进文件树同一口径）。 */
  onCopied: (path: string) => void;
  onStatus: (status: string) => void;
}

/** `folder` = 拖到了哪个文件夹上（`null` = 不在文件夹上）。交回不是这里处理的那些文件。 */
export function useDroppedDocuments({
  onQueued,
  onCopied,
  onStatus,
}: Outcomes): (paths: string[], folder: string | null) => Promise<string[]> {
  const choose = useConfirmChoice();
  return async (paths, folder) => {
    const planned = await commands.dropPlan(paths);
    // 没打开库：没有地方可放，照原来的规则处理。
    if (planned.status === "error") return paths;
    const { documents, rest, documents_dir: usualDir, remembered } = planned.data;
    if (documents.length === 0) return rest;

    /** 照做；交回没做成的原因。 */
    const carryOut = async (way: Way, into: string | null): Promise<string | null> => {
      if (way === "convert") {
        const queued = await commands.importMaterialPaths(documents, into, []);
        if (queued.status === "error") return queued.error;
        onQueued();
        return null;
      }
      const copied = await commands.importFilesIntoFolder(documents, into ?? usualDir);
      if (copied.status === "error") return copied.error;
      onStatus(importReportText(copied.data));
      if (copied.data.imported.length === 1) onCopied(copied.data.imported[0]);
      return null;
    };

    if (remembered !== "ask") {
      const error = await carryOut(remembered, folder);
      if (error !== null) onStatus(vaultErrorText(error));
      return rest;
    }

    const usual = { dir: usualDir };
    const dirs = await importDirs();
    let place: ImportPlace = { dir: folder, name: null };
    let remember = false;
    let problem: string | undefined;
    for (;;) {
      const picked = await choose({
        title: i18n.t("workspace:dropped.title", { count: documents.length }),
        description: problem,
        content: (
          <DroppedCard
            names={documents.map(pickedName)}
            usual={usual}
            dirs={dirs}
            place={place}
            remember={remember}
            onPlace={(next) => (place = next)}
            onRemember={(next) => (remember = next)}
          />
        ),
        confirmLabel: i18n.t(wayKey("convert")),
        alternateLabel: i18n.t(wayKey("copy")),
        destructive: false,
      });
      if (picked === null) return rest;
      const way = picked === "confirm" ? "convert" : "copy";
      const error = await carryOut(way, placePath(place, usual));
      if (error?.startsWith("IMPORT_DESTINATION:")) {
        problem = vaultErrorText(error);
        continue;
      }
      if (error !== null) onStatus(vaultErrorText(error));
      else if (remember) await commands.setSetting("vault.dropped_documents", { kind: "str", value: way });
      return rest;
    }
  };
}

function DroppedCard({
  names,
  usual,
  dirs,
  place,
  remember,
  onPlace,
  onRemember,
}: {
  names: string[];
  usual: UsualPlace;
  dirs: string[];
  place: ImportPlace;
  remember: boolean;
  onPlace: (place: ImportPlace) => void;
  onRemember: (remember: boolean) => void;
}) {
  const { t, i18n: i18next } = useTranslation("workspace");
  const [checked, setChecked] = useState(remember);
  return (
    <div className="luna-folder-import">
      <p>{new Intl.ListFormat(i18next.language, { type: "unit" }).format(names)}</p>
      <dl className="luna-folder-import__ways">
        <dt>{t(wayKey("convert"))}</dt>
        <dd>{t("dropped.convertHint")}</dd>
        <dt>{t(wayKey("copy"))}</dt>
        <dd>{t("dropped.copyHint")}</dd>
      </dl>
      <ImportInto usual={usual} dirs={dirs} initial={place} onChange={onPlace} />
      <label className="luna-confirm__acknowledge">
        <input
          type="checkbox"
          checked={checked}
          onChange={(event) => {
            setChecked(event.target.checked);
            onRemember(event.target.checked);
          }}
        />
        <span>{t("dropped.remember")}</span>
      </label>
    </div>
  );
}
