// @vitest-environment jsdom
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, expect, it } from "vitest";

import type { CastState } from "@/bindings/CastState";
import { applyCast } from "./cast";
import { isDocked, playerCover, usePlayerStore, type NowPlaying } from "./playerStore";

const film: NowPlaying = { item: { kind: "movie", id: 7 }, title: "Film", live: false, status: "playing" };
const on = (over: Partial<CastState> = {}): CastState => ({
  phase: "playing",
  device: "TV",
  title: "Film",
  live: false,
  position: 60,
  duration: 600,
  seekable: true,
  volume: 20,
  error: null,
  ...over,
});

let saved: unknown[] = [];
beforeEach(() => {
  saved = [];
  mockIPC((cmd, args) => {
    if (cmd === "progress_set") saved.push((args as { input: unknown }).input);
    return null;
  });
  usePlayerStore.setState({ nowPlaying: film, cast: null, fill: true, mini: false, pip: false, fullscreen: false, dockHost: false });
});
afterEach(clearMocks);

it("leaves the app free while the TV plays, and closes the player when it stops", () => {
  applyCast(on());
  expect(playerCover(usePlayerStore.getState())).toBeNull();
  expect(usePlayerStore.getState().fill).toBe(false);
  const channel = { ...usePlayerStore.getState(), nowPlaying: { ...film, item: { kind: "channel" as const, id: 1 } }, dockHost: true };
  expect(isDocked(channel)).toBe(false);

  applyCast(on({ phase: "stopped", position: 90 }));
  expect(usePlayerStore.getState().cast).toBeNull();
  expect(usePlayerStore.getState().nowPlaying).toBeNull();
  expect(saved).toEqual([{ target: { kind: "movie", id: 7 }, positionMs: 90_000, durationMs: 600_000 }]);
});

it("says why when the TV fails, and leaves what replaced it alone", () => {
  applyCast(on());
  applyCast(on({ phase: "failed", error: "Nope" }));
  expect(usePlayerStore.getState().nowPlaying).toMatchObject({ status: "error", error: "Nope" });

  usePlayerStore.setState({ nowPlaying: film });
  applyCast(on());
  const next: NowPlaying = { ...film, item: { kind: "movie", id: 8 } };
  usePlayerStore.setState({ nowPlaying: next });
  applyCast(on({ phase: "replaced" }));
  expect(usePlayerStore.getState().nowPlaying).toBe(next);
});
