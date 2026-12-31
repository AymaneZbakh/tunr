import { useEffect, useId, useRef, useState, type ReactNode } from "react";

import { useSmoothWheel } from "@/lib/smoothScroll";
import { createPortal } from "react-dom";
import { X } from "lucide-react";

import { cn } from "./cn";
import { IconButton } from "./Button";

const FOCUSABLE = 'button:not(:disabled), [href], input:not(:disabled), select, textarea, [tabindex]:not([tabindex="-1"])';

/** Modal glass dialog: Esc and backdrop close it, focus is trapped and restored. */
export function Dialog({
  open,
  onClose,
  title,
  description,
  children,
  footer,
  size = "md",
  bare = false,
}: {
  open: boolean;
  onClose: () => void;
  title: string;
  description?: string;
  children: ReactNode;
  footer?: ReactNode;
  size?: "sm" | "md" | "lg";
  /** Content draws its own header (media detail views). */
  bare?: boolean;
}) {
  const panel = useRef<HTMLDivElement>(null);
  const [body, setBody] = useState<HTMLDivElement | null>(null);
  useSmoothWheel(body, "y");
  const titleId = useId();
  const descId = useId();

  useEffect(() => {
    if (!open) return;
    const previous = document.activeElement as HTMLElement | null;
    const first = panel.current?.querySelector<HTMLElement>(FOCUSABLE);
    (first ?? panel.current)?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.preventDefault();
        onClose();
      } else if (e.key === "Tab" && panel.current) {
        const items = [...panel.current.querySelectorAll<HTMLElement>(FOCUSABLE)];
        if (items.length === 0) return;
        const firstEl = items[0];
        const lastEl = items[items.length - 1];
        if (e.shiftKey && document.activeElement === firstEl) {
          e.preventDefault();
          lastEl?.focus();
        } else if (!e.shiftKey && document.activeElement === lastEl) {
          e.preventDefault();
          firstEl?.focus();
        }
      }
    };
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("keydown", onKey);
      previous?.focus();
    };
  }, [open, onClose]);

  if (!open) return null;
  const width = size === "sm" ? "w-[420px]" : size === "lg" ? "w-[760px]" : "w-[560px]";

  return createPortal(
    <div className="fixed inset-0 z-[80] grid place-items-center p-6">
      <div
        className="absolute inset-0 animate-fade-in bg-[rgb(0_0_0/calc(0.25+0.3*var(--shade)))] backdrop-blur-[6px]"
        onClick={onClose}
        aria-hidden
      />
      <div
        ref={panel}
        role="dialog"
        aria-modal="true"
        aria-labelledby={titleId}
        {...(description ? { "aria-describedby": descId } : {})}
        tabIndex={-1}
        className={cn(
          "glass glass-dialog relative flex max-h-[calc(100vh-48px)] max-w-full animate-dialog-in flex-col overflow-hidden rounded-2xl outline-none",
          width,
        )}
      >
        {bare ? (
          <h2 id={titleId} className="sr-only">
            {title}
          </h2>
        ) : (
          <header className="flex items-start gap-4 px-6 pt-5 pb-3">
            <div className="min-w-0 flex-1">
              <h2 id={titleId} className="text-lg font-semibold">
                {title}
              </h2>
              {description && (
                <p id={descId} className="mt-0.5 text-sm text-ink-3">
                  {description}
                </p>
              )}
            </div>
            <IconButton label="Close" size="sm" onClick={onClose} tooltip={false}>
              <X size={16} />
            </IconButton>
          </header>
        )}
        <div ref={setBody} className={cn("min-h-0 flex-1 overflow-y-auto", !bare && "px-6 pb-5")}>
          {children}
        </div>
        {footer && <footer className="flex justify-end gap-2 border-t border-line px-6 py-3.5">{footer}</footer>}
        {bare && (
          <IconButton label="Close" size="sm" onClick={onClose} tooltip={false} className="!absolute top-3 right-3 glass glass-bar">
            <X size={16} />
          </IconButton>
        )}
      </div>
    </div>,
    document.body,
  );
}
