import { forwardRef, type InputHTMLAttributes } from "react";
import { Search, X } from "lucide-react";

import { cn } from "./cn";

export interface SearchFieldProps extends Omit<InputHTMLAttributes<HTMLInputElement>, "size" | "onChange"> {
  value: string;
  onValueChange: (value: string) => void;
  shortcut?: string;
  size?: "sm" | "md";
}

/** Search input with icon, clear button and an optional shortcut hint. */
export const SearchField = forwardRef<HTMLInputElement, SearchFieldProps>(function SearchField(
  { value, onValueChange, shortcut, size = "md", className, ...rest },
  ref,
) {
  return (
    <div
      className={cn(
        "group/search relative flex items-center rounded-md border transition-[border-color,background-color,box-shadow] duration-[var(--duration-base)]",
        "border-line bg-[rgb(var(--rgb-bg)/0.45)] hover:border-line-2",
        "focus-within:border-gold-line focus-within:bg-[rgb(var(--rgb-bg)/0.65)] focus-within:shadow-[0_0_0_3px_rgb(var(--rgb-gold)/0.12)]",
        size === "md" ? "h-9" : "h-control-sm",
        className,
      )}
    >
      <Search
        size={size === "md" ? 15 : 13}
        className="pointer-events-none absolute left-3 text-ink-3 transition-colors group-focus-within/search:text-gold"
      />
      <input
        ref={ref}
        type="search"
        value={value}
        onChange={(e) => onValueChange(e.target.value)}
        className={cn(
          "h-full w-full min-w-0 bg-transparent pr-16 text-ellipsis text-ink outline-none placeholder:text-ink-4 [&::-webkit-search-cancel-button]:hidden",
          size === "md" ? "pl-9 text-sm" : "pl-8 text-xs",
        )}
        {...rest}
      />
      <div className="absolute right-2 flex items-center gap-1">
        {value ? (
          <button
            type="button"
            aria-label="Clear search"
            onClick={() => onValueChange("")}
            className="pressable focus-ring grid size-5 place-items-center rounded-full text-ink-3 hover:bg-[rgb(var(--rgb-ink)/0.08)] hover:text-ink"
          >
            <X size={13} />
          </button>
        ) : (
          shortcut && <Kbd>{shortcut}</Kbd>
        )}
      </div>
    </div>
  );
});

export function Kbd({ children }: { children: string }) {
  return (
    <kbd className="inline-flex h-5 items-center rounded-[5px] border border-line-2 bg-[rgb(var(--rgb-ink)/0.04)] px-1.5 font-sans text-2xs font-medium text-ink-3">
      {children}
    </kbd>
  );
}
