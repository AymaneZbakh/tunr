import { create } from "zustand";

import type { CastState } from "@/bindings/CastState";
import type { ItemRef } from "@/bindings/ItemRef";
import type { PlaybackIssue } from "@/bindings/PlaybackIssue";
import type { PlayerInfo } from "@/bindings/PlayerInfo";
import type { PlayerState } from "@/bindings/PlayerState";

export interface NowPlaying {
  /** Stable library item: survives catalog refreshes, so "Try again" keeps working. */
  item: ItemRef;
  /** The version the user picked, if any (falls back to the best one when gone). */
  variant?: number;
  title: string;
  live: boolean;
  /** "starting" until the backend accepted the request. */
  status: "starting" | "playing" | "error";
  error?: string;
  /** Starts it again ("Try again"); library items replay through `playItem` when absent. */
  retry?: () => void;
}

interface PlayerStore {
  info: PlayerInfo | null;
  state: PlayerState | null;
  nowPlaying: NowPlaying | null;
  /** Latest recovery/diagnosis report for the current item (`player://issue`). */
  issue: PlaybackIssue | null;
  /** The main window is in full screen (the player fills it). */
  fullscreen: boolean;
  /** The player fills the app window, title bar included. */
  fill: boolean;
  /** A page shows live channels in its own inline player (Live TV). */
  dockHost: boolean;
  /** The inline player was expanded to the full player panel. */
  expanded: boolean;
  /** The player is shrunk to a small corner window so the app can be browsed. */
  mini: boolean;
  /** The video is in a small window of its own, above other programs. */
  pip: boolean;
  /** It plays on a TV instead (null: here). */
  cast: CastState | null;
  setInfo: (info: PlayerInfo) => void;
  setState: (state: PlayerState) => void;
  setNowPlaying: (np: NowPlaying | null) => void;
  setIssue: (issue: PlaybackIssue | null) => void;
  setFullscreen: (fullscreen: boolean) => void;
  setFill: (fill: boolean) => void;
  setDockHost: (dockHost: boolean) => void;
  setExpanded: (expanded: boolean) => void;
  setMini: (mini: boolean) => void;
  setPip: (pip: boolean) => void;
}

export const usePlayerStore = create<PlayerStore>()((set) => ({
  info: null,
  state: null,
  nowPlaying: null,
  issue: null,
  fullscreen: false,
  fill: false,
  dockHost: false,
  expanded: false,
  mini: false,
  pip: false,
  cast: null,
  setInfo: (info) => set({ info }),
  setState: (state) => set({ state }),
  // The mini player stays mini for "Try again" (same item), not for something new.
  // Only a channel fills the window: a film takes all of it as it is.
  setNowPlaying: (nowPlaying) =>
    set((s) => ({
      nowPlaying,
      issue: null,
      mini: s.mini && sameItem(s.nowPlaying, nowPlaying),
      fill: s.fill && nowPlaying?.item.kind === "channel",
    })),
  setIssue: (issue) => set({ issue }),
  setFullscreen: (fullscreen) => set((s) => (s.fullscreen === fullscreen ? s : { fullscreen })),
  setFill: (fill) => set((s) => (s.fill === fill ? s : { fill })),
  // Back on that page, a channel in the corner returns to its place there.
  setDockHost: (dockHost) => set((s) => ({ dockHost, expanded: false, mini: s.mini && !(dockHost && s.nowPlaying?.item.kind === "channel") })),
  setExpanded: (expanded) => set({ expanded }),
  setMini: (mini) => set({ mini }),
  setPip: (pip) => set({ pip }),
}));

interface Away {
  pip?: boolean;
  cast?: unknown;
}

/** The picture is not in the app's window: in its own, or on a TV. */
export function isAway(s: Away): boolean {
  return !!s.pip || !!s.cast;
}

/**
 * What the player covers: the whole window with only the picture ("theater"),
 * the whole window below a title bar ("page"), or nothing (docked, mini, idle).
 */
export function playerCover(
  s: Pick<PlayerStore, "dockHost" | "expanded" | "nowPlaying" | "fill" | "fullscreen" | "mini"> & Away,
): "theater" | "page" | null {
  if (!s.nowPlaying || isAway(s) || isDocked(s)) return null;
  if (s.fill || s.fullscreen) return "theater";
  return s.mini ? null : "page";
}

function sameItem(a: NowPlaying | null, b: NowPlaying | null): boolean {
  return !!a && !!b && a.item.kind === b.item.kind && a.item.id === b.item.id;
}

/** Live channels play in the hosting page's inline player unless expanded, filling the window or in full screen. */
export function isDocked(s: Pick<PlayerStore, "dockHost" | "expanded" | "nowPlaying" | "fill" | "fullscreen"> & Away): boolean {
  return !isAway(s) && s.dockHost && !s.expanded && !s.fill && !s.fullscreen && s.nowPlaying?.item.kind === "channel";
}
