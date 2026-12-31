// Anchored floating surfaces: popovers, dropdown menus, context menus.
// Rendered in a portal with fixed positioning so scroll containers never clip them.
import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type KeyboardEvent as ReactKeyboardEvent,
  type ReactNode,
  type Ref,
} from "react";
import { createPortal } from "react-dom";
import { Check } from "lucide-react";

import { cn } from "./cn";
import { HoverSlide } from "./HoverSlide";

export type Anchor = HTMLElement | { x: number; y: number };
type Placement = "bottom-start" | "bottom-end";

const GAP = 6;
const MARGIN = 8;

function anchorRect(anchor: Anchor): DOMRect {
  return anchor instanceof HTMLElement ? anchor.getBoundingClientRect() : new DOMRect(anchor.x, anchor.y, 0, 0);
}

export function Popover({
  anchor,
  open,
  onClose,
  placement = "bottom-start",
  className,
  width,
  children,
  role,
  label,
}: {
  anchor: Anchor | null;
  open: boolean;
  onClose: () => void;
  placement?: Placement;
  className?: string;
  width?: number;
  children: ReactNode;
  role?: "menu" | "dialog" | "listbox";
  label?: string;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const [pos, setPos] = useState<{ left: number; top: number } | null>(null);

  useLayoutEffect(() => {
    if (!open || !anchor || !panel.current) {
      setPos(null);
      return;
    }
    const a = anchorRect(anchor);
    const p = panel.current.getBoundingClientRect();
    let left = placement === "bottom-end" ? a.right - p.width : a.left;
    let top = a.bottom + GAP;
    if (top + p.height > window.innerHeight - MARGIN) top = Math.max(MARGIN, a.top - GAP - p.height);
    left = Math.min(Math.max(MARGIN, left), window.innerWidth - p.width - MARGIN);
    setPos({ left, top });
  }, [open, anchor, placement]);

  useEffect(() => {
    if (!open) return;
    const onPointer = (e: PointerEvent) => {
      const t = e.target as Node;
      if (panel.current?.contains(t)) return;
      if (anchor instanceof HTMLElement && anchor.contains(t)) return;
      onClose();
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        onClose();
        if (anchor instanceof HTMLElement) anchor.focus();
      }
    };
    window.addEventListener("pointerdown", onPointer, true);
    window.addEventListener("keydown", onKey, true);
    window.addEventListener("resize", onClose);
    window.addEventListener("blur", onClose);
    return () => {
      window.removeEventListener("pointerdown", onPointer, true);
      window.removeEventListener("keydown", onKey, true);
      window.removeEventListener("resize", onClose);
      window.removeEventListener("blur", onClose);
    };
  }, [open, anchor, onClose]);

  if (!open || !anchor) return null;
  return createPortal(
    <div
      ref={panel}
      role={role}
      aria-label={label}
      className={cn(
        "glass glass-menu fixed z-[90] rounded-lg p-1.5",
        pos ? "animate-menu-in" : "invisible",
        placement === "bottom-end" ? "origin-top-right" : "origin-top-left",
        className,
      )}
      style={{ left: pos?.left ?? 0, top: pos?.top ?? 0, ...(width ? { width } : {}) }}
    >
      {children}
    </div>,
    document.body,
  );
}

/* ---------------------------------------------------------------- Menu */

function focusItem(container: HTMLElement, dir: 1 | -1 | "first" | "last") {
  const items = [...container.querySelectorAll<HTMLElement>('[role^="menuitem"]:not([aria-disabled="true"])')];
  if (items.length === 0) return;
  const current = items.indexOf(document.activeElement as HTMLElement);
  let next = 0;
  if (dir === "first") next = 0;
  else if (dir === "last") next = items.length - 1;
  else next = current === -1 ? 0 : (current + dir + items.length) % items.length;
  items[next]?.focus();
}

/** Keyboard-navigable list of menu items (arrows, Home/End). Focuses the first item on mount. */
export function MenuList({ children, className }: { children: ReactNode; className?: string }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (ref.current) focusItem(ref.current, "first");
  }, []);
  const onKeyDown = (e: ReactKeyboardEvent<HTMLDivElement>) => {
    if (!ref.current) return;
    const map: Record<string, 1 | -1 | "first" | "last"> = { ArrowDown: 1, ArrowUp: -1, Home: "first", End: "last" };
    const dir = map[e.key];
    if (dir !== undefined) {
      e.preventDefault();
      focusItem(ref.current, dir);
    }
  };
  return (
    <div ref={ref} onKeyDown={onKeyDown} className={cn("relative flex flex-col gap-px", className)}>
      <HoverSlide mode="focus" selector='[role^="menuitem"]' className="rounded-sm bg-[rgb(var(--rgb-ink)/0.075)]" />
      {children}
    </div>
  );
}

export function MenuItem({
  icon,
  children,
  hint,
  onSelect,
  disabled = false,
  checked,
}: {
  icon?: ReactNode;
  children: ReactNode;
  hint?: ReactNode;
  onSelect?: () => void;
  disabled?: boolean;
  checked?: boolean;
}) {
  const radio = checked !== undefined;
  return (
    <div
      role={radio ? "menuitemradio" : "menuitem"}
      aria-checked={radio ? checked : undefined}
      aria-disabled={disabled || undefined}
      tabIndex={-1}
      onClick={() => !disabled && onSelect?.()}
      onKeyDown={(e) => {
        if ((e.key === "Enter" || e.key === " ") && !disabled) {
          e.preventDefault();
          onSelect?.();
        }
      }}
      onMouseMove={(e) => !disabled && e.currentTarget.focus()}
      className={cn(
        "relative flex h-8 cursor-default items-center gap-2.5 rounded-sm px-2.5 text-sm outline-none select-none",
        "transition-colors duration-[var(--duration-fast)]",
        disabled ? "text-ink-4" : "text-ink-2 focus:text-ink",
      )}
    >
      {radio ? (
        <span className="grid w-4 place-items-center text-gold">{checked && <Check size={14} strokeWidth={2.25} />}</span>
      ) : (
        icon && <span className="grid w-4 place-items-center text-ink-3 [&>svg]:size-[15px]">{icon}</span>
      )}
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {hint && <span className="text-xs text-ink-4">{hint}</span>}
    </div>
  );
}

export function MenuSeparator() {
  return <div role="separator" className="mx-1.5 my-1 h-px bg-line" />;
}

export function MenuLabel({ children }: { children: ReactNode }) {
  return <div className="px-2.5 pt-1.5 pb-1 text-2xs font-semibold text-ink-4">{children}</div>;
}

/* ------------------------------------------------------- Menu button */

export interface TriggerProps {
  ref: Ref<HTMLButtonElement>;
  onClick: () => void;
  "aria-expanded": boolean;
  "aria-haspopup": "menu";
}

/** A trigger that opens a dropdown menu. `children` receives `close`. */
export function MenuButton({
  trigger,
  children,
  placement,
  width = 220,
  label,
}: {
  trigger: (props: TriggerProps) => ReactNode;
  children: (close: () => void) => ReactNode;
  placement?: Placement;
  width?: number;
  label?: string;
}) {
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  const [open, setOpen] = useState(false);
  const close = useCallback(() => setOpen(false), []);
  return (
    <>
      {trigger({ ref: setAnchor, onClick: () => setOpen((o) => !o), "aria-expanded": open, "aria-haspopup": "menu" })}
      <Popover
        anchor={anchor}
        open={open}
        onClose={close}
        width={width}
        role="menu"
        {...(placement ? { placement } : {})}
        {...(label ? { label } : {})}
      >
        <MenuList>{children(close)}</MenuList>
      </Popover>
    </>
  );
}

/* ------------------------------------------------------ Context menu */

export function useContextMenu() {
  const [at, setAt] = useState<{ x: number; y: number } | null>(null);
  const close = useCallback(() => setAt(null), []);
  const onContextMenu = useCallback((e: { preventDefault: () => void; clientX: number; clientY: number }) => {
    e.preventDefault();
    setAt({ x: e.clientX, y: e.clientY });
  }, []);
  return { at, close, onContextMenu };
}

export function ContextMenu({
  at,
  onClose,
  children,
  label,
}: {
  at: { x: number; y: number } | null;
  onClose: () => void;
  children: ReactNode;
  label: string;
}) {
  return (
    <Popover anchor={at} open={at !== null} onClose={onClose} width={220} role="menu" label={label}>
      <MenuList>{children}</MenuList>
    </Popover>
  );
}
