/**
 * 一条整理建议条目的动作标签键（`workspace:topicEvidence.action.*`）。主题页面板与知识库首页
 * 「待你看」共用：新增若依据是转写或速记，标它的身份而不只是「新增」——那不是已核实的事实。
 */

import { commands, type SealedPlanItemDto } from "../../ipc/bindings";
import { reportCitationOutcome } from "../../lib/app-events";

export function planItemLabelKey(item: SealedPlanItemDto): string {
  if (item.action === "append" && item.transcript_record) return "topicEvidence.action.transcript";
  if (item.action === "append" && item.quick_note_record) return "topicEvidence.action.quickNote";
  return `topicEvidence.action.${item.action}`;
}

/** 打开一条建议的出处：Rust 按封存的定位锚落到当初引用的那句；计划已失效时退回按路径打开。 */
export function openPlanSource(
  operationId: string,
  source: SealedPlanItemDto["sources"][number],
  onOpenPath: (path: string) => void,
): void {
  void commands.openSealedPlanSource(operationId, source.evidence_index).then((result) => {
    if (result.status === "ok") {
      reportCitationOutcome({ title: source.title, outcome: result.data });
    } else {
      onOpenPath(source.path);
    }
  });
}
