// The colour theme: puts the chosen one on <html data-theme> (src/themes.css).
// It is also kept in localStorage, so the first paint already has it and the
// player's window follows a change made in the main one.
import { getCurrentWebview } from "@tauri-apps/api/webview";

import type { Theme } from "@/bindings/Theme";
import { isTauri } from "./ipc";

export const THEMES: { value: Exclude<Theme, "system">; label: string }[] = [
  { value: "dark", label: "Dark" },
  { value: "black", label: "Black" },
  { value: "light", label: "White" },
  { value: "sand", label: "Sand" },
  { value: "forest", label: "Forest" },
  { value: "ocean", label: "Ocean" },
  { value: "violet", label: "Violet" },
  { value: "ember", label: "Ember" },
];

const KEY = "tunr.theme";

/** "system" is what settings said before there was a choice: the first theme. */
export const themeName = (t: string | null | undefined) => THEMES.find((x) => x.value === t)?.value ?? "dark";

function show(theme: string): void {
  const root = document.documentElement;
  root.dataset["theme"] = theme;
  if (root.dataset["surface"] === "overlay" || !isTauri()) return;
  // What shows behind the page while the window is being resized.
  const rgb = getComputedStyle(root).getPropertyValue("--rgb-bg").trim().split(" ").map(Number);
  const [r = 11, g = 12, b = 16] = rgb;
  void Promise.resolve()
    .then(() => getCurrentWebview().setBackgroundColor([r, g, b, 255]))
    .catch(() => undefined);
}

export function applyTheme(theme: Theme): void {
  const name = themeName(theme);
  try {
    if (localStorage.getItem(KEY) !== name) localStorage.setItem(KEY, name);
  } catch {
    /* storage unavailable: only the first paint misses it */
  }
  show(name);
}

/** Call once, before the first render. `overlay`: the player's transparent window. */
export function startTheme(overlay: boolean): void {
  if (overlay) {
    document.documentElement.dataset["surface"] = "overlay";
    document.documentElement.classList.add("on-picture");
  }
  let saved: string | null = null;
  try {
    saved = localStorage.getItem(KEY);
  } catch {
    /* storage unavailable */
  }
  show(themeName(saved));
  window.addEventListener("storage", (e) => {
    if (e.key === KEY) show(themeName(e.newValue));
  });
}
