import { describe, expect, it } from "vitest";

import type { ItemRef } from "@/bindings/ItemRef";
import type { PlayerState } from "@/bindings/PlayerState";
import type { ProgressTarget } from "@/bindings/ProgressTarget";
import type { NowPlaying } from "./playerStore";
import { ProgressTracker, SAVE_EVERY_S, type Sample } from "./progress";

const state = (over: Partial<PlayerState>): PlayerState =>
  ({ idle: false, eof: false, position: null, duration: null, loadCount: 0, restarted: true, ...over }) as PlayerState;

const np = (item: ItemRef, live = false): NowPlaying => ({ item, title: "t", live, status: "playing" });

function setup() {
  const saves: [ProgressTarget, Sample][] = [];
  const ended: ItemRef[] = [];
  const t = new ProgressTracker((target, s) => saves.push([target, s]), (i) => ended.push(i));
  return { t, saves, ended };
}

describe("watch progress", () => {
  it("saves periodically and when the item changes, never the old item's position", () => {
    const { t, saves } = setup();
    const movie: ItemRef = { kind: "movie", id: 7 };
    t.setItem(np(movie), state({ loadCount: 3 }));
    // Still the previous stream (no new load yet): ignored.
    t.update(state({ loadCount: 3, position: 999, duration: 1000 }), 0);
    t.update(state({ loadCount: 4, position: 10, duration: 6000 }), 1);
    t.update(state({ loadCount: 4, position: 15, duration: 6000 }), 1 + SAVE_EVERY_S / 2);
    expect(saves).toHaveLength(0);
    t.update(state({ loadCount: 4, position: 21, duration: 6000 }), 1 + SAVE_EVERY_S);
    expect(saves).toEqual([[{ kind: "movie", id: 7 }, { positionS: 21, durationS: 6000 }]]);
    t.update(state({ loadCount: 4, position: 25, duration: 6000 }), 12);
    // Switching to another item flushes the latest position of the first.
    t.setItem(np({ kind: "episode", id: 3 }), state({ loadCount: 4 }));
    expect(saves.at(-1)).toEqual([{ kind: "movie", id: 7 }, { positionS: 25, durationS: 6000 }]);
  });

  it("marks the end as watched and reports it once", () => {
    const { t, saves, ended } = setup();
    const episode: ItemRef = { kind: "episode", id: 3 };
    t.setItem(np(episode), state({ loadCount: 0 }));
    t.update(state({ loadCount: 1, position: 3500, duration: 3600 }), 0);
    t.update(state({ loadCount: 1, eof: true, position: 3600, duration: 3600 }), 1);
    t.update(state({ loadCount: 1, eof: true, position: 3600, duration: 3600 }), 2);
    expect(saves).toEqual([[{ kind: "episode", id: 3 }, { positionS: 3600, durationS: 3600 }]]);
    expect(ended).toEqual([episode]);
  });

  it("ignores live channels", () => {
    const { t, saves, ended } = setup();
    t.setItem(np({ kind: "channel", id: 1 }, true), state({}));
    t.update(state({ loadCount: 1, position: 50, duration: null }), 100);
    t.update(state({ loadCount: 1, eof: true }), 200);
    t.flush();
    expect(saves).toHaveLength(0);
    expect(ended).toHaveLength(0);
  });
});
