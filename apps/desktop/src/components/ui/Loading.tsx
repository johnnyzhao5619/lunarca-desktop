import { useTranslation } from "react-i18next";

/** 加载中：只有一个转圈（状态用控件表达，不写字），读屏听到「正在加载」。整块、整页都用它。 */
export function Loading() {
  const { t } = useTranslation("common");
  return (
    <div className="luna-loading" role="status">
      <span className="luna-spinner" aria-hidden="true" />
      <span className="luna-visually-hidden">{t("status.loading")}</span>
    </div>
  );
}
