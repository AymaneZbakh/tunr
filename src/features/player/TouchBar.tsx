// First iPhone test only: the player's controls on Windows are a window of
// their own over the picture, which a phone cannot have. Until the touch
// controls exist, this bar beside the picture says what plays and stops it.
import { useEffect } from "react";
import { Pause, Play, X } from "lucide-react";

import { call } from "@/lib/ipc";
import { isIOS } from "@/lib/platform";
import { IconButton } from "@/ui/Button";
import { PHASE_LABEL } from "./labels";
import { stopPlayback } from "./play";
import { usePlayerStore } from "./playerStore";

export function TouchBar() {
  const { nowPlaying, state, issue } = usePlayerStore();
  // Drawing while the app is in the background is not allowed: playback pauses.
  useEffect(() => {
    if (!isIOS) return;
    const onHide = () => {
      if (document.hidden && usePlayerStore.getState().nowPlaying) {
        void call("player_command", { command: { type: "setPaused", paused: true } }).catch(() => undefined);
      }
    };
    document.addEventListener("visibilitychange", onHide);
    return () => document.removeEventListener("visibilitychange", onHide);
  }, []);
  if (!isIOS || !nowPlaying) return null;
  const phase = state?.phase ?? "idle";
  const failed = nowPlaying.status === "error" || phase === "failed" || issue?.status === "failed";
  const why = (issue?.status === "failed" ? issue.message : null) ?? nowPlaying.error ?? state?.lastError;
  const paused = !!state?.paused;
  return (
    <div role="group" aria-label="Player" className="fixed right-3 bottom-3 z-[70] flex h-14 max-w-[70vw] items-center gap-2 rounded-xl bg-surface px-4 shadow-3">
      <div className="min-w-0 leading-tight">
        <div className="truncate text-sm font-semibold">{nowPlaying.title}</div>
        <div role="status" className="truncate text-xs text-ink-2">
          {failed ? (why ?? "The stream could not be played.") : PHASE_LABEL[phase]}
        </div>
      </div>
      {!failed && (
        <IconButton
          label={paused ? "Play" : "Pause"}
          tooltip={false}
          onClick={() => void call("player_command", { command: { type: "setPaused", paused: !paused } }).catch(() => undefined)}
        >
          {paused ? <Play size={20} /> : <Pause size={20} />}
        </IconButton>
      )}
      <IconButton label="Stop" tooltip={false} onClick={stopPlayback}>
        <X size={20} />
      </IconButton>
    </div>
  );
}
