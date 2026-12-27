/** 建一个示例项目并打开它（入门、看板空态与空库用途卡共用，PRD-19-036）；失败返回给人读的说明。 */

import { commands } from "../../ipc/bindings";
import { goTo } from "../../lib/navigate";
import { vaultErrorText } from "../../lib/vault-error";
import { creatorRoute } from "../workspace/workspace-routes";

export async function openExampleProject(): Promise<string | null> {
  const reply = await commands.creatorCreateExampleProject();
  if (reply.status !== "ok") return vaultErrorText(reply.error);
  goTo(creatorRoute({ view: "project", home: reply.data.path, tab: "overview" }));
  return null;
}
