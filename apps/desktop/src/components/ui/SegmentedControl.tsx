import { useRef, type KeyboardEvent } from "react";

export interface SegmentedOption<T extends string> {
  value: T;
  label: string;
  /** 悬停说明。 */
  hint?: string;
  /** 给了就选不了：置灰，悬停与读屏都说出差哪一步。 */
  disabledReason?: string;
}

/**
 * 分段控件（`.luna-segmented-control`）：少数几个并排常显的短选项里选一个。
 * ARIA radiogroup：整组一个 Tab 停靠点，方向键换选项、Home/End 到两端，跳过选不了的。
 */
export function SegmentedControl<T extends string>({
  label,
  value,
  options,
  disabled = false,
  invalid,
  onChange,
}: {
  label: string;
  value: T;
  options: readonly SegmentedOption<T>[];
  disabled?: boolean;
  invalid?: boolean;
  onChange: (value: T) => void;
}) {
  const items = useRef(new Map<T, HTMLButtonElement>());
  const open = options.filter((option) => option.disabledReason === undefined);
  const stop = open.some((option) => option.value === value) ? value : open[0]?.value;

  const onKeyDown = (event: KeyboardEvent, from: T) => {
    const at = open.findIndex((option) => option.value === from);
    const next =
      event.key === "ArrowRight" || event.key === "ArrowDown"
        ? open[(at + 1) % open.length]
        : event.key === "ArrowLeft" || event.key === "ArrowUp"
          ? open[(at - 1 + open.length) % open.length]
          : event.key === "Home"
            ? open[0]
            : event.key === "End"
              ? open[open.length - 1]
              : undefined;
    if (next === undefined || at < 0) return;
    event.preventDefault();
    onChange(next.value);
    items.current.get(next.value)?.focus();
  };

  return (
    <div className="luna-segmented-control" role="radiogroup" aria-label={label} aria-invalid={invalid}>
      {options.map((option) => {
        const blocked = option.disabledReason !== undefined;
        return (
          <button
            key={option.value}
            ref={(element) => {
              if (element) items.current.set(option.value, element);
              else items.current.delete(option.value);
            }}
            type="button"
            role="radio"
            aria-checked={option.value === value}
            aria-disabled={blocked || undefined}
            tabIndex={option.value === stop ? 0 : -1}
            className="luna-segmented-control__item"
            data-active={option.value === value}
            title={option.disabledReason ?? option.hint}
            disabled={disabled}
            onClick={blocked ? undefined : () => onChange(option.value)}
            onKeyDown={(event) => onKeyDown(event, option.value)}
          >
            {option.label}
          </button>
        );
      })}
    </div>
  );
}
