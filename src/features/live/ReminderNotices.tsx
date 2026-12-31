// Programme reminders: a notice shortly before a programme you asked to be
// reminded of starts, with a shortcut to watch the channel.
import { useEffect, useMemo, useState } from "react";
import { BellRing, Play, X } from "lucide-react";

import { useNav } from "@/app/navStore";
import { playItem } from "@/features/player/play";
import { formatClock } from "@/lib/format";
import { Button, IconButton } from "@/ui/Button";
import { useReminders } from "./liveData";

/** How long before the start a reminder shows. */
const LEAD_MS = 60_000;
/** Reminders for programmes that started longer ago than this are not shown. */
const LATE_MS = 10 * 60_000;

export function ReminderNotices() {
  const reminders = useReminders().data ?? [];
  const reveal = useNav((s) => s.reveal);
  const [dismissed, setDismissed] = useState<Set<number>>(() => new Set());
  const [now, setNow] = useState(() => Date.now());

  // Wake up exactly when the next reminder becomes due.
  useEffect(() => {
    const upcoming = reminders.map((r) => r.startMs - LEAD_MS).filter((t) => t > now);
    const next = Math.min(...upcoming, now + 60_000);
    const id = window.setTimeout(() => setNow(Date.now()), Math.max(500, next - Date.now()));
    return () => window.clearTimeout(id);
  }, [reminders, now]);

  const due = useMemo(
    () => reminders.filter((r) => !dismissed.has(r.id) && r.startMs - LEAD_MS <= now && r.startMs > now - LATE_MS && r.endMs > now),
    [reminders, dismissed, now],
  );
  if (due.length === 0) return null;
  const dismiss = (id: number) => setDismissed((d) => new Set(d).add(id));

  return (
    <div data-occludes-video className="pointer-events-none fixed bottom-5 left-1/2 z-[70] flex w-[380px] -translate-x-1/2 flex-col gap-2">
      {due.slice(0, 3).map((r) => (
        <div key={r.id} role="alert" className="glass pointer-events-auto flex items-start gap-3 rounded-xl p-3.5 shadow-[0_18px_40px_-18px_rgb(0_0_0/0.9)]">
          <BellRing size={18} className="mt-0.5 shrink-0 text-gold" />
          <div className="min-w-0 flex-1">
            <div className="text-2xs font-semibold text-gold">
              {r.startMs <= now ? "Started" : "Starting"} at {formatClock(r.startMs)} · {r.channelName}
            </div>
            <div className="mt-0.5 truncate text-sm font-semibold">{r.title}</div>
            <Button
              size="sm"
              variant="primary"
              className="mt-2"
              icon={<Play size={12} fill="currentColor" />}
              onClick={() => {
                dismiss(r.id);
                reveal({ kind: "channel", id: `c${r.channelId}` });
                void playItem({ kind: "channel", id: r.channelId }, r.channelName, true);
              }}
            >
              Watch
            </Button>
          </div>
          <IconButton size="sm" label="Dismiss reminder" onClick={() => dismiss(r.id)}>
            <X size={14} />
          </IconButton>
        </div>
      ))}
    </div>
  );
}
