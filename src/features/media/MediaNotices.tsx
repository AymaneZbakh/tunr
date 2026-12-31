import { CircleAlert, CircleCheck, X } from "lucide-react";

import { IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { useNotices } from "./mediaData";

/** Confirmations and errors for recording and download actions. */
export function MediaNotices() {
  const { notices, dismiss } = useNotices();
  if (notices.length === 0) return null;
  return (
    <div data-occludes-video className="pointer-events-none fixed right-5 bottom-5 z-[70] flex w-[360px] flex-col gap-2" aria-live="polite">
      {notices.map((n) => (
        <div
          key={n.id}
          role={n.tone === "error" ? "alert" : "status"}
          className="glass pointer-events-auto flex animate-fade-in items-start gap-2.5 rounded-xl px-3.5 py-3 text-sm shadow-[0_12px_32px_rgb(0_0_0/0.35)]"
        >
          <span className={cn("mt-px shrink-0", n.tone === "error" ? "text-ink-2" : "text-gold")}>
            {n.tone === "error" ? <CircleAlert size={16} /> : <CircleCheck size={16} />}
          </span>
          <p className="min-w-0 flex-1 leading-snug">{n.text}</p>
          <IconButton label="Dismiss" size="sm" onClick={() => dismiss(n.id)} className="-my-1 -mr-1.5">
            <X size={13} />
          </IconButton>
        </div>
      ))}
    </div>
  );
}
