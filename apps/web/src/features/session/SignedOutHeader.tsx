import { useTranslation } from "react-i18next";

import { LanguageSelect } from "./LanguageSelect";
import logo from "./lunarca-icon.svg";

export function SignedOutHeader({ booting }: { booting?: boolean }) {
  const { t } = useTranslation("web");
  // 启动中还不知道是不是已登录：只留标志，不画未登录的那一套（语言、下载）。
  if (booting) {
    return (
      <header className="luna-web-header">
        <span className="luna-web-header__home">
          <img className="luna-web-header__logo" src={logo} alt="" />
        </span>
      </header>
    );
  }
  return (
    <header className="luna-web-header">
      <a className="luna-web-header__home" href="https://lunarca.app/" target="_blank" rel="noopener noreferrer">
        <img className="luna-web-header__logo" src={logo} alt="" />
        {t("signin.home")}
      </a>
      <div className="luna-web-header__end">
        <LanguageSelect />
        <a className="luna-web-button" href={t("signin.downloadUrl")} target="_blank" rel="noopener noreferrer">
          {t("signin.downloadNav")}
        </a>
      </div>
    </header>
  );
}
