// Watch progress for movies and episodes: saved while playing (every few
// seconds), when the item changes or stops, and at the end. When an episode
// ends, the next one plays if "Play next episode automatically" is on.
import { useEffect } from "react";

import type { ItemRef } from "@/bindings/ItemRef";
import type { PlayerState } from "@/bindings/PlayerState";
import type { ProgressTarget } from "@/bindings/ProgressTarget";
import type { UpNext } from "@/bindings/UpNext";
import { call, isTauri } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";
import { loadSettings } from "@/lib/settings";
import { playItem } from "./play";
import { usePlayerStore, type NowPlaying } from "./playerStore";

/** Seconds between saves while playing. */
export const SAVE_EVERY_S = 10;

export interface Sample {
  positionS: number;
  durationS: number | null;
}

export type Save = (target: ProgressTarget, sample: Sample) => void;

export function progressTarget(item: ItemRef): ProgressTarget | null {
  if (item.kind === "movie") return { kind: "movie", id: item.id };
  if (item.kind === "episode") return { kind: "episode", id: item.id };
  return null;
}

/**
 * Follows player state for one item at a time and decides when to save.
 * Positions only count once the engine has opened the item's own stream
 * (`loadCount` moved past the value seen when it was chosen), so the previous
 * item's position is never written to the new one.
 */
export class ProgressTracker {
  private item: ItemRef | null = null;
  private target: ProgressTarget | null = null;
  private baseline = 0;
  private last: Sample | null = null;
  private savedAt = 0;
  private ended = false;

  constructor(
    private readonly save: Save,
    private readonly onEnded: (item: ItemRef) => void,
  ) {}

  /** The item being played changed (or playback stopped). */
  setItem(np: NowPlaying | null, state: PlayerState | null): void {
    if (np?.item === this.item) return;
    this.flush();
    this.item = np?.item ?? null;
    this.target = np && !np.live ? progressTarget(np.item) : null;
    this.baseline = state?.loadCount ?? 0;
    this.last = null;
    this.savedAt = 0;
    this.ended = false;
  }

  /** A new engine state for the current item; `nowS` is a clock in seconds. */
  update(state: PlayerState, nowS: number): void {
    if (!this.target || !this.item || state.loadCount <= this.baseline) return;
    if (state.eof && !this.ended) {
      this.ended = true;
      const d = state.duration ?? this.last?.durationS ?? null;
      if (d !== null && d > 0) this.save(this.target, { positionS: d, durationS: d });
      this.last = null;
      this.onEnded(this.item);
      return;
    }
    if (state.eof || state.idle || state.position === null || !state.restarted) return;
    this.ended = false;
    this.last = { positionS: state.position, durationS: state.duration };
    if (this.savedAt === 0) this.savedAt = nowS;
    else if (nowS - this.savedAt >= SAVE_EVERY_S) this.flush(nowS);
  }

  /** Saves the latest position, if there is one not yet saved. */
  flush(nowS = 0): void {
    if (this.target && this.last) this.save(this.target, this.last);
    this.last = null;
    this.savedAt = nowS;
  }
}

export function saveProgress(target: ProgressTarget, s: Sample): Promise<void> {
  return call("progress_set", {
    input: { target, positionMs: Math.round(s.positionS * 1000), durationMs: s.durationS !== null ? Math.round(s.durationS * 1000) : null },
  })
    .then(() => {
      // Resume points, watched marks and Continue Watching.
      for (const key of ["movie-page", "series-page", "continue", "library_movies", "home", "history"]) {
        void queryClient.invalidateQueries({ queryKey: [...queryKeys.catalog, key] });
      }
    })
    .catch(() => undefined);
}

export function episodeTitle(n: Pick<UpNext, "seriesTitle" | "season" | "number">): string {
  return `${n.seriesTitle} · S${n.season} E${n.number}`;
}

/** Plays the episode after `item` when the setting allows and a source offers one. */
async function playNext(item: ItemRef): Promise<void> {
  if (item.kind !== "episode") return;
  const settings = await loadSettings().catch(() => null);
  if (!settings?.autoNextEpisode) return;
  const next = await call("episode_next", { id: item.id }).catch(() => null);
  // The user may have picked something else meanwhile.
  if (!next || usePlayerStore.getState().nowPlaying?.item !== item) return;
  void playItem({ kind: "episode", id: next.episodeId }, episodeTitle(next), false);
}

/** Saves progress for whatever plays (mount once, next to the player events). */
export function useWatchProgress(): void {
  useEffect(() => {
    if (!isTauri()) return;
    const tracker = new ProgressTracker(
      (t, s) => void saveProgress(t, s),
      (item) => void playNext(item),
    );
    const s0 = usePlayerStore.getState();
    tracker.setItem(s0.nowPlaying, s0.state);
    const off = usePlayerStore.subscribe((s, prev) => {
      if (s.nowPlaying?.item !== prev.nowPlaying?.item) tracker.setItem(s.nowPlaying, prev.state);
      if (s.state && s.state !== prev.state) tracker.update(s.state, performance.now() / 1000);
    });
    const onHide = () => tracker.flush(performance.now() / 1000);
    window.addEventListener("pagehide", onHide);
    return () => {
      off();
      window.removeEventListener("pagehide", onHide);
      tracker.flush();
    };
  }, []);
}
