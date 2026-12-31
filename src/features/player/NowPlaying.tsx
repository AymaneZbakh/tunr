// In-app player view: the native libmpv surface is positioned over the black
// area below (useVideoSurface) and the transport controls live in the
// separate overlay window (PlayerOverlay). They hold the
// title, status and errors too; this view is only the black area.
import { useEffect, useLayoutEffect, useRef } from "react";
import { listen } from "@tauri-apps/api/event";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { ArrowLeft, LoaderCircle, PictureInPicture2, RefreshCw, X, Undo2 } from "lucide-react";

import type { PlaybackIssue } from "@/bindings/PlaybackIssue";
import type { PlayerState } from "@/bindings/PlayerState";
import { WindowControls } from "@/app/WindowControls";
import { call, isTauri } from "@/lib/ipc";
import { isIOS } from "@/lib/platform";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { followCast } from "./cast";
import { playItem, stopPlayback } from "./play";
import { isWaiting, PHASE_LABEL } from "./labels";
import { applyLayout, leavePip, setMainFullscreen, usePlayerLayoutBridge } from "./layout";
import { handlePlayerKey, PLAYER_ISSUE_EVENT, PLAYER_RETRY_EVENT, PLAYER_STATE_EVENT } from "./PlayerOverlay";
import { isAway, isDocked, playerCover, usePlayerStore } from "./playerStore";
import { useWatchProgress } from "./progress";
import { boundsSeq, useVideoSurface } from "./useVideoSurface";

export { PLAYER_ISSUE_EVENT };

/** Subscribes the app to player state and recovery events (mount once). */
export function usePlaybackEvents(): void {
  usePlayerLayoutBridge();
  useWatchProgress();
  useEffect(() => {
    if (!isTauri()) return;
    const offCast = followCast();
    // Loads seen when the last recovery notice arrived: a later successful load clears it.
    let mark = 0;
    const offState = listen<PlayerState>(PLAYER_STATE_EVENT, (e) => {
      const store = usePlayerStore.getState();
      store.setState(e.payload);
      if (store.issue && store.issue.status !== "failed" && e.payload.loadCount > mark && e.payload.phase === "playing") store.setIssue(null);
      if (e.payload.phase === "resolving" && store.issue) store.setIssue(null);
    });
    const offIssue = listen<PlaybackIssue>(PLAYER_ISSUE_EVENT, (e) => {
      const store = usePlayerStore.getState();
      if (!store.nowPlaying) return;
      mark = store.state?.loadCount ?? 0;
      store.setIssue(e.payload);
    });
    return () => {
      offCast();
      void offState.then((off) => off());
      void offIssue.then((off) => off());
    };
  }, []);
}

/**
 * Main-window shortcuts, Esc one step back (see `applyLayout`), and "Try again" from the overlay. `keys` is off for the mini player:
 * the arrows and Space then belong to the page being browsed.
 */
function usePlayerControls(active: boolean, keys: boolean, retry: () => void): void {
  const retryRef = useRef(retry);
  retryRef.current = retry;
  useEffect(() => {
    if (!active || !isTauri()) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.defaultPrevented || document.querySelector('[role="dialog"],[role="menu"]')) return;
      if (e.key === "Escape" && playerCover(usePlayerStore.getState())) {
        e.preventDefault();
        applyLayout("back");
        return;
      }
      const s = usePlayerStore.getState();
      // Beside the guide, Page Up and Down belong to it.
      if ((e.key === "PageUp" || e.key === "PageDown") && !playerCover(s)) return;
      if (handlePlayerKey(e, s.state)) e.preventDefault();
    };
    if (keys) window.addEventListener("keydown", onKey);
    const offRetry = listen(PLAYER_RETRY_EVENT, () => retryRef.current());
    return () => {
      window.removeEventListener("keydown", onKey);
      void offRetry.then((off) => off());
    };
  }, [active, keys]);
}

/** Mirrors the main window's full-screen state into the store. */
function useFullscreenSync(): void {
  const setFullscreen = usePlayerStore((s) => s.setFullscreen);
  useEffect(() => {
    if (!isTauri()) return;
    const win = getCurrentWindow();
    const sync = () =>
      void win
        .isFullscreen()
        .then(setFullscreen)
        .catch(() => undefined);
    sync();
    const off = win.onResized(sync);
    return () => void off.then((f) => f());
  }, [setFullscreen]);
}

/** Corner radius of the mini player's picture, px. */
const MINI_RADIUS = 12;

export function NowPlaying() {
  const { nowPlaying, issue, state, info, fullscreen, fill, dockHost, expanded, mini: miniChosen, pip, cast, setFill, setMini } = usePlayerStore();
  // Live channels on the Live TV page play in its inline player.
  const docked = isDocked({ dockHost, expanded, nowPlaying, fill, fullscreen, pip, cast });
  const away = isAway({ pip, cast });
  /** Only the picture and its controls: filling the window or in full screen. */
  const theater = fill || fullscreen;
  /** Small corner window (filling the window or full screen take over). */
  const mini = miniChosen && !theater;
  const surface = useRef<HTMLDivElement>(null);
  // Keyed by the layout: the mini player measures a different element.
  useVideoSurface(surface, !!nowPlaying && !!info && !docked && !away, mini, mini ? MINI_RADIUS : 0);
  // To and from the corner, the picture glides.
  const wasMini = useRef(mini);
  useLayoutEffect(() => {
    if (wasMini.current !== mini && nowPlaying && isTauri()) void call("player_ease", { seq: boundsSeq() }).catch(() => undefined);
    wasMini.current = mini;
  }, [mini, nowPlaying]);
  // Stopping (or the end of everything) closes the window of its own.
  useEffect(() => {
    if (pip && !nowPlaying) leavePip(false);
  }, [pip, nowPlaying]);
  // Filling the window or in full screen, the backend sizes the picture to
  // the window itself: in one step, and following the window as it grows,
  // rather than through a few frames of page measurements.
  const filling = theater && !!nowPlaying && !!info && !docked && !away;
  // Filling the app window glides; full screen switches at once, both ways.
  const viaFullscreen = useRef(false);
  if (filling) viaFullscreen.current = fullscreen;
  useLayoutEffect(() => {
    if (!filling || !isTauri()) return;
    void call("player_set_fill", { on: true, glide: !viaFullscreen.current }).catch(() => undefined);
    return () => void call("player_set_fill", { on: false, glide: !viaFullscreen.current }).catch(() => undefined);
  }, [filling]);
  useFullscreenSync();
  const retry = () => {
    if (nowPlaying?.retry) nowPlaying.retry();
    else if (nowPlaying) void playItem(nowPlaying.item, nowPlaying.title, nowPlaying.live, nowPlaying.variant);
  };
  usePlayerControls(!!nowPlaying, !mini && !away, retry);

  // Leaving the player always returns the window to normal too.
  useEffect(() => {
    if (nowPlaying) return;
    if (fullscreen) void setMainFullscreen(false);
    if (fill) setFill(false);
  }, [nowPlaying, fullscreen, fill, setFill]);

  if (!nowPlaying || docked || away) return null;
  const phase = state?.phase;
  const failed = nowPlaying.status === "error" || phase === "failed" || issue?.status === "failed";
  const waiting = !failed && (nowPlaying.status === "starting" || isWaiting(phase));
  const failMessage =
    (issue?.status === "failed" ? issue.message : null) ?? nowPlaying.error ?? state?.lastError ?? "The stream could not be played.";

  if (mini) {
    return (
      <section
        aria-label="Mini player"
        // Only picture: its controls are drawn over it (PlayerOverlay). What is
        // here shows while there is no picture yet.
        className="on-picture fixed right-4 bottom-4 z-50 aspect-video w-[min(400px,calc(100vw-32px))] rounded-xl bg-black shadow-3"
      >
        <div ref={surface} className="absolute inset-0 flex flex-col items-center justify-center gap-1.5 px-4 text-center">
          <span className="max-w-full truncate text-xs font-semibold">{nowPlaying.title}</span>
          {(waiting || failed) && (
            <span role="status" className="text-2xs text-ink-3">
              {failed ? "Failed" : "Opening…"}
            </span>
          )}
          <span className="flex">
            <IconButton
              size="sm"
              label={nowPlaying.item.kind === "channel" ? "Back to Live TV" : "Back to the player"}
              onClick={() => (nowPlaying.item.kind === "channel" ? applyLayout("live") : setMini(false))}
            >
              <Undo2 size={13} />
            </IconButton>
            <IconButton size="sm" label="Close player" onClick={stopPlayback}>
              <X size={14} />
            </IconButton>
          </span>
        </div>
      </section>
    );
  }

  return (
    <div
      className={cn(
        "on-picture fixed inset-0 overflow-hidden bg-black",
        // Over everything: the menu, the top bar, a movie's own page.
        theater ? "z-[60]" : "z-50",
      )}
    >
      {!theater && (
        // Where the app's own bar is (Toolbar), without the theme's colour. The picture lies
        // over it once it shows, and has the same bar drawn on it (PlayerOverlay).
        <header data-tauri-drag-region className="glass glass-bar !absolute inset-x-2.5 top-2.5 z-10 flex [--rgb-gold:var(--rgb-ink)] h-toolbar items-center gap-3 rounded-xl pr-2.5 pl-3">
          {/* No hover labels here: they would sit over the picture. */}
          <IconButton label="Back (Esc)" tooltip={false} onClick={() => applyLayout("back")} className="rounded-full">
            <ArrowLeft size={19} strokeWidth={1.75} />
          </IconButton>
          <div data-tauri-drag-region className="min-w-0 flex-1 truncate text-sm font-semibold">
            {nowPlaying.title}
          </div>
          <WindowControls tooltips={false} />
        </header>
      )}
      {/* The native video surface covers this element, with the controls on top
          (PlayerOverlay). What is drawn here shows only while there is no picture. */}
      <div
        ref={surface}
        className={cn("absolute grid place-items-center", isIOS ? "inset-x-0 top-[calc(var(--spacing-toolbar)+20px)] bottom-20" : "inset-0")}
      >
        <div className="flex max-w-[460px] flex-col items-center gap-3 px-6 text-center">
          <div className="text-base font-semibold">{nowPlaying.title}</div>
          <p role="status" className="flex items-center gap-2 text-sm text-ink-3">
            {waiting && <LoaderCircle size={15} className="animate-spin text-gold" />}
            {failed ? failMessage : waiting ? `${phase && phase !== "idle" ? PHASE_LABEL[phase] : "Opening"}…` : null}
          </p>
          <div className="flex gap-2">
            {failed && (
              <Button size="sm" icon={<RefreshCw size={13} />} onClick={retry}>
                Try again
              </Button>
            )}
            <Button variant="ghost" size="sm" icon={<PictureInPicture2 size={14} />} onClick={() => setMini(true)}>
              Mini player
            </Button>
            <Button variant="ghost" size="sm" icon={<X size={14} />} onClick={stopPlayback}>
              Close player
            </Button>
          </div>
        </div>
      </div>
    </div>
  );
}
