// How big the player is: in its place in the page, filling the app window
// ("fill"), or in real full screen. The main window owns this state; the
// overlay window (which draws the controls) asks for changes and is told
// the result through events.
import { useEffect } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import { Window } from "@tauri-apps/api/window";

import type { FavoriteTarget } from "@/bindings/FavoriteTarget";
import type { ItemRef } from "@/bindings/ItemRef";
import { useNav } from "@/app/navStore";
import { noteFavorite } from "@/features/library/catalog";
import { call, isTauri } from "@/lib/ipc";
import { stopPlayback } from "./play";
import { isDocked, playerCover, usePlayerStore } from "./playerStore";
import { zap } from "./zap";

/** Backend → everyone: the video is (true) or is no longer (false) in its own window. */
export const PLAYER_PIP_EVENT = "player://pip";
/** Overlay → main: a layout change to apply. */
export const PLAYER_LAYOUT_EVENT = "player://layout";
/** Overlay → main: what plays became, or no longer is, a favorite. */
export const PLAYER_FAVORITE_EVENT = "player://favorite";
/** Main → overlay: the layout now in effect. */
export const PLAYER_LAYOUT_STATE_EVENT = "player://layout-state";

/**
 * - `fill`: fill the app window (or, from full screen, return to it). Only a
 *   channel, which has a smaller place in its page: a film or an episode takes
 *   the whole window as it is.
 * - `fullscreen`: toggle real full screen.
 * - `back`: one step back (full screen → previous size, filled → normal → the corner).
 * - `mini`: shrink to the corner, or grow back.
 * - `live`: from the corner, back to the Live TV page.
 * - `pip`: move to a window of its own above other programs, or back.
 * - `close`: stop and leave the player.
 * - `next`, `previous`: another channel of the same list.
 * - `query`: just report the current layout.
 */
export type LayoutAction = "fill" | "fullscreen" | "back" | "live" | "mini" | "pip" | "close" | "next" | "previous" | "query";

export interface PlayerLayout {
  fill: boolean;
  fullscreen: boolean;
  /** Playing inside a page (Live TV). */
  docked?: boolean;
  /** On the way into or out of full screen. */
  changing?: boolean;
  /** The small corner player. */
  mini?: boolean;
  /** Over the app's page, up to the window's top: the title bar lies on the picture. */
  page?: boolean;
  /** In a window of its own, above other programs. */
  pip?: boolean;
  /** What plays. */
  item?: ItemRef | null;
  /** A channel as it is broadcast (not a replay). */
  live?: boolean;
  /** What was asked for, until the engine reports its own title. */
  title?: string;
  /** Why it could not even be started (nothing reached the engine). */
  error?: string | null;
}

/** Full screen is being entered or left. */
let changing = false;
/** Counts the changes of full screen asked for: only the last one counts. */
let turn = 0;

function reportLayout(): void {
  const s = usePlayerStore.getState();
  const np = s.nowPlaying;
  void emit(PLAYER_LAYOUT_STATE_EVENT, {
    fill: s.fill,
    fullscreen: s.fullscreen,
    docked: isDocked(s),
    changing,
    mini: s.mini,
    page: playerCover(s) === "page",
    pip: s.pip,
    item: np?.item ?? null,
    live: np?.live ?? false,
    title: np?.title ?? "",
    error: np?.status === "error" ? (np.error ?? "The stream could not be played.") : null,
  } satisfies PlayerLayout);
}

/**
 * The full-screen state asked for last. A request overtaken by a newer one
 * (pressed twice quickly, or "fill" right after "full screen") is dropped
 * instead of landing late and undoing it.
 */
let wanted: boolean | null = null;

export async function setMainFullscreen(on: boolean): Promise<void> {
  wanted = on;
  const main = await Window.getByLabel("main");
  if (main && (await main.isFullscreen()) !== on && wanted === on) await main.setFullscreen(on);
}

/**
 * Reads the window's real full-screen state into the store once a change has
 * landed. The resize events can report the old state mid-transition, so the
 * store must not rely on them alone: after leaving through "back" (Esc) it
 * kept saying full screen, and the next "full screen" toggled it off instead.
 */
function settle(): void {
  void Window.getByLabel("main")
    .then((w) => w?.isFullscreen())
    .then((f) => f !== undefined && usePlayerStore.getState().setFullscreen(f))
    .catch(() => undefined);
}

/**
 * Into or out of full screen in one step, without animation. Going in, the
 * picture fills the window (the backend keeps it at the window's size from
 * inside each resize) and the window goes full screen. Coming out, the
 * window shrinks with the picture still filling it, then the page puts the
 * picture back in its place.
 */
async function toggleFullscreen(on: boolean): Promise<void> {
  const mine = ++turn;
  wanted = on;
  // Nothing is left to show full screen if it was closed, or moved to a window of its own.
  const s = usePlayerStore.getState();
  if (on && (!s.nowPlaying || s.pip)) return;
  changing = true;
  if (on) s.setFullscreen(true);
  await setMainFullscreen(on).catch(() => undefined);
  if (!on && turn === mine) usePlayerStore.getState().setFullscreen(false);
  // Asked otherwise meanwhile: that one sees to the rest.
  if (turn !== mine) return;
  changing = false;
  settle();
  reportLayout();
}

/** Brings the video back into the app; `focus` also brings the app forward. */
export function leavePip(focus: boolean): void {
  void call("player_set_pip", { on: false, focus })
    .catch(() => undefined)
    .finally(() => usePlayerStore.getState().setPip(false));
}

function enterPip(): void {
  const s = usePlayerStore.getState();
  if (!s.nowPlaying) return;
  if (s.fullscreen) void setMainFullscreen(false).finally(settle);
  s.setFill(false);
  s.setMini(false);
  s.setPip(true);
  void call("player_set_pip", { on: true }).catch(() => usePlayerStore.getState().setPip(false));
}

/** Applies a layout change in the main window. */
export function applyLayout(action: LayoutAction): void {
  const s = usePlayerStore.getState();
  // From its own window, every other size is back in the app.
  if (s.pip && (action === "fill" || action === "fullscreen" || action === "mini" || action === "pip")) {
    leavePip(true);
    return;
  }
  switch (action) {
    case "pip":
      enterPip();
      break;
    case "fill":
      if (s.nowPlaying?.item.kind !== "channel") {
        if (changing ? wanted : s.fullscreen) void toggleFullscreen(false);
      } else if (s.fullscreen) {
        s.setFill(true);
        void toggleFullscreen(false);
      } else {
        s.setFill(!s.fill);
      }
      break;
    case "fullscreen":
      // Pressed again on the way: back.
      void toggleFullscreen(changing ? !wanted : !s.fullscreen);
      break;
    case "back":
      if (changing ? wanted : s.fullscreen) void toggleFullscreen(false);
      else if (s.fill) s.setFill(false);
      else if (playerCover(s)) s.setMini(true);
      break;
    // The page takes the channel out of the corner as it opens (setDockHost).
    case "live":
      useNav.getState().setView("live");
      break;
    case "mini":
      if (s.mini && !s.fill && !s.fullscreen) {
        s.setMini(false);
        break;
      }
      if (changing ? wanted : s.fullscreen) void toggleFullscreen(false);
      s.setFill(false);
      s.setMini(true);
      break;
    case "close":
      stopPlayback();
      break;
    case "next":
      zap(1);
      break;
    case "previous":
      zap(-1);
      break;
    case "query":
      reportLayout();
      break;
  }
}

/** Main window (mount once): applies the overlay's requests and reports every change. */
export function usePlayerLayoutBridge(): void {
  useEffect(() => {
    if (!isTauri()) return;
    const off = listen<LayoutAction>(PLAYER_LAYOUT_EVENT, (e) => applyLayout(e.payload));
    const offPip = listen<boolean>(PLAYER_PIP_EVENT, (e) => usePlayerStore.getState().setPip(e.payload));
    const offFavorite = listen<{ target: FavoriteTarget; on: boolean }>(PLAYER_FAVORITE_EVENT, (e) => noteFavorite(e.payload.target, e.payload.on));
    // A page that was loaded again knows nothing of what plays in that
    // window: it could neither bring it back nor stop it.
    if (!usePlayerStore.getState().nowPlaying) {
      void call("player_set_pip", { on: false })
        .then((was) => was && stopPlayback())
        .catch(() => undefined);
    }
    const unsubscribe = usePlayerStore.subscribe((s, prev) => {
      if (
        s.fill !== prev.fill ||
        s.fullscreen !== prev.fullscreen ||
        s.nowPlaying !== prev.nowPlaying ||
        s.mini !== prev.mini ||
        s.pip !== prev.pip ||
        isDocked(s) !== isDocked(prev)
      ) {
        reportLayout();
      }
    });
    return () => {
      void off.then((f) => f());
      void offPip.then((f) => f());
      void offFavorite.then((f) => f());
      unsubscribe();
    };
  }, []);
}

/** Overlay window: asks the main window for a layout change. */
export function requestLayout(action: LayoutAction): void {
  void emit(PLAYER_LAYOUT_EVENT, action);
}
