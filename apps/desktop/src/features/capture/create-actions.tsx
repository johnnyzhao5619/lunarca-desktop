/**
 * 创建动作的**唯一前端注册表**（PRD-07-067/068/069 / TDD-07 §2.2）。
 *
 * **这里只有图标、文案与 handler**：id 清单来自 Rust（`CreateActionIdDto`，由
 * `luna-config` 的纯数据词表生成），可用性、原因与修复动作来自 `create_action_states`。
 * 前端不拥有其中任何一项——`Record<CreateActionIdDto, …>` 的穷尽性保证 Rust 加一个动作时
 * 这里当场编译不过，而不是悄悄少一格。
 */

import type { ReactNode } from "react";
import {
  commands,
  type CreateActionIdDto,
  type CreateActionReasonDto,
  type CreateActionRepairDto,
} from "../../ipc/bindings";
import { DiscIcon, DownloadIcon, MicIcon, NotebookIcon, PencilIcon } from "@lunarca/editor-core/Icon";
import { goTo } from "../../lib/navigate";

/**
 * 触发一个动作时要用到的应用级能力（由宿主注入，注册表自己不持有状态）。
 */
export interface CreateActionContext {
  /** 文字速记：落到「速记」并把光标放进那里的捕获胶囊。 */
  captureText: () => Promise<void>;
  /** 语音速记：唤起 HUD，本次预设为存成速记（PRD-02-020）。 */
  captureVoice: () => Promise<void>;
  /** 新建笔记：落到「笔记」。 */
  createNote: () => Promise<void>;
  /** 开始录音：唤起录音 HUD，产物落「录音」。 */
  startRecording: () => Promise<void>;
  /** 导入资料：音视频落「录音」、文档落「笔记」里的文档文件夹（ADR-164 ⑩）。 */
  importMaterial: () => Promise<void>;
  /** 导入整个文件夹：连子文件夹一起搬进库里（ADR-164 ⑭）。 */
  importFolder: () => Promise<void>;
  /** 导入一个网页链接（PRD-06-065）。 */
  importWeb: () => Promise<void>;
}

export interface CreateActionSpec {
  /** 图标——**一动作一个，绝不复用**：两个麦克风图标等于没有图标（PRD-07-069）。 */
  icon: ReactNode;
  /** 动作名。 */
  labelKey: string;
  /**
   * 产物去向（PRD-07-069）：**动作名没说清时才写**。「文字速记 / 语音速记 / 新建笔记」名字里
   * 就是去向；「开始录音」要与语音速记区分开，「导入」会按文件类型去两处。
   */
  destinationKey?: string;
  /** 执行：只路由或唤起，**不在这里做业务**（ADR-003）。 */
  run: (ctx: CreateActionContext) => Promise<void>;
  /**
   * 同一行右侧的另几种做法（系统选择框一次只能选文件或选文件夹，链接要贴）；与 `run` 同时可用或
   * 不可用，`online` 的那一种在严格本地开着时也不可用。
   */
  alternatives?: { labelKey: string; run: (ctx: CreateActionContext) => Promise<void>; online?: true }[];
}

/**
 * 五类动作的呈现与执行。
 *
 * **没有 `order` 字段**：呈现顺序就是 Rust `create_action_states` 返回的数组顺序。
 */
export const CREATE_ACTIONS: Record<CreateActionIdDto, CreateActionSpec> = {
  text_quick_note: {
    icon: <PencilIcon size={18} />,
    labelKey: "create.textQuickNote",
    // **不在 Popover 里嵌第二个编辑器**（PRD-07-067 ②）：跳到「速记」并聚焦那里本来
    // 就有的捕获框。嵌一个的代价是两套草稿状态、两套快捷键、两处"存哪儿去了"。
    run: (ctx) => ctx.captureText(),
  },
  voice_quick_note: {
    icon: <MicIcon size={18} />,
    labelKey: "create.voiceQuickNote",
    run: (ctx) => ctx.captureVoice(),
  },
  new_note: {
    icon: <NotebookIcon size={18} />,
    labelKey: "create.newNote",
    run: (ctx) => ctx.createNote(),
  },
  start_recording: {
    icon: <DiscIcon size={18} />,
    labelKey: "create.startRecording",
    destinationKey: "create.destination.recordings",
    run: (ctx) => ctx.startRecording(),
  },
  import_material: {
    icon: <DownloadIcon size={18} />,
    labelKey: "create.importMaterial",
    destinationKey: "create.destination.imports",
    run: (ctx) => ctx.importMaterial(),
    alternatives: [
      { labelKey: "folderImport.entry", run: (ctx) => ctx.importFolder() },
      { labelKey: "folderImport.webEntry", run: (ctx) => ctx.importWeb(), online: true },
    ],
  },
};

/**
 * 暂时不可用的原因 → 文案 key（**穷尽**）。
 *
 * Rust 下发的是封闭枚举而不是一句话，正是为了让这句话能被本地化、也能随呈现面调整。
 * 少一格当场编译不过——而"缺一格"的运行时表现是一个不给任何理由的灰按钮。
 */
export const CREATE_ACTION_REASON_KEYS: Record<CreateActionReasonDto, string> = {
  vault_unavailable: "create.reason.vaultUnavailable",
  microphone_permission_required: "create.reason.micPermissionRequired",
  microphone_permission_denied: "create.reason.micPermissionDenied",
  audio_busy: "create.reason.audioBusy",
  voice_session_busy: "create.reason.voiceSessionBusy",
  recording_in_progress: "create.reason.recordingInProgress",
  asr_unavailable: "create.reason.asrUnavailable",
  service_consent_required: "create.reason.serviceConsentRequired",
  unsupported_platform: "create.reason.unsupportedPlatform",
};

/**
 * 执行一个修复动作（TDD-07 §2.2）。
 *
 * 「新建」菜单、文字速记浮窗与创作的录制页签都要给"去解决"，修复的语义（去哪个设置、申请
 * 哪个权限、回到哪个会话）与呈现面无关，故只写这一份。
 *
 * @returns 这次修复是否**把用户带走了**——带走了，宿主浮层/弹窗就该收起；只是弹了一个
 * 系统授权框（用户还在原地、马上要重试）就不该收，否则他得重新打开一次才能点。
 */
export function runCreateActionRepair(
  repair: CreateActionRepairDto,
  ctx: CreateActionContext,
): boolean {
  switch (repair.kind) {
    case "open_settings":
      // route 的 wire 值就是深链本体——原样交出去，不拼 URL（TDD-07 §2.2）。
      goTo(repair.route);
      return true;
    case "request_microphone_permission":
      void commands.requestPermission("microphone");
      return false;
    case "open_microphone_settings":
      // 在系统设置里打开开关后回来，用户马上要重试：浮层留着。
      void commands.openPermissionSettings("microphone");
      return false;
    case "show_voice_session":
      ctx.captureVoice();
      return true;
    case "show_recording_session":
      // 「回到录音」（B2）：只把常驻面板显示出来，会话原样。
      void commands.recordingShowHud(false);
      return true;
  }
}

/**
 * 修复钮的文案 key（**穷尽**，按修复动作分）。
 *
 * 大多数修复是「去解决」——去授权、去设置。「回到录音」不是解决什么，是回到用户自己
 * 刚离开的现场（B2）；把它也叫「去解决」，等于告诉他这场录音是个问题。
 */
export const CREATE_ACTION_REPAIR_LABEL_KEYS: Record<CreateActionRepairDto["kind"], string> = {
  open_settings: "create.repair",
  request_microphone_permission: "create.repair",
  open_microphone_settings: "create.repair",
  show_voice_session: "create.repair",
  show_recording_session: "create.repairReturnToRecording",
};
