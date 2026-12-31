// A single highlight that glides between the items of a menu, list, tab bar
// or chip bar as the pointer (or keyboard focus) moves, instead of each item
// lighting up independently.
//
// Place <HoverSlide> as the FIRST child of a positioned container. Items are
// found with `selector` and must be positioned (e.g. `relative`) so they
// paint above the highlight. Positions use offset geometry, so CSS transforms
// on the way in (menu open animation, press scale) don't skew them.
import { useCallback, useEffect, useLayoutEffect, useRef, type ReactNode } from "react";

import { cn } from "./cn";

type Mode =
  /** Follows the pointer, and keyboard focus when it is visible. */
  | "pointer"
  /** Follows focus (menus, where hovering also focuses the item). */
  | "focus"
  /** Follows the element matching `activeSelector` (state-driven lists). */
  | "active";

function offsetWithin(item: HTMLElement, host: HTMLElement): { x: number; y: number } | null {
  let x = 0;
  let y = 0;
  let n: HTMLElement | null = item;
  // The host must be positioned, so the offsetParent chain ends at it.
  while (n && n !== host) {
    x += n.offsetLeft;
    y += n.offsetTop;
    n = n.offsetParent as HTMLElement | null;
  }
  return n === host ? { x, y } : null;
}

function isDisabled(el: Element): boolean {
  return el.getAttribute("aria-disabled") === "true" || (el as HTMLButtonElement).disabled === true;
}

export function HoverSlide({
  selector,
  className,
  mode = "pointer",
  activeSelector,
  activeKey,
  target,
  inset = 0,
  children,
}: {
  /** Decoration inside the highlight (e.g. the sidebar's gold marker). */
  children?: ReactNode;
  selector?: string;
  className?: string;
  mode?: Mode;
  activeSelector?: string;
  /** Changes whenever the active item changes (mode "active"). */
  activeKey?: unknown;
  /** Frame this descendant of the item (e.g. a poster's artwork) instead of the whole item. */
  target?: string;
  /** Extra space around the framed box, px (focus-window breathing room). */
  inset?: number;
}) {
  const ref = useRef<HTMLSpanElement>(null);
  const shown = useRef<HTMLElement | null>(null);

  const place = useCallback((item: HTMLElement | null, instant = false) => {
    const el = ref.current;
    const host = el?.parentElement;
    if (!el || !host) return;
    if (!item) {
      if (shown.current) {
        el.style.opacity = "0";
        shown.current = null;
      }
      return;
    }
    const box = (target && item.querySelector<HTMLElement>(target)) || item;
    const pos = offsetWithin(box, host);
    if (!pos) return;
    const appearing = shown.current === null || instant;
    if (appearing) {
      // First appearance: fade in at the item instead of sliding from the last spot.
      el.style.transition = "none";
    }
    el.style.width = `${box.offsetWidth + inset * 2}px`;
    el.style.height = `${box.offsetHeight + inset * 2}px`;
    el.style.transform = `translate3d(${pos.x - inset}px, ${pos.y - inset}px, 0)`;
    if (appearing) {
      void el.offsetWidth; // commit the position before re-enabling transitions
      el.style.transition = "";
    }
    el.style.opacity = "1";
    shown.current = item;
  }, [target, inset]);

  // Layout changes (resize, sidebar collapsing): re-fit to the current item without sliding.
  // The items themselves may have been re-created (the sidebar's compact and full items
  // are different elements), so the active item is looked up again rather than reused,
  // and a hovered item that is gone hides the highlight instead of leaving it stranded.
  useEffect(() => {
    const host = ref.current?.parentElement;
    if (!host) return;
    const ro = new ResizeObserver(() => {
      if (mode === "active" && activeSelector) place(host.querySelector<HTMLElement>(activeSelector), true);
      else if (shown.current?.isConnected) place(shown.current, true);
      else place(null);
    });
    ro.observe(host);
    return () => ro.disconnect();
  }, [place, mode, activeSelector]);

  useEffect(() => {
    const host = ref.current?.parentElement;
    if (!host || mode === "active" || !selector) return;
    const find = (t: EventTarget | null): HTMLElement | null => {
      const n = t instanceof Element ? t.closest<HTMLElement>(selector) : null;
      return n && host.contains(n) ? n : null;
    };
    const onOver = (e: PointerEvent) => {
      if (e.pointerType === "touch") return;
      const item = find(e.target);
      if (!item) return; // over a gap: keep the highlight where it is
      place(isDisabled(item) ? null : item);
    };
    const onLeave = () => {
      const focused = find(document.activeElement);
      place(focused && (mode === "focus" || focused.matches(":focus-visible")) ? focused : null);
    };
    const onFocusIn = (e: FocusEvent) => {
      const item = find(e.target);
      if (item && !isDisabled(item) && (mode === "focus" || item.matches(":focus-visible"))) place(item);
    };
    const onFocusOut = (e: FocusEvent) => {
      if (!host.contains(e.relatedTarget as Node | null) && !host.matches(":hover")) place(null);
    };
    host.addEventListener("pointerover", onOver);
    host.addEventListener("pointerleave", onLeave);
    host.addEventListener("focusin", onFocusIn);
    host.addEventListener("focusout", onFocusOut);
    return () => {
      host.removeEventListener("pointerover", onOver);
      host.removeEventListener("pointerleave", onLeave);
      host.removeEventListener("focusin", onFocusIn);
      host.removeEventListener("focusout", onFocusOut);
    };
  }, [selector, mode, place]);

  useLayoutEffect(() => {
    if (mode !== "active" || !activeSelector) return;
    const host = ref.current?.parentElement;
    place(host?.querySelector<HTMLElement>(activeSelector) ?? null);
  }, [mode, activeSelector, activeKey, place]);

  return (
    <span
      ref={ref}
      aria-hidden
      className={cn(
        "slide-motion pointer-events-none absolute top-0 left-0 opacity-0 will-change-transform",
        className,
      )}
    >
      {children}
    </span>
  );
}
