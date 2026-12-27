import { useTranslation } from "react-i18next";

/** 账户页某一块在线数据取不到时，跟在原因后面的「重试」。 */
export function RetryButton({ onRetry }: { onRetry: () => void }) {
  const { t } = useTranslation("common");
  return (
    <>
      {" "}
      <button type="button" className="luna-btn luna-btn--secondary luna-btn--sm" onClick={onRetry}>
        {t("action.retry")}
      </button>
    </>
  );
}
