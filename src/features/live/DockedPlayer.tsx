// Inline player of the Live TV page. The native video surface is placed over
// the black frame below; the transport controls come from the overlay window,
// which follows the surface. Browsing categories or the guide never touches it.
import { useRef } from "react";
import { LoaderCircle, Tv } from "lucide-react";

import { isWaiting, PHASE_LABEL } from "@/features/player/labels";
import { isAway, isDocked, usePlayerStore } from "@/features/player/playerStore";
import { useVideoSurface } from "@/features/player/useVideoSurface";
import { cn } from "@/ui/cn";
import { ChannelLogo } from "@/ui/media";

export function DockedPlayer({ logo, className, style }: { logo?: string | undefined; className?: string; style?: React.CSSProperties }) {
  const { nowPlaying, info, state, issue, fullscreen, fill, dockHost, expanded, pip, cast } = usePlayerStore();
  const docked = isDocked({ dockHost, expanded, nowPlaying, fill, fullscreen, pip, cast });
  const surface = useRef<HTMLDivElement>(null);
  useVideoSurface(surface, docked && !!info);

  const phase = state?.phase;
  const failed = nowPlaying?.status === "error" || phase === "failed" || issue?.status === "failed";
  const waiting = docked && !failed && (nowPlaying?.status === "starting" || isWaiting(phase));
  const message = failed ? (issue?.message ?? nowPlaying?.error ?? state?.lastError ?? "The stream could not be played.") : null;
  const elsewhere = !!nowPlaying && (expanded || fill || fullscreen || isAway({ pip, cast }));

  return (
    <div className={cn("on-picture relative min-w-0 overflow-hidden bg-black", !docked && "rounded-xl", className)} style={style}>
      {/* The native surface covers this element exactly while a channel plays;
          its controls (PlayerOverlay) show the title and status. */}
      <div ref={surface} className="absolute inset-0 grid place-items-center bg-black">
        <div className="flex max-w-[80%] flex-col items-center gap-2 text-center">
          {docked ? (
            <>
              <span className="text-sm font-semibold">{nowPlaying?.title}</span>
              <span role="status" className={cn("flex items-center gap-2 text-xs", failed ? "text-danger" : "text-ink-3")}>
                {waiting && <LoaderCircle size={13} className="shrink-0 animate-spin text-gold" />}
                {failed ? message : waiting ? `${phase && phase !== "idle" ? PHASE_LABEL[phase] : "Opening"}…` : null}
              </span>
            </>
          ) : (
            <>
              {logo ? <ChannelLogo name="" url={logo} size={56} /> : <Tv size={28} className="text-ink-4" />}
              <span className="text-xs text-ink-3">
                {cast
                  ? `Playing on ${cast.device}`
                  : pip && nowPlaying
                    ? "Playing in picture-in-picture"
                    : elsewhere
                      ? "Playing in the full player"
                      : "Choose a channel to watch"}
              </span>
            </>
          )}
        </div>
      </div>
    </div>
  );
}
