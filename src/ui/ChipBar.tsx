import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";

import { smoothScroller, useSmoothWheel } from "@/lib/smoothScroll";
import { cn } from "./cn";
import { HoverSlide } from "./HoverSlide";

/** Secondary filter: a single selectable chip. */
export function FilterChip({
  selected,
  onClick,
  children,
  count,
  icon,
}: {
  selected: boolean;
  onClick: () => void;
  children: ReactNode;
  count?: number;
  icon?: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-pressed={selected}
      onClick={onClick}
      data-chip
      className={cn(
        "pressable focus-ring relative inline-flex h-7 shrink-0 items-center gap-1.5 rounded-full border px-3 text-xs font-medium whitespace-nowrap",
        selected ? "border-gold-line bg-gold-soft text-gold" : "border-line text-ink-2 hover:border-line-2 hover:text-ink",
      )}
    >
      {icon && <span className="[&>svg]:size-3.5">{icon}</span>}
      {children}
      {count !== undefined && (
        <span className={cn("tabular-nums", selected ? "text-gold/75" : "text-ink-4")}>{count}</span>
      )}
    </button>
  );
}

/**
 * Horizontally scrolling row of chips. The mouse wheel scrolls it sideways
 * (eased) until it reaches an end; edge fades and paging buttons appear only
 * when the row overflows; a highlight glides between chips on hover.
 */
export function ChipBar({ children, label, className }: { children: ReactNode; label: string; className?: string }) {
  const row = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ start: false, end: false });
  useSmoothWheel(row, "x-from-y");

  const measure = useCallback(() => {
    const el = row.current;
    if (!el) return;
    const start = el.scrollLeft > 2;
    const end = el.scrollLeft + el.clientWidth < el.scrollWidth - 2;
    setEdges((p) => (p.start === start && p.end === end ? p : { start, end }));
  }, []);

  useEffect(() => {
    measure();
    const el = row.current;
    if (!el) return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    el.addEventListener("scroll", measure, { passive: true });
    return () => {
      ro.disconnect();
      el.removeEventListener("scroll", measure);
    };
  }, [measure, children]);

  const page = (dir: 1 | -1) => {
    const el = row.current;
    if (el) smoothScroller(el).by(dir * el.clientWidth * 0.7, 0);
  };
  const fade = `linear-gradient(to right, ${edges.start ? "transparent, #000 48px" : "#000"}, ${edges.end ? "#000 calc(100% - 48px), transparent" : "#000"})`;

  return (
    <div className={cn("group/chips relative min-w-0", className)}>
      <div
        ref={row}
        role="toolbar"
        aria-label={label}
        className="scrollbar-none relative flex items-center gap-1.5 overflow-x-auto py-0.5"
        style={{ maskImage: fade }}
      >
        <HoverSlide selector="[data-chip]" className="rounded-full bg-[rgb(var(--rgb-ink)/0.06)]" />
        {children}
      </div>
      {edges.start && (
        <ScrollButton side="start" onClick={() => page(-1)}>
          <ChevronLeft size={14} />
        </ScrollButton>
      )}
      {edges.end && (
        <ScrollButton side="end" onClick={() => page(1)}>
          <ChevronRight size={14} />
        </ScrollButton>
      )}
    </div>
  );
}

function ScrollButton({ side, onClick, children }: { side: "start" | "end"; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      tabIndex={-1}
      aria-hidden
      onClick={onClick}
      className={cn(
        "glass glass-menu pressable absolute top-1/2 grid size-6 -translate-y-1/2 place-items-center rounded-full text-ink-2 opacity-0 group-hover/chips:opacity-100 hover:text-ink",
        side === "start" ? "left-0" : "right-0",
      )}
    >
      {children}
    </button>
  );
}
