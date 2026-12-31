// Makes the WebView behave like a desktop app instead of a browser page:
// no browser right-click menu (Back / Refresh / Save as / Print / Inspect)
// and no browser shortcuts that make no sense inside TUNR.

function isEditable(target: EventTarget | null): boolean {
  if (!(target instanceof HTMLElement)) return false;
  if (target.isContentEditable) return true;
  if (target instanceof HTMLTextAreaElement) return !target.readOnly && !target.disabled;
  if (target instanceof HTMLInputElement) {
    const textual = ["text", "search", "url", "email", "password", "number", "tel", ""].includes(target.type);
    return textual && !target.readOnly && !target.disabled;
  }
  return false;
}

/** Browser shortcuts swallowed in every build. */
function isBrowserShortcut(e: KeyboardEvent): boolean {
  const key = e.key.toLowerCase();
  const ctrl = e.ctrlKey || e.metaKey;
  if (e.altKey && (key === "arrowleft" || key === "arrowright")) return true; // history back/forward
  if (key === "browserback" || key === "browserforward") return true;
  if (ctrl && ["p", "s", "u", "o", "j", "g", "h"].includes(key)) return true; // print, save, source, open, downloads, find-next, history
  if (ctrl && e.shiftKey && ["p", "s", "delete", "b"].includes(key)) return true;
  return false;
}

/** Reload shortcuts: blocked in release builds only, so dev can still hard-refresh. */
function isReloadShortcut(e: KeyboardEvent): boolean {
  const key = e.key.toLowerCase();
  return key === "f5" || ((e.ctrlKey || e.metaKey) && key === "r");
}

export function installDesktopShell(): void {
  document.addEventListener("contextmenu", (e) => {
    // TUNR's own context menus call preventDefault themselves; text fields keep
    // Cut/Copy/Paste. In dev, Shift + right-click still opens the inspector menu.
    if (isEditable(e.target)) return;
    if (import.meta.env.DEV && e.shiftKey) return;
    e.preventDefault();
  });

  window.addEventListener(
    "keydown",
    (e) => {
      if (isBrowserShortcut(e) || (!import.meta.env.DEV && isReloadShortcut(e))) e.preventDefault();
    },
    { capture: true },
  );

  // Dropping a file onto the window would navigate the WebView to it.
  window.addEventListener("dragover", (e) => e.preventDefault());
  window.addEventListener("drop", (e) => e.preventDefault());
}
