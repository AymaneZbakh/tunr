import "@testing-library/jest-dom/vitest";
import { cleanup } from "@testing-library/react";
import { clearMocks } from "@tauri-apps/api/mocks";
import { afterEach } from "vitest";

// jsdom lacks ResizeObserver; layout-measuring components only need it to exist.
globalThis.ResizeObserver ??= class {
  observe() {}
  unobserve() {}
  disconnect() {}
};

// jsdom lacks matchMedia. Tests flip `reduceMotion` to simulate Windows' setting.
export const media = { reduceMotion: false };
window.matchMedia ??= ((q: string) => ({
  get matches() {
    return q.includes("prefers-reduced-motion") ? media.reduceMotion : false;
  },
  media: q,
  onchange: null,
  addEventListener() {},
  removeEventListener() {},
  addListener() {},
  removeListener() {},
  dispatchEvent: () => false,
})) as unknown as typeof window.matchMedia;

afterEach(() => {
  cleanup();
  clearMocks();
});
