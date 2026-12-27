/**
 * 确认弹窗名单（PRD-07-074）：**能撤销的不问，做完给撤销**（`features/undo`）；只有撤不回来的、会往外
 * 发的、要花钱的、要换地方存数据的才先问一句。新增一处要在这里写明为什么撤不回来——写不出来，
 * 就该改用撤销提示。
 */
import { readFileSync, readdirSync } from "node:fs";
import { join, relative } from "node:path";
import { describe, expect, it } from "vitest";

const SRC = join(import.meta.dirname, "..");

const ROSTER: Record<string, string> = {
  "app/WorkspaceApp.tsx": "外部链接要求切换笔记库；放弃整页待审改动",
  "features/account/AccountConnectedApps.tsx": "断开已连接的应用与设备",
  "features/account/AccountPanel.tsx": "退出、注销账户、切换服务器",
  "features/account/AccountVoices.tsx": "从云端删除我的声音",
  "features/account/SyncSection.tsx": "开始上传、断开同步、删除云端库",
  "features/account/WebAccessControl.tsx": "允许网页读取笔记",
  "features/account/WebSessions.tsx": "让其它浏览器退出登录",
  "features/account/use-sync-drive-check.tsx": "库在别的同步盘里仍要开启同步，可能丢内容",
  "features/apps/InstalledTemplatePacks.tsx": "卸载模板包",
  "features/apps/TemplateMarketSection.tsx": "下载并安装第三方内容",
  "features/apps/TemplatePacksSection.tsx": "安装第三方内容；卸载模板包",
  "features/apps/use-app-actions.ts": "安装要下载与授权；卸载；会停掉正在进行的事的停用",
  "features/apps/use-theme-actions.tsx": "卸载主题",
  "features/creator/ChannelManager.tsx": "删除自定义渠道",
  "features/creator/YouTubeChannelPage.tsx": "断开 YouTube：撤销授权并删掉本机的频道数字",
  "features/editor/ConflictCopyBanner.tsx": "用冲突副本替换另一篇的正文",
  "features/notifications/NotificationHistory.tsx": "清空通知记录",
  "features/playback/SyncPlaybackView.tsx": "删除一条字幕",
  "features/playback/start-diarize.ts": "要联网下载模型",
  "features/processing/ProcessingQueuePanel.tsx": "清掉没成功的任务",
  "features/settings/DataFootprintPanel.tsx": "清掉本机数据",
  "features/settings/ModelStorageRelocation.tsx": "搬动模型文件",
  "features/settings/SemanticIndexPanel.tsx": "改用本机重新整理全部笔记",
  "features/transcribe/media-import-options.tsx": "批量导入前选语言与模型（表单）",
  "features/usage/ExecutionHistory.tsx": "清空用量记录",
  "features/vault/VaultManagerDialog.tsx": "从列表移除笔记库",
  "features/vault/use-vault-pick-prompts.ts": "选的位置不适合放笔记库",
  "features/workspace/TrashView.tsx": "永久删除、清空回收站、还原撞名",
  "features/workspace/dropped-documents.tsx": "拖进来的文档转成笔记还是只存文件（表单）",
  "features/workspace/folder-import.tsx": "不能导入这个文件夹时说明原因、可以换一个",
  "features/workspace/import-card.tsx": "导入前看清放进哪里（表单）",
  "features/workspace/note-menu.tsx": "工作流与重新转写的费用提示",
  "features/workspace/recipe-run.tsx": "运行会联网的工作流",
  "hooks/use-task-start-gate.ts": "额度不够时仍要开始",
  "hooks/use-youtube.ts": "撤销授权送不到 Google 时，仍要只删本机的",
};

function sources(dir: string): string[] {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    const path = join(dir, entry.name);
    if (entry.isDirectory()) return entry.name === "voice-clone" ? [] : sources(path);
    return /\.tsx?$/u.test(entry.name) && !/\.test\.tsx?$|-fixture\.ts$/u.test(entry.name) ? [path] : [];
  });
}

describe("确认弹窗名单", () => {
  it("用到确认卡的文件逐个登记，且写明为什么要先问", () => {
    const using = sources(SRC)
      .filter((path) => /\buseConfirm(?:Choice)?\(|\bConfirmFn\b/u.test(readFileSync(path, "utf8")))
      .map((path) => relative(SRC, path))
      .filter((path) => path !== "components/ConfirmHost.tsx")
      .sort();
    expect(using).toEqual(Object.keys(ROSTER).sort());
  });
});
