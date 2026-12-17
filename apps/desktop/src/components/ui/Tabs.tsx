import { useTablistNavigation } from "../../hooks/use-tablist-navigation";

/** 页签（`.luna-tabs`）：同一处内容的几个并排视图。面板由调用方画，`aria-labelledby` 用 `${idPrefix}-${id}`。 */
export function Tabs<T extends string>({
  label,
  idPrefix,
  panelId,
  value,
  tabs,
  onChange,
}: {
  label: string;
  idPrefix: string;
  panelId: string;
  value: T;
  tabs: readonly { id: T; label: string }[];
  onChange: (value: T) => void;
}) {
  const navigation = useTablistNavigation(
    tabs.map((tab) => tab.id),
    value,
    onChange,
  );
  return (
    <div className="luna-tabs" role="tablist" aria-label={label}>
      {tabs.map((tab) => (
        <button
          key={tab.id}
          ref={navigation.register(tab.id)}
          type="button"
          role="tab"
          id={`${idPrefix}-${tab.id}`}
          aria-selected={tab.id === value}
          aria-controls={panelId}
          tabIndex={navigation.tabIndexOf(tab.id)}
          className="luna-tabs__tab"
          onKeyDown={navigation.onKeyDown}
          onClick={() => onChange(tab.id)}
        >
          {tab.label}
        </button>
      ))}
    </div>
  );
}
