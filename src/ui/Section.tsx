import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { ChevronLeft, ChevronRight } from "lucide-react";

import { smoothScroller, useSmoothWheel } from "@/lib/smoothScroll";
import { cn } from "./cn";

/**
 * Intro row at the top of a screen. The toolbar already names the section,
 * so this carries a description and actions; `title` is for sub-pages only.
 */
export function PageHeader({
  title,
  subtitle,
  actions,
  className,
}: {
  title?: string;
  subtitle?: ReactNode;
  actions?: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("flex min-h-control flex-wrap items-center justify-between gap-x-6 gap-y-3", className)}>
      <div className="min-w-0">
        {title && <h2 className="text-xl font-semibold tracking-[-0.01em]">{title}</h2>}
        {subtitle && <p className={cn("text-sm", title ? "mt-0.5 text-ink-3" : "text-ink-2")}>{subtitle}</p>}
      </div>
      {actions && <div className="flex items-center gap-2">{actions}</div>}
    </div>
  );
}

/** Content section: heading, short subtitle, optional action. */
export function Section({
  title,
  subtitle,
  action,
  children,
  className,
}: {
  title: string;
  subtitle?: string;
  action?: ReactNode;
  children: ReactNode;
  className?: string;
}) {
  return (
    <section className={cn("min-w-0", className)}>
      <div className="mb-3 flex items-end justify-between gap-4">
        <div className="min-w-0">
          <h2 className="text-lg font-semibold tracking-[-0.005em]">{title}</h2>
          {subtitle && <p className="text-xs text-ink-3">{subtitle}</p>}
        </div>
        {action}
      </div>
      {children}
    </section>
  );
}

/** Text-style action next to a section heading ("See all"). */
export function SectionLink({ onClick, children }: { onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      onClick={onClick}
      className="pressable focus-ring group inline-flex items-center gap-0.5 rounded-xs text-xs font-semibold text-ink-3 hover:text-gold"
    >
      {children}
      <ChevronRight size={14} className="transition-transform duration-[var(--duration-base)] group-hover:translate-x-0.5" />
    </button>
  );
}

/** Horizontal media rail with hover-revealed paging buttons. */
export function Rail({ children, label, itemWidth = 152 }: { children: ReactNode; label: string; itemWidth?: number }) {
  const row = useRef<HTMLDivElement>(null);
  const [edges, setEdges] = useState({ start: false, end: false });
  const measure = useCallback(() => {
    const el = row.current;
    if (!el) return;
    const start = el.scrollLeft > 4;
    const end = el.scrollLeft + el.clientWidth < el.scrollWidth - 4;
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
  // Vertical wheel keeps scrolling the page; trackpad swipes and Shift + wheel move the rail.
  useSmoothWheel(row, "x");
  const page = (dir: 1 | -1) => {
    const el = row.current;
    if (el) smoothScroller(el).by(dir * (el.clientWidth - itemWidth), 0);
  };

  return (
    <div className="group/rail relative">
      <div
        ref={row}
        role="list"
        aria-label={label}
        // Sideways only: with overflow-x alone, content a few pixels too tall (the
        // Top 10 numbers) makes the row scroll vertically and steal the page wheel.
        className="scrollbar-none -mx-1 flex gap-3.5 overflow-x-auto overflow-y-hidden px-1 pt-1 pb-2"
      >
        {children}
      </div>
      {edges.start && <RailButton side="start" onClick={() => page(-1)} />}
      {edges.end && <RailButton side="end" onClick={() => page(1)} />}
    </div>
  );
}

function RailButton({ side, onClick }: { side: "start" | "end"; onClick: () => void }) {
  return (
    <button
      type="button"
      tabIndex={-1}
      aria-hidden
      onClick={onClick}
      className={cn(
        "glass glass-menu pressable absolute top-[38%] z-10 grid size-9 -translate-y-1/2 place-items-center rounded-full text-ink opacity-0 transition-opacity group-hover/rail:opacity-100",
        side === "start" ? "-left-3" : "-right-3",
      )}
    >
      {side === "start" ? <ChevronLeft size={18} /> : <ChevronRight size={18} />}
    </button>
  );
}
