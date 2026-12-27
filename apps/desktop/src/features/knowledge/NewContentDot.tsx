import { useTranslation } from "react-i18next";

/** 主题页名字旁的圆点：这一页有等着加进来的新内容。侧栏目录与首页卡片共用。 */
export function NewContentDot() {
  const { t } = useTranslation("workspace");
  const label = t("topics.hasNew");
  return <span className="luna-topic-dot" role="img" aria-label={label} title={label} />;
}
