import { i18n } from "../../i18n/i18n";
import type { ImportReportDto } from "../../ipc/bindings";

/** 原样复制进库的结果，说成一句话：进来几个，没进来的是哪一个、为什么。 */
export function importReportText({ imported, skipped }: ImportReportDto): string {
  const t = i18n.getFixedT(null, "workspace");
  if (skipped.length === 0) return t("tree.imported", { count: imported.length });
  const first = { name: skipped[0].name, reason: t(`tree.importSkipped.${skipped[0].reason}`) };
  return imported.length === 0
    ? t("tree.importedNone", { count: skipped.length, ...first })
    : t("tree.importedPartly", { count: imported.length, skipped: skipped.length, ...first });
}
