import { forwardRef, type ButtonHTMLAttributes, type ReactNode } from "react";

import { cn } from "./cn";
import { Tooltip } from "./Tooltip";

type Variant = "primary" | "secondary" | "ghost";
type Size = "sm" | "md";

const VARIANTS: Record<Variant, string> = {
  // Gold is reserved for the one primary action in a view.
  primary: "bg-gold text-bg font-semibold hover:bg-gold-2 shadow-[inset_0_1px_0_rgb(255_255_255/0.25)]",
  secondary: "bg-surface-2/80 text-ink border border-line-2 hover:bg-surface-3 hover:border-[rgb(var(--rgb-ink)/0.18)]",
  ghost: "text-ink-2 hover:text-ink hover:bg-[rgb(var(--rgb-ink)/0.06)]",
};

const SIZES: Record<Size, string> = {
  sm: "h-control-sm px-2.5 text-xs gap-1.5 rounded-sm",
  md: "h-control px-3.5 text-sm gap-2 rounded-md",
};

export interface ButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  variant?: Variant;
  size?: Size;
  icon?: ReactNode;
}

export const Button = forwardRef<HTMLButtonElement, ButtonProps>(function Button(
  { variant = "secondary", size = "md", icon, className, children, type = "button", ...rest },
  ref,
) {
  return (
    <button
      ref={ref}
      type={type}
      className={cn(
        "pressable focus-ring inline-flex shrink-0 items-center justify-center font-medium whitespace-nowrap select-none",
        "disabled:cursor-not-allowed disabled:opacity-45",
        VARIANTS[variant],
        SIZES[size],
        className,
      )}
      {...rest}
    >
      {icon}
      {children}
    </button>
  );
});

export interface IconButtonProps extends ButtonHTMLAttributes<HTMLButtonElement> {
  label: string;
  size?: Size;
  active?: boolean;
  tooltip?: boolean;
  children: ReactNode;
}

export const IconButton = forwardRef<HTMLButtonElement, IconButtonProps>(function IconButton(
  { label, size = "md", active = false, tooltip = true, className, children, type = "button", ...rest },
  ref,
) {
  const button = (
    <button
      ref={ref}
      type={type}
      aria-label={label}
      className={cn(
        "pressable focus-ring relative inline-grid shrink-0 place-items-center rounded-md",
        "disabled:cursor-not-allowed disabled:opacity-45",
        size === "md" ? "size-control" : "size-control-sm rounded-sm",
        active ? "bg-[rgb(var(--rgb-ink)/0.08)] text-ink" : "text-ink-2 hover:bg-[rgb(var(--rgb-ink)/0.06)] hover:text-ink",
        className,
      )}
      {...rest}
    >
      {children}
    </button>
  );
  return tooltip ? <Tooltip label={label}>{button}</Tooltip> : button;
});
