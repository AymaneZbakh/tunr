// Playback lab (Stage 00 proof of concept). libmpv renders into a native child
// window positioned over the element below; player controls live in the
// separate transparent overlay window (see PlayerOverlay.tsx).
import { useEffect, useRef, useState, type ReactNode } from "react";
import { useMutation } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { FolderOpen, MonitorPlay } from "lucide-react";

import type { PlayerState } from "@/bindings/PlayerState";
import { call, IpcCallError } from "@/lib/ipc";
import { Button } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { PLAYER_STATE_EVENT } from "./PlayerOverlay";
import { usePlayerStore } from "./playerStore";
import { useVideoSurface } from "./useVideoSurface";

function Stat({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="min-w-0">
      <dt className="text-2xs font-semibold text-ink-4">{label}</dt>
      <dd className="truncate text-sm text-ink-2">{children}</dd>
    </div>
  );
}

export function PlayerPocPage() {
  const surfaceRef = useRef<HTMLDivElement>(null);
  const { info, state, setInfo, setState } = usePlayerStore();
  const [source, setSource] = useState("");
  const [fullscreen, setFullscreen] = useState(false);

  const attach = useMutation({
    mutationFn: () => call("player_attach"),
    onSuccess: (i) => {
      setInfo(i);
      void call("player_state").then(setState);
    },
  });
  const action = useMutation({ mutationFn: async (run: () => Promise<null>) => run() });

  // The backend keeps one session, so attaching on every visit is idempotent.
  const { mutate: attachMutate } = attach;
  useEffect(() => {
    attachMutate();
  }, [attachMutate]);

  useEffect(() => {
    const unlisten = listen<PlayerState>(PLAYER_STATE_EVENT, (e) => setState(e.payload));
    const win = getCurrentWindow();
    const unResize = win.onResized(() => {
      void win.isFullscreen().then(setFullscreen);
    });
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") void win.setFullscreen(false);
    };
    window.addEventListener("keydown", onKey);
    return () => {
      void unlisten.then((off) => off());
      void unResize.then((off) => off());
      window.removeEventListener("keydown", onKey);
      // Leaving the page: don't keep playing audio behind a hidden surface.
      void call("player_command", { command: { type: "setPaused", paused: true } }).catch(() => undefined);
    };
  }, [setState]);

  useVideoSurface(surfaceRef, attach.isSuccess);
  const ready = attach.isSuccess;
  const error = attach.error ?? action.error;

  return (
    <div className={cn(fullscreen ? "fixed inset-0 z-50 flex flex-col bg-black" : "panel flex h-full flex-col overflow-hidden rounded-xl")}>
      {!fullscreen && (
        <header className="flex flex-wrap items-center gap-2 border-b border-line px-4 py-3">
          <Button variant="primary" disabled={!ready} icon={<MonitorPlay size={14} />} onClick={() => action.mutate(() => call("player_load_test_pattern"))}>
            Play test pattern
          </Button>
          <form
            className="flex min-w-64 flex-1 gap-2"
            onSubmit={(e) => {
              e.preventDefault();
              if (source.trim()) action.mutate(() => call("player_load", { source }));
            }}
          >
            <input
              value={source}
              onChange={(e) => setSource(e.target.value)}
              placeholder="Stream URL or local file path you are authorised to play"
              aria-label="Media source"
              className="focus-ring h-control min-w-0 flex-1 rounded-md border border-line bg-[rgb(11_12_16/0.5)] px-3 text-sm placeholder:text-ink-4 hover:border-line-2 focus:border-gold-line"
            />
            <Button type="submit" icon={<FolderOpen size={14} />} disabled={!ready || !source.trim()}>
              Open
            </Button>
          </form>
        </header>
      )}

      {/* The native mpv surface is positioned exactly over this element. */}
      <div ref={surfaceRef} className="relative min-h-0 flex-1 bg-black" data-testid="video-surface">
        {!ready && (
          <div className="absolute inset-0 grid place-items-center text-sm text-ink-3">
            {attach.isPending ? "Starting playback engine…" : "Playback engine not attached"}
          </div>
        )}
      </div>

      {!fullscreen && (
        <footer className="border-t border-line px-4 py-3">
          <dl className="grid grid-cols-6 gap-4 max-[1280px]:grid-cols-3">
            <Stat label="Engine">{info ? info.version : "—"}</Stat>
            <Stat label="Video output">{state?.voConfigured ? "Native (configured)" : "Idle"}</Stat>
            <Stat label="Resolution">{state?.videoWidth ? `${state.videoWidth}×${state.videoHeight ?? "?"}` : "—"}</Stat>
            <Stat label="Codec">{state?.videoCodec ?? "—"}</Stat>
            <Stat label="Hardware decoder">{state?.hwdec ?? "None"}</Stat>
            <Stat label="Last error">{state?.lastError ?? "—"}</Stat>
          </dl>
          {error && (
            <p role="alert" className="mt-2 text-sm text-ink-2">
              {error instanceof IpcCallError ? `${error.kind}: ${error.message}` : String(error)}
            </p>
          )}
        </footer>
      )}
    </div>
  );
}
