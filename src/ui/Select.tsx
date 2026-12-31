import type { ReactNode } from "react";
import { ChevronDown } from "lucide-react";

import { cn } from "./cn";
import { MenuButton, MenuItem, MenuLabel } from "./Popover";

export interface SelectOption<T extends string> {
  value: T;
  label: string;
}

/** Compact dropdown selector (sorting, view options). */
export function Select<T extends string>({
  value,
  options,
  onChange,
  label,
  icon,
  menuLabel,
  labelClassName,
  className,
}: {
  value: T;
  options: readonly SelectOption<T>[];
  onChange: (value: T) => void;
  label: string;
  icon?: ReactNode;
  menuLabel?: string;
  /** Classes for the "Sort"/"Day" word, e.g. to drop it when the toolbar is narrow. */
  labelClassName?: string;
  /** Classes for the button, e.g. a max width: a long value is cut with an ellipsis (shown in full on hover). */
  className?: string | undefined;
}) {
  const current = options.find((o) => o.value === value);
  return (
    <MenuButton
      width={200}
      placement="bottom-end"
      label={label}
      trigger={(props) => (
        <button
          {...props}
          type="button"
          aria-label={`${label}: ${current?.label ?? ""}`}
          title={current?.label}
          className={cn(
            "pressable focus-ring inline-flex h-control-sm max-w-full min-w-0 items-center gap-1.5 rounded-sm px-2.5 text-xs whitespace-nowrap",
            "border border-line text-ink-2 hover:border-line-2 hover:text-ink",
            props["aria-expanded"] && "border-line-2 bg-[rgb(var(--rgb-ink)/0.05)] text-ink",
            className,
          )}
        >
          {icon && <span className="shrink-0 text-ink-3 [&>svg]:size-3.5">{icon}</span>}
          <span className={cn("shrink-0 text-ink-3", labelClassName)}>{label}</span>
          <span className="min-w-0 truncate font-semibold text-ink">{current?.label}</span>
          <ChevronDown size={13} className="shrink-0 text-ink-3" />
        </button>
      )}
    >
      {(close) => (
        <>
          {menuLabel && <MenuLabel>{menuLabel}</MenuLabel>}
          {options.map((o) => (
            <MenuItem
              key={o.value}
              checked={o.value === value}
              onSelect={() => {
                onChange(o.value);
                close();
              }}
            >
              {o.label}
            </MenuItem>
          ))}
        </>
      )}
    </MenuButton>
  );
}
