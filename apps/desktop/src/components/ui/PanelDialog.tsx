/** 承载一整块面板的对话框：标题 + 关闭 + 内容（词典、`tools://` 打开的几件整理动作）。 */
import type { ReactNode } from "react";
import { useTranslation } from "react-i18next";
import { CloseIcon } from "@lunarca/editor-core/Icon";
import { useDialogBehavior } from "../../hooks/use-dialog-behavior";
import { IconButton } from "./IconButton";

export function PanelDialog({
  title,
  onClose,
  children,
}: {
  title: string;
  onClose: () => void;
  children: ReactNode;
}) {
  const { t } = useTranslation("common");
  const dialogRef = useDialogBehavior<HTMLDivElement>({ onClose, enabled: true });
  return (
    <div className="luna-overlay" role="presentation" onClick={onClose}>
      <div
        ref={dialogRef}
        className="luna-dialog luna-panel-dialog"
        role="dialog"
        aria-modal="true"
        aria-label={title}
        onClick={(event) => event.stopPropagation()}
      >
        <header className="luna-panel-dialog__header">
          <h3>{title}</h3>
          <IconButton label={t("action.close")} icon={<CloseIcon size={14} />} onClick={onClose} />
        </header>
        {children}
      </div>
    </div>
  );
}
