import { useTranslation } from "react-i18next";

export function PolicyLinks() {
  const { t } = useTranslation("web");
  return (
    <>
      <a href={t("footer.termsUrl")} target="_blank" rel="noopener noreferrer">
        {t("footer.terms")}
      </a>
      <a href={t("footer.privacyUrl")} target="_blank" rel="noopener noreferrer">
        {t("footer.privacy")}
      </a>
    </>
  );
}
