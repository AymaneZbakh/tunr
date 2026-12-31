// Asks before closing TUNR when that would cost a recording. The backend
// holds the close back and asks; nothing to lose closes at once.
import { useCallback, useEffect, useState } from "react";
import { listen } from "@tauri-apps/api/event";

import type { CloseWarning } from "@/bindings/CloseWarning";
import { call, isTauri } from "@/lib/ipc";
import { formatClock } from "@/lib/format";
import { Button } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { applyLayout } from "@/features/player/layout";
import { usePlayerStore } from "@/features/player/playerStore";

const CLOSE_ASK_EVENT = "app://confirm-close";

const answer = (a: "shown" | "close" | "keep") => void call("app_close_answer", { answer: a }).catch(() => undefined);

export function closeText(w: CloseWarning): { title: string; lines: string[] } {
  const lines: string[] = [];
  if (w.recording.length === 1) lines.push(`“${w.recording[0]}” is being recorded. Closing TUNR stops it.`);
  else if (w.recording.length > 1) lines.push(`${w.recording.length} recordings are running. Closing TUNR stops them.`);
  if (w.upcoming > 0) {
    const more = w.upcoming > 1 ? ` (and ${w.upcoming - 1} more)` : "";
    const at = w.nextStartMs != null ? ` at ${formatClock(w.nextStartMs)}` : "";
    lines.push(`“${w.nextTitle ?? "A recording"}” is due to record${at}${more}. It will be missed unless TUNR is open.`);
  }
  return { title: w.recording.length > 0 ? "Stop recording and close?" : "Close before your recording?", lines };
}

export function CloseGuard() {
  const [warning, setWarning] = useState<CloseWarning | null>(null);

  useEffect(() => {
    if (!isTauri()) return;
    const off = listen<CloseWarning>(CLOSE_ASK_EVENT, (e) => {
      // A floating or screen-filling player would hide the question.
      const player = usePlayerStore.getState();
      if (player.pip) applyLayout("pip");
      else {
        if (player.fill) player.setFill(false);
        if (player.fullscreen) applyLayout("fullscreen");
      }
      setWarning(e.payload);
      answer("shown");
    });
    return () => void off.then((f) => f());
  }, []);

  const keep = useCallback(() => {
    setWarning(null);
    answer("keep");
  }, []);
  if (!warning) return null;
  const { title, lines } = closeText(warning);

  return (
    <Dialog
      open
      onClose={keep}
      title={title}
      size="sm"
      footer={
        <>
          <Button onClick={() => answer("close")}>{warning.recording.length > 0 ? "Stop and close" : "Close anyway"}</Button>
          <Button variant="primary" onClick={keep}>
            Keep TUNR open
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-2 text-sm text-ink-2">
        {lines.map((l) => (
          <p key={l}>{l}</p>
        ))}
      </div>
    </Dialog>
  );
}
