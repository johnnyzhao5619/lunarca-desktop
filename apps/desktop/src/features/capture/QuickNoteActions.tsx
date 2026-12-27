/**
 * 速记主区顶部的「整理」栏（PRD-06-058 C）：选中一条速记时，它的四条出路并排可见。
 *
 * **与行内 hover 动作同源**：转为正式笔记 / AI 整理成知识笔记 / 点开细写 / 删除——
 * 这里只是把侧栏那一行 hover 才露出的动作，在主区上以常驻形态再给一次（主区宽、看得清，
 * 且用户正对着这一篇的正文做决定）。判定与落盘全在 Rust，本组件只派发。
 *
 * 前两项必须明确区别（PRD-06-058 C）：转为正式笔记改变**这一篇**的类型与成熟度；AI 整理
 * 另建一篇带来源的知识笔记，源速记留在原地。二者不得合并成一个含糊的"生成知识"按钮。
 */

import { useTranslation } from "react-i18next";
import { BookOpenIcon, PencilIcon, PinFilledIcon, PinIcon, TrashIcon } from "@lunarca/editor-core/Icon";
import { IconButton } from "../../components/ui/IconButton";
import { commands } from "../../ipc/bindings";
import { vaultErrorText } from "../../lib/vault-error";
import { DistillBadge } from "../distill/DistillBadge";

export interface QuickNoteActionsProps {
  path: string;
  /** 它此刻钉在桌面上。 */
  pinned: boolean;
  onSettle: () => void;
  onOpenNote: (path: string) => void;
  onOpenInNotes: () => void;
  onDelete: () => void;
  onStatus: (message: string) => void;
}

export function QuickNoteActions({
  path,
  pinned,
  onSettle,
  onOpenNote,
  onOpenInNotes,
  onDelete,
  onStatus,
}: QuickNoteActionsProps) {
  const { t } = useTranslation(["workspace", "common"]);
  // 钉住态由库变更广播刷新，这里只报失败。
  const togglePin = async () => {
    const result = await (pinned ? commands.desktopNoteUnpin(path) : commands.desktopNotePin(path));
    if (result.status === "error") onStatus(vaultErrorText(result.error));
  };
  return (
    <div className="luna-quick-note-actions" role="toolbar" aria-label={t("draft.actionsLabel")}>
      <button type="button" className="luna-btn luna-btn--primary luna-btn--sm" onClick={onSettle}>
        <BookOpenIcon size={13} />
        <span>{t("draft.settle")}</span>
      </button>
      <DistillBadge notePath={path} onOpenNote={onOpenNote} />
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm"
        onClick={onOpenInNotes}
      >
        <PencilIcon size={13} />
        <span>{t("draft.openInNotes")}</span>
      </button>
      <span className="luna-quick-note-actions__spacer" aria-hidden="true" />
      {/* 只给一枚图标：它是低频动作，不与三条整理出路抢位置（PRD-06-058 F）。 */}
      <IconButton
        label={pinned ? t("desktopNote.unpin") : t("desktopNote.pin")}
        icon={pinned ? <PinFilledIcon size={14} /> : <PinIcon size={14} />}
        aria-pressed={pinned}
        onClick={() => void togglePin()}
      />
      {/* 删除按注册表策略走系统回收站 / 库内回收站 / 永久（`vault.delete_mode`），确认卡由调用方给。 */}
      <button
        type="button"
        className="luna-btn luna-btn--secondary luna-btn--sm luna-quick-note-actions__delete"
        onClick={onDelete}
      >
        <TrashIcon size={13} />
        <span>{t("common:action.delete")}</span>
      </button>
    </div>
  );
}
