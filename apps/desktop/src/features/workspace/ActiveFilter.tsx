/**
 * 正在用的那一档筛选：清单的筛选项都收在页头「⋯」里，选了一档就在清单上方写出来，
 * 否则用户会以为少掉的那些条目丢了。点一下回到「全部」。
 */

import { useTranslation } from "react-i18next";
import { CloseIcon } from "@lunarca/editor-core/Icon";

export function ActiveFilter({ label, onClear }: { label: string; onClear: () => void }) {
  const { t } = useTranslation("transcribe");
  return (
    <button
      type="button"
      className="luna-active-filter"
      title={t("clearFilter")}
      onClick={onClear}
    >
      {label}
      <CloseIcon size={12} />
    </button>
  );
}
