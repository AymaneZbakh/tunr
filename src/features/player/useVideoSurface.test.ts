import { afterEach, describe, expect, it } from "vitest";

import { isCovered } from "./useVideoSurface";

const box = (x: number, y: number, w: number, h: number) => new DOMRect(x, y, w, h);

function add(html: string, rect: DOMRect): void {
  const host = document.createElement("div");
  host.innerHTML = html;
  document.body.append(host);
  host.querySelector<HTMLElement>("[data-t]")!.getBoundingClientRect = () => rect;
}

describe("what hides the video", () => {
  afterEach(() => document.body.replaceChildren());
  const video = box(0, 50, 800, 450);

  it("a menu or dialog over it", () => {
    add('<div data-t class="glass glass-menu"></div>', box(100, 100, 50, 50));
    expect(isCovered(video)).toBe(true);
  });

  it("not one beside it", () => {
    add('<div data-t role="dialog"></div>', box(900, 100, 50, 50));
    expect(isCovered(video)).toBe(false);
  });

  it("not glass inside the page under the player (an episode's play badge)", () => {
    add('<div data-under-player><span data-t class="glass glass-menu"></span></div>', box(100, 100, 32, 32));
    expect(isCovered(video)).toBe(false);
  });

  it("not a hover label, even one over its edge (the Back button's)", () => {
    add('<div data-t role="tooltip" class="glass glass-menu">Back (Esc)</div>', box(10, 40, 70, 24));
    expect(isCovered(video)).toBe(false);
  });
});
