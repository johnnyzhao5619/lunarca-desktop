import type { ReactNode } from "react";

/** 设置页里不对应注册表某个键的一行（版本、打开某处、导入……）：与设置行同一副外壳。 */
export function ActionRow({
  id,
  settingKey,
  title,
  desc,
  below,
  children,
}: {
  /** 深链锚点（`settings-section-<尾段>`）。 */
  id?: string;
  /** 这一行自己画的设置键（搜索与深链按它定位）。 */
  settingKey?: string;
  title: ReactNode;
  desc?: ReactNode;
  /** 说明下面的附加内容（进度、确认卡）。 */
  below?: ReactNode;
  children?: ReactNode;
}) {
  return (
    <li id={id} data-setting-key={settingKey} className="luna-settings-field" tabIndex={-1}>
      <div className="luna-settings-field__label">
        <span className="luna-settings-field__title">{title}</span>
        {desc ? <p className="luna-settings-field__desc">{desc}</p> : null}
        {below}
      </div>
      {children ? <div className="luna-settings-field__control">{children}</div> : null}
    </li>
  );
}
