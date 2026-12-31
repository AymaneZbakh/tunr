// Playing on a TV (see src-tauri/src/cast): mirrors the backend's cast state
// into the store, and saves how far the TV got. While it lasts, nothing plays
// here and the cast bar (CastBar) has the controls.
import { listen } from "@tauri-apps/api/event";

import type { CastState } from "@/bindings/CastState";
import { call } from "@/lib/ipc";
import { leavePip, setMainFullscreen } from "./layout";
import { playItem } from "./play";
import { progressTarget, SAVE_EVERY_S, saveProgress } from "./progress";
import { usePlayerStore, type NowPlaying } from "./playerStore";

export const CAST_STATE_EVENT = "cast://state";

export function castActive(s: Pick<CastState, "phase">): boolean {
  return s.phase === "connecting" || s.phase === "playing" || s.phase === "paused";
}

/** What is on the TV, and when its position was last saved. */
let item: NowPlaying | null = null;
let savedAt = 0;

async function save(s: CastState): Promise<void> {
  const target = item && !s.live ? progressTarget(item.item) : null;
  if (!target || s.position < 1) return;
  savedAt = performance.now();
  const ended = s.phase === "ended" && s.duration !== null;
  await saveProgress(target, { positionS: ended ? (s.duration as number) : s.position, durationS: s.duration });
}

/** A new cast state from the backend. */
export function applyCast(s: CastState): void {
  const store = usePlayerStore.getState();
  if (castActive(s)) {
    if (!store.cast) {
      item = store.nowPlaying;
      savedAt = performance.now();
      if (store.pip) leavePip(false);
      if (store.fullscreen) void setMainFullscreen(false).catch(() => undefined);
      usePlayerStore.setState({ cast: s, fill: false, mini: false, issue: null });
    } else {
      usePlayerStore.setState({ cast: s });
    }
    if (performance.now() - savedAt >= SAVE_EVERY_S * 1000 && s.phase === "playing") void save(s);
    return;
  }
  if (!store.cast) return;
  void save(s);
  const same = !!item && store.nowPlaying?.item === item.item;
  usePlayerStore.setState({ cast: null });
  if (!same || s.phase === "replaced" || !store.nowPlaying) return;
  if (s.phase === "failed") {
    // Its "Try again" plays it here.
    store.setNowPlaying({ ...store.nowPlaying, status: "error", error: s.error ?? "It could not be played on the TV." });
  } else {
    store.setNowPlaying(null);
  }
}

/** Takes it back from the TV, where it got to. */
export async function playHere(): Promise<void> {
  const { cast, nowPlaying } = usePlayerStore.getState();
  if (!cast) return;
  await save(cast).catch(() => undefined);
  if (nowPlaying) await playItem(nowPlaying.item, nowPlaying.title, nowPlaying.live, nowPlaying.variant);
  else await call("cast_command", { command: { type: "stop" } });
}

/** Follows the backend (mount once). */
export function followCast(): () => void {
  const off = listen<CastState>(CAST_STATE_EVENT, (e) => applyCast(e.payload));
  void call("cast_state")
    .then(applyCast)
    .catch(() => undefined);
  return () => void off.then((f) => f());
}
