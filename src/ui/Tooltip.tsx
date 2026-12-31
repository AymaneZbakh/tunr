import { cloneElement, useCallback, useId, useRef, useState, type ReactElement, type Ref } from "react";
import { createPortal } from "react-dom";

type Side = "top" | "bottom" | "right";

interface TriggerProps {
  ref?: Ref<HTMLElement>;
  onMouseEnter?: () => void;
  onMouseLeave?: () => void;
  onFocus?: () => void;
  onBlur?: () => void;
  "aria-describedby"?: string;
}

/** Small glass label shown after a short hover delay, or immediately on keyboard focus. */
export function Tooltip({
  label,
  side = "bottom",
  disabled = false,
  children,
}: {
  label: string;
  side?: Side;
  disabled?: boolean;
  children: ReactElement<TriggerProps>;
}) {
  const id = useId();
  const anchor = useRef<HTMLElement | null>(null);
  const timer = useRef<number | undefined>(undefined);
  const [pos, setPos] = useState<{ x: number; y: number } | null>(null);

  const show = (delay: number) => {
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => {
      const r = anchor.current?.getBoundingClientRect();
      if (!r) return;
      if (side === "right") setPos({ x: r.right + 10, y: r.top + r.height / 2 });
      else if (side === "top") setPos({ x: r.left + r.width / 2, y: r.top - 8 });
      else setPos({ x: r.left + r.width / 2, y: r.bottom + 8 });
    }, delay);
  };
  const hide = () => {
    window.clearTimeout(timer.current);
    setPos(null);
  };

  // The trigger may have a ref of its own (a menu button's anchor): keep both.
  const own = children.props.ref;
  const ref = useCallback(
    (node: HTMLElement | null) => {
      anchor.current = node;
      if (typeof own === "function") own(node);
      else if (own) own.current = node;
    },
    [own],
  );

  const trigger = cloneElement(children, {
    ref,
    onMouseEnter: () => !disabled && show(450),
    onMouseLeave: hide,
    onFocus: () => !disabled && anchor.current?.matches(":focus-visible") && show(0),
    onBlur: hide,
    ...(pos ? { "aria-describedby": id } : {}),
  });

  const transform =
    side === "right" ? "translate(0, -50%)" : side === "top" ? "translate(-50%, -100%)" : "translate(-50%, 0)";

  return (
    <>
      {trigger}
      {pos &&
        !disabled &&
        createPortal(
          <div
            id={id}
            role="tooltip"
            className="glass glass-menu pointer-events-none fixed z-[100] animate-fade-in rounded-sm px-2 py-1 text-xs font-medium whitespace-nowrap text-ink"
            style={{ left: pos.x, top: pos.y, transform }}
          >
            {label}
          </div>,
          document.body,
        )}
    </>
  );
}
