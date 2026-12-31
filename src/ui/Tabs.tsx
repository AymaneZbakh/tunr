import { useLayoutEffect, useRef, useState, type KeyboardEvent, type ReactNode } from "react";

import { cn } from "./cn";
import { HoverSlide } from "./HoverSlide";

export interface TabItem<T extends string> {
  value: T;
  label: string;
  icon?: ReactNode;
  count?: number;
}

/**
 * Primary section tabs: a glass capsule track with a sliding selection pill
 * and a fine gold underline on the active tab. Arrow keys move between tabs.
 * `vertical` stacks them in a list, the gold line beside the active one.
 */
export function SegmentedTabs<T extends string>({
  items,
  value,
  onChange,
  label,
  size = "md",
  className,
  labelClassName,
  vertical = false,
}: {
  items: readonly TabItem<T>[];
  value: T;
  onChange: (value: T) => void;
  label: string;
  size?: "sm" | "md";
  className?: string;
  /** Classes for each tab's text, e.g. to show icons only when space is short (the tab keeps its name). */
  labelClassName?: string;
  vertical?: boolean;
}) {
  const track = useRef<HTMLDivElement>(null);
  const [indicator, setIndicator] = useState<{ left: number; top: number; width: number; height: number } | null>(null);

  useLayoutEffect(() => {
    const measure = () => {
      const t = track.current;
      const el = t?.querySelector<HTMLElement>('[aria-selected="true"]');
      if (el) setIndicator({ left: el.offsetLeft, top: el.offsetTop, width: el.offsetWidth, height: el.offsetHeight });
      // Real overflow only: a fractional width can make scrollWidth exceed clientWidth by 1px.
      t?.toggleAttribute("data-overflow", t.scrollWidth - t.clientWidth > 2);
    };
    measure();
    const ro = new ResizeObserver(measure);
    if (track.current) ro.observe(track.current);
    return () => ro.disconnect();
  }, [value, items]);

  const onKeyDown = (e: KeyboardEvent) => {
    const i = items.findIndex((t) => t.value === value);
    const [forward, back] = vertical ? ["ArrowDown", "ArrowUp"] : ["ArrowRight", "ArrowLeft"];
    const step = e.key === forward ? 1 : e.key === back ? -1 : 0;
    if (!step) return;
    e.preventDefault();
    const next = items[(i + step + items.length) % items.length];
    if (next) {
      onChange(next.value);
      track.current?.querySelector<HTMLElement>(`[data-value="${next.value}"]`)?.focus();
    }
  };

  return (
    <div
      ref={track}
      role="tablist"
      aria-label={label}
      aria-orientation={vertical ? "vertical" : undefined}
      onKeyDown={onKeyDown}
      className={cn("glass glass-bar relative p-1", vertical ? "flex flex-col gap-0.5 rounded-xl" : "inline-flex rounded-full", className)}
    >
      <HoverSlide selector='[role="tab"]' className={cn(vertical ? "rounded-lg" : "rounded-full", "bg-[rgb(var(--rgb-ink)/0.045)]")} />
      {indicator && (
        <span
          aria-hidden
          className={cn(
            "absolute bg-[rgb(var(--rgb-ink)/0.085)] shadow-[inset_0_1px_0_rgb(var(--rgb-ink)/0.09),0_1px_6px_rgb(0_0_0/0.35)] duration-[var(--duration-slow)] ease-[var(--ease-out)]",
            vertical ? "inset-x-1 rounded-lg transition-[top,height]" : "top-1 bottom-1 rounded-full transition-[left,width]",
          )}
          style={vertical ? { top: indicator.top, height: indicator.height } : { left: indicator.left, width: indicator.width }}
        >
          <span className={cn("absolute rounded-full bg-gold", vertical ? "inset-y-1/4 left-0 w-0.5" : "inset-x-1/3 -bottom-0.5 h-0.5")} />
        </span>
      )}
      {items.map((t) => {
        const selected = t.value === value;
        return (
          <button
            key={t.value}
            type="button"
            role="tab"
            data-value={t.value}
            aria-selected={selected}
            aria-label={labelClassName ? t.label : undefined}
            title={labelClassName ? t.label : undefined}
            tabIndex={selected ? 0 : -1}
            onClick={() => onChange(t.value)}
            className={cn(
              "focus-ring relative z-10 inline-flex items-center font-medium whitespace-nowrap",
              "transition-colors duration-[var(--duration-base)]",
              vertical ? "gap-2.5 rounded-lg text-left" : "gap-1.5 rounded-full",
              vertical ? "h-8 px-3 text-sm" : size === "md" ? "h-7 px-3.5 text-sm" : "h-6 px-3 text-xs",
              selected ? "text-ink" : "text-ink-3 hover:text-ink-2",
            )}
          >
            {t.icon && <span className={cn("[&>svg]:size-3.5", selected && "text-gold")}>{t.icon}</span>}
            {labelClassName ? <span className={labelClassName}>{t.label}</span> : t.label}
            {t.count !== undefined && <span className="text-xs text-ink-4 tabular-nums">{t.count}</span>}
          </button>
        );
      })}
    </div>
  );
}
