import { create } from "zustand";

export type View =
  | "home"
  | "live"
  | "movies"
  | "series"
  | "favorites"
  | "history"
  | "multiview"
  | "recordings"
  | "downloads"
  | "library"
  | "settings";
export type SettingsTab =
  | "general"
  | "sources"
  | "playback"
  | "guide"
  | "recordings"
  | "metadata"
  | "privacy"
  | "storage"
  | "diagnostics"
  | "lab"
  | "about"
  | "preview";

/**
 * An item to reveal after navigating (e.g. chosen from global search). For
 * imported content `id` is "c<channelId>", "m<movieId>" or "s<seriesId>" and
 * `title` lets paged lists filter down to it.
 */
export type Focus = { kind: "channel" | "movie" | "series"; id: string; title?: string } | null;

interface NavState {
  view: View;
  settingsTab: SettingsTab;
  focus: Focus;
  /** A movie's or series' own page is open: it takes the whole window. */
  detailOpen: boolean;
  setDetailOpen: (open: boolean) => void;
  setView: (view: View) => void;
  openSettings: (tab: SettingsTab) => void;
  reveal: (focus: NonNullable<Focus>) => void;
  clearFocus: () => void;
}

const VIEW_FOR: Record<NonNullable<Focus>["kind"], View> = { channel: "live", movie: "movies", series: "series" };

export const useNav = create<NavState>()((set) => ({
  view: "home",
  settingsTab: "general",
  focus: null,
  detailOpen: false,
  setDetailOpen: (detailOpen) => set({ detailOpen }),
  setView: (view) => set({ view }),
  openSettings: (settingsTab) => set({ view: "settings", settingsTab }),
  reveal: (focus) => set({ view: VIEW_FOR[focus.kind], focus }),
  clearFocus: () => set({ focus: null }),
}));

const VIEWS: readonly View[] = ["home", "live", "movies", "series", "favorites", "history", "multiview", "recordings", "downloads", "library", "settings"];
const TABS: readonly SettingsTab[] = ["general", "sources", "playback", "guide", "recordings", "metadata", "privacy", "storage", "diagnostics", "lab", "preview"];

/**
 * Restores the section and settings tab the user last had open, then saves
 * them whenever they change. Saving starts only after the restore, so the
 * default view never overwrites what was stored. Returns the unsubscribe.
 */
export async function restoreUiState(
  load: () => Promise<{ view: string; settingsTab: string }>,
  save: (ui: { view: View; settingsTab: SettingsTab }) => Promise<unknown>,
  delayMs = 400,
): Promise<() => void> {
  try {
    const ui = await load();
    const s = useNav.getState();
    // The user may already have moved on while this loaded.
    if (s.view === "home" && s.focus === null) {
      const view = (VIEWS as readonly string[]).includes(ui.view) ? (ui.view as View) : "home";
      // The playback lab starts the engine: never reopen it unasked.
      const settingsTab = (TABS as readonly string[]).includes(ui.settingsTab) && ui.settingsTab !== "lab" ? (ui.settingsTab as SettingsTab) : "general";
      useNav.setState({ view, settingsTab });
    }
  } catch {
    // Nothing stored or unreadable: start at Home.
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const off = useNav.subscribe((s, prev) => {
    if (s.view === prev.view && s.settingsTab === prev.settingsTab) return;
    clearTimeout(timer);
    timer = setTimeout(() => void save({ view: s.view, settingsTab: s.settingsTab }).catch(() => undefined), delayMs);
  });
  return () => {
    clearTimeout(timer);
    off();
  };
}
