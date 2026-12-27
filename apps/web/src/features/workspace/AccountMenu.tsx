import { useTranslation } from "react-i18next";
import type { EditorMenuEntry } from "@lunarca/editor-core/editor-host";
import { DownloadIcon, SettingsIcon } from "@lunarca/editor-core/Icon";
import { chooseLanguage, SUPPORTED_LANGUAGES } from "../../i18n/i18n";
import { THEMES, type Theme } from "../../lib/theme";
import { WebMenuButton } from "../editor/web-editor-ui";
import { PolicyLinks } from "../session/PolicyLinks";

/** 构建时注入的服务端版本（ADR-177 ⑨：网页与服务端锁步发布，对外显示服务端版本）。 */
declare const __LUNARCA_SERVER_VERSION__: string;

export interface AccountMenuProps {
  email: string;
  theme: Theme;
  onTheme(theme: Theme): void;
  onAccount(): void;
  onSignOut(): void;
}

/**
 * 页头右端的账户菜单：账户设置、下载桌面版、语言、明暗、退出（语言与账户页同一份状态：i18n 当前语言）；底部是服务端版本与源代码（AGPL）、服务条款、云隐私政策
 * （PRD-21-053、TDD-17 §6.4）。按钮上是首字母圆标与邮箱（窄屏只留圆标）。
 */
export function AccountMenu({ email, theme, onTheme, onAccount, onSignOut }: AccountMenuProps) {
  const { t, i18n } = useTranslation("web");
  const entries: EditorMenuEntry[] = [
    { kind: "action", id: "account", label: t("header.account"), icon: <SettingsIcon size={14} />, onSelect: onAccount },
    {
      kind: "action",
      id: "desktop",
      label: t("desktop.download"),
      icon: <DownloadIcon size={14} />,
      onSelect: () => window.open(t("signin.downloadUrl"), "_blank", "noopener,noreferrer"),
    },
    { kind: "separator", id: "language" },
    ...SUPPORTED_LANGUAGES.map((option): EditorMenuEntry => ({
      kind: "action",
      id: `language-${option}`,
      // 每种语言用它自己的名字（与语言下拉同一份文案）。
      label: i18n.getFixedT(option, "web")("signin.languageName"),
      checked: i18n.language === option,
      onSelect: () => chooseLanguage(option),
    })),
    { kind: "separator", id: "theme" },
    ...THEMES.map((option): EditorMenuEntry => ({
      kind: "action",
      id: `theme-${option}`,
      label: t(`account.themeOption.${option}`),
      checked: theme === option,
      onSelect: () => onTheme(option),
    })),
    { kind: "separator", id: "end" },
    { kind: "action", id: "sign-out", label: t("header.signOut"), onSelect: onSignOut },
  ];
  return (
    <WebMenuButton
      kind="text"
      align="end"
      className="luna-web-header__account-button"
      title={email}
      menuLabel={t("header.menu")}
      entries={entries}
      footer={
        <div role="none" className="luna-web-menu__footer">
          <span>{t("footer.version", { version: __LUNARCA_SERVER_VERSION__ })}</span>
          <PolicyLinks menu />
        </div>
      }
    >
      <span className="luna-web-avatar" aria-hidden="true">
        {email.charAt(0).toUpperCase()}
      </span>
      <span className="luna-web-header__account">{email}</span>
      <span className="luna-web-visually-hidden">{t("header.menu")}</span>
    </WebMenuButton>
  );
}
