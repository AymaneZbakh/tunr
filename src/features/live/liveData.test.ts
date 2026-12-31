import { describe, expect, it } from "vitest";

import { BLOCK, dayStart, fromView, progressOf, relativeLabel, visibleBlocks, type GuideProgram } from "./liveData";

const MIN = 60_000;
const prog = (start: number, end: number): GuideProgram => ({ title: "P", start, end, hasDetails: false, catchup: false, reminder: false });

describe("live guide helpers", () => {
  it("requests only the blocks covering the visible rows", () => {
    expect(visibleBlocks(0, 0)).toEqual([0]);
    expect(visibleBlocks(BLOCK - 1, BLOCK)).toEqual([0, 1]);
    expect(visibleBlocks(3 * BLOCK + 5, 4 * BLOCK + 2)).toEqual([3, 4]);
    expect(visibleBlocks(-3, 2)).toEqual([0]);
  });

  it("labels programmes relative to now", () => {
    const now = 1_000 * MIN;
    expect(relativeLabel(prog(now - 30 * MIN, now - MIN), now)).toBe("Ended");
    expect(relativeLabel(prog(now - 10 * MIN, now + 42 * MIN), now)).toBe("42 min left");
    expect(relativeLabel(prog(now + 5 * MIN, now + 60 * MIN), now)).toBe("Starts in 5 min");
    expect(relativeLabel(prog(now + 120 * MIN, now + 180 * MIN), now)).toBe("Starts in 2 h");
    expect(relativeLabel(prog(now + 98 * MIN, now + 180 * MIN), now)).toBe("Starts in 1 h 38 min");
  });

  it("clamps progress to the programme", () => {
    const p = prog(0, 100 * MIN);
    expect(progressOf(p, -MIN)).toBe(0);
    expect(progressOf(p, 25 * MIN)).toBeCloseTo(0.25);
    expect(progressOf(p, 200 * MIN)).toBe(1);
  });

  it("finds the start of the local day", () => {
    const t = new Date(2026, 11, 3, 18, 15, 30).getTime();
    expect(dayStart(t)).toBe(new Date(2026, 11, 3).getTime());
  });

  it("converts backend programme views without inventing details", () => {
    const g = fromView({ id: 7, startMs: 1, endMs: 2, title: "News", category: null, episode: null, hasDetails: false, catchup: true, reminder: false });
    expect(g).toEqual({ id: 7, title: "News", start: 1, end: 2, category: null, episode: null, hasDetails: false, catchup: true, reminder: false });
    expect(g.description).toBeUndefined();
  });
});
