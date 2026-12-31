import { describe, expect, it } from "vitest";

import { DEFAULT_SHARE, playerSize, shareFor } from "./playerSize";

describe("Live TV player size", () => {
  const pages = [
    { width: 640, height: 520 },
    { width: 1000, height: 620 },
    { width: 1400, height: 985 },
    { width: 2200, height: 1160 },
  ];

  it("is 16:9 and leaves room for the programme at any window size, whatever was chosen", () => {
    for (const page of pages) {
      for (const share of [0.1, DEFAULT_SHARE, 0.68, 0.95]) {
        const s = playerSize(share, page);
        expect(Math.abs(s.width / s.height - 16 / 9)).toBeLessThan(0.01);
        expect(s.width).toBeLessThanOrEqual(page.width * 0.64 + 1);
      }
    }
  });

  it("follows the window and comes back to the same size", () => {
    const big = { width: 1700, height: 1160 };
    const share = shareFor(500, big);
    expect(playerSize(share, big).height).toBe(500);
    expect(playerSize(share, { width: 1000, height: 620 }).height).toBeLessThan(500);
    expect(playerSize(share, big).height).toBe(500);
  });

  it("does not drag past what fits", () => {
    const page = { width: 1400, height: 985 };
    const s = playerSize(1, page);
    expect(shareFor(5000, page) * page.height).toBeCloseTo(s.height, 0);
  });

  it("waits for the page to be measured", () => {
    expect(playerSize(DEFAULT_SHARE, { width: 0, height: 0 })).toEqual({ width: 0, height: 0 });
  });
});
