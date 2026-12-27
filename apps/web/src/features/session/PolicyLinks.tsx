import { useTranslation } from "react-i18next";

/**
 * 源代码（AGPL）、服务条款、云隐私政策（PRD-21-053、TDD-17 §6.4）：登录页底部与已登录后的账户菜单各放一份，
 * 每一页都够得着源码。`menu`：放在菜单里，作为菜单项（方向键走得到）。
 */
export function PolicyLinks({ menu = false }: { menu?: boolean }) {
  const { t } = useTranslation("web");
  const item = menu ? { role: "menuitem", tabIndex: -1, "data-menu-item": "" } : {};
  return (
    <>
      {(["source", "terms", "privacy"] as const).map((key) => (
        <a key={key} {...item} href={t(`footer.${key}Url`)} target="_blank" rel="noopener noreferrer">
          {t(`footer.${key}`)}
        </a>
      ))}
    </>
  );
}
