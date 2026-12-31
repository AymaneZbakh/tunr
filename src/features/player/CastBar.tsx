// The remote control while something plays on a TV: what and where, the
// timeline, volume, taking it back here, and stopping.
import { useEffect, useState } from "react";
import { Cast, LoaderCircle, MonitorPlay, Pause, Play, Volume2, X } from "lucide-react";

import type { CastCommand } from "@/bindings/CastCommand";
import { call } from "@/lib/ipc";
import { IconButton } from "@/ui/Button";
import { playHere } from "./cast";
import { formatTime } from "./labels";
import { describeError, stopPlayback } from "./play";
import { usePlayerStore } from "./playerStore";

const fill = (part: number) => ({ "--fill": `${Math.min(100, Math.max(0, part * 100))}%` }) as React.CSSProperties;

/** A slider that follows `value`, except while it is being moved. */
function Slider({
  label,
  value,
  max,
  onChange,
  className,
}: {
  label: string;
  value: number;
  max: number;
  onChange: (v: number) => void;
  className: string;
}) {
  const [held, setHeld] = useState<number | null>(null);
  const shown = held ?? value;
  const commit = () => {
    if (held !== null) onChange(held);
    setHeld(null);
  };
  return (
    <input
      type="range"
      aria-label={label}
      min={0}
      max={max}
      step="any"
      value={shown}
      onChange={(e) => setHeld(Number(e.target.value))}
      onPointerUp={commit}
      onKeyUp={commit}
      onBlur={commit}
      style={fill(max > 0 ? shown / max : 0)}
      className={className}
    />
  );
}

export function CastBar() {
  const cast = usePlayerStore((s) => s.cast);
  const [error, setError] = useState<string | null>(null);
  const active = !!cast;
  useEffect(() => setError(null), [active]);
  if (!cast) return null;
  const send = (command: CastCommand) => {
    setError(null);
    void call("cast_command", { command }).catch((e: unknown) => setError(describeError(e)));
  };
  const connecting = cast.phase === "connecting";
  return (
    <section
      aria-label="Playing on a TV"
      className="panel fixed bottom-4 left-1/2 z-50 flex w-[min(620px,calc(100vw-32px))] -translate-x-1/2 animate-fade-in flex-col gap-1 rounded-xl px-4 py-3"
    >
      <div className="flex items-center gap-3">
        {connecting ? <LoaderCircle size={18} className="shrink-0 animate-spin text-gold" /> : <Cast size={18} className="shrink-0 text-gold" />}
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-semibold">{cast.title}</div>
          <div role="status" className="truncate text-xs text-ink-3">
            {error ?? `${connecting ? "Connecting to" : cast.phase === "paused" ? "Paused on" : "Playing on"} ${cast.device}`}
          </div>
        </div>
        {!connecting && (
          <IconButton label={cast.phase === "paused" ? "Play" : "Pause"} onClick={() => send({ type: cast.phase === "paused" ? "play" : "pause" })}>
            {cast.phase === "paused" ? <Play size={18} fill="currentColor" /> : <Pause size={18} fill="currentColor" />}
          </IconButton>
        )}
        {cast.volume !== null && (
          <span className="flex items-center gap-2">
            <Volume2 size={16} className="text-ink-3" />
            <Slider
              label="TV volume"
              value={cast.volume}
              max={100}
              onChange={(v) => send({ type: "volume", level: Math.round(v) })}
              className="volume w-20"
            />
          </span>
        )}
        <IconButton label="Play here" onClick={() => void playHere()}>
          <MonitorPlay size={17} />
        </IconButton>
        <IconButton label="Stop casting" onClick={stopPlayback}>
          <X size={17} />
        </IconButton>
      </div>
      {cast.seekable && cast.duration !== null && (
        <div className="flex items-center gap-3 text-xs text-ink-2 tabular-nums">
          <span>{formatTime(cast.position)}</span>
          <Slider
            label="Timeline"
            value={cast.position}
            max={cast.duration}
            onChange={(seconds) => send({ type: "seek", seconds })}
            className="min-w-0 flex-1"
          />
          <span>{formatTime(cast.duration)}</span>
        </div>
      )}
    </section>
  );
}
