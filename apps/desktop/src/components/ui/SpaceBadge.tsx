import { useTranslation } from "react-i18next";
import { FolderIcon } from "@lunarca/editor-core/Icon";

/** 名字旁的空间名（PRD-06-066）：主题页、整理建议与检索结果共用。不在任何空间（`null`）时不渲染。 */
export function SpaceBadge({ space }: { space: string | null | undefined }) {
  const { t } = useTranslation("common");
  if (!space) return null;
  return (
    <span className="luna-space-badge" title={t("space", { name: space })}>
      <FolderIcon size={11} />
      <span className="luna-space-badge__name">{space}</span>
    </span>
  );
}
