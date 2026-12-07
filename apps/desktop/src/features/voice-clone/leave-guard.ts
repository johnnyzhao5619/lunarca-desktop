/**
 * 从活动栏、命令面板「前往」或深链切出语音克隆空间之前的训练离页确认（PRD-22-018）。
 *
 * 「有没有未提交的段」由 Rust 判定（`voice_clone_training_unsubmitted`，前端零业务）；有就先确认，
 * 确认后由 Rust 清空样本并释放麦克风（与训练页签切走时同一条命令），取消则留在原地。
 * 挂在工作区切换位置的唯一入口上（`WorkspaceApp` 的 `setLocation`），不另起导航拦截框架。
 */

import type { ConfirmOptions } from "../../components/ConfirmHost";
import { commands } from "../../ipc/bindings";

type Ask = (options: ConfirmOptions) => Promise<boolean>;
type Translate = (key: string) => string;

/** 本应用的空间 id（与活动栏空间同一个串）。 */
const VOICE_CLONE_SPACE = "voice_clone";

/** 这次位置变化要不要放行（`true` = 照常切换）。 */
export async function confirmLeavingVoiceClone(
  fromSpace: string,
  toSpace: string,
  ask: Ask,
  t: Translate,
): Promise<boolean> {
  if (fromSpace !== VOICE_CLONE_SPACE || toSpace === VOICE_CLONE_SPACE) return true;
  const unsubmitted = await commands.voiceCloneTrainingUnsubmitted();
  if (!unsubmitted) return true;
  const ok = await ask({
    title: t("voiceClone.record.leave.title"),
    description: t("voiceClone.record.leave.description"),
    confirmLabel: t("voiceClone.record.leave.confirm"),
  });
  if (ok) await commands.voiceCloneTrainingClear();
  return ok;
}
