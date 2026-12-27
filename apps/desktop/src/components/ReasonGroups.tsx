/**
 * 导入文件夹时跳过或没成的文件（PRD-06-065）：一个原因一组，点开看是哪些文件。
 *
 * 一组可能有几千个文件名，故放进一个文本节点，不逐个建元素。
 */
import { memo } from "react";
import { useTranslation } from "react-i18next";
import type { ReasonGroupDto } from "../ipc/bindings";
import { taskFailureText } from "../lib/task-failure";
import { InlineDetails } from "./ui/InlineDetails";

export const ReasonGroups = memo(function ReasonGroups({ groups }: { groups: ReasonGroupDto[] }) {
  const { t } = useTranslation("transcribe");
  return groups.map((group) => (
    <InlineDetails
      key={group.reason}
      summary={t("workspace:folderImport.reason", {
        count: group.files.length,
        reason: taskFailureText(group.reason, t),
      })}
    >
      <p className="luna-inline-details__files">{group.files.join("\n")}</p>
    </InlineDetails>
  ));
});

/** 几组里一共多少个文件。 */
export function filesIn(groups: ReasonGroupDto[]): number {
  return groups.reduce((sum, group) => sum + group.files.length, 0);
}
