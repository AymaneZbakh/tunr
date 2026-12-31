import type { ReactNode } from "react";

import { cn } from "./cn";

export function EmptyState({
  icon,
  title,
  children,
  actions,
  compact = false,
  className,
}: {
  icon: ReactNode;
  title: string;
  children?: ReactNode;
  actions?: ReactNode;
  compact?: boolean;
  className?: string;
}) {
  return (
    <div className={cn("flex flex-col items-center text-center", compact ? "gap-2 py-8" : "gap-3 py-16", className)}>
      <div
        className={cn(
          "glass glass-bar grid place-items-center rounded-full text-gold [&>svg]:stroke-[1.6]",
          compact ? "size-10 [&>svg]:size-[18px]" : "size-14 [&>svg]:size-6",
        )}
      >
        {icon}
      </div>
      <h3 className={cn("font-semibold", compact ? "text-base" : "text-lg")}>{title}</h3>
      {children && <p className="max-w-[46ch] text-sm text-ink-3">{children}</p>}
      {actions && <div className="mt-1 flex gap-2">{actions}</div>}
    </div>
  );
}

type BadgeTone = "neutral" | "gold" | "outline";

export function Badge({ children, tone = "neutral", className }: { children: ReactNode; tone?: BadgeTone; className?: string }) {
  return (
    <span
      className={cn(
        "inline-flex h-[18px] shrink-0 items-center gap-1 rounded-[5px] px-1.5 text-2xs leading-none font-semibold",
        tone === "neutral" && "bg-[rgb(var(--rgb-ink)/0.08)] text-ink-2",
        tone === "gold" && "bg-gold-soft text-gold",
        tone === "outline" && "border border-line-2 text-ink-3",
        className,
      )}
    >
      {children}
    </span>
  );
}

/** A soft bar holding the place of text that is still loading. */
export function Placeholder({ className }: { className?: string }) {
  return <span aria-hidden className={cn("block animate-pulse rounded bg-[rgb(var(--rgb-ink)/0.07)]", className)} />;
}

export function ProgressBar({ value, className }: { value: number; className?: string }) {
  const pct = Math.round(Math.min(1, Math.max(0, value)) * 100);
  return (
    <div
      role="progressbar"
      aria-valuenow={pct}
      aria-valuemin={0}
      aria-valuemax={100}
      className={cn("h-[3px] overflow-hidden rounded-full bg-[rgb(var(--rgb-ink)/0.12)]", className)}
    >
      <div className="h-full rounded-full bg-gold" style={{ width: `${pct}%` }} />
    </div>
  );
}

export function Switch({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn(
        "focus-ring relative h-5 w-9 shrink-0 rounded-full border transition-colors duration-[var(--duration-base)]",
        "disabled:cursor-not-allowed disabled:opacity-45",
        checked ? "border-gold-line bg-gold/85" : "border-line-2 bg-[rgb(var(--rgb-ink)/0.08)]",
      )}
    >
      <span
        className={cn(
          "absolute top-1/2 left-0.5 size-3.5 -translate-y-1/2 rounded-full shadow-[0_1px_3px_rgb(0_0_0/0.45)] transition-transform duration-[var(--duration-base)] ease-[var(--ease-out)]",
          checked ? "translate-x-4 bg-bg" : "bg-ink-2",
        )}
      />
    </button>
  );
}

/** A row in a settings-style list: label + description on the left, control on the right. */
export function FieldRow({ label, description, children }: { label: string; description?: string; children: ReactNode }) {
  return (
    <div className="flex items-center justify-between gap-6 py-3.5 not-last:border-b not-last:border-line">
      <div className="min-w-0">
        <div className="text-sm font-medium">{label}</div>
        {description && <div className="mt-0.5 text-xs text-ink-3">{description}</div>}
      </div>
      <div className="flex shrink-0 items-center gap-3">{children}</div>
    </div>
  );
}

export function Card({ children, className }: { children: ReactNode; className?: string }) {
  return <div className={cn("panel rounded-xl", className)}>{children}</div>;
}

export function Divider({ className }: { className?: string }) {
  return <div role="separator" className={cn("h-px bg-line", className)} />;
}

export function LiveDot({ className }: { className?: string }) {
  return (
    <span className={cn("relative inline-flex size-1.5", className)} aria-hidden>
      <span className="absolute inset-0 animate-ping rounded-full bg-gold/60 [animation-duration:2.4s]" />
      <span className="relative size-1.5 rounded-full bg-gold" />
    </span>
  );
}
