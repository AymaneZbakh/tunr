// What the left-hand panels show: whether the main menu is collapsed, and
// the category picked in each section. Selections live here (not in the pages) so the category panel beside the page and the
// page itself share them, and a section reopens on the category left open.
import { create } from "zustand";

/** Which channels Live TV lists. */
export type LiveScope = { kind: "all" } | { kind: "favorites" } | { kind: "recent" } | { kind: "category"; name: string };

const NAV_KEY = "tunr.nav.collapsed";

function read(key: string): string | null {
  try {
    return localStorage.getItem(key);
  } catch {
    return null;
  }
}

function write(key: string, value: string) {
  try {
    localStorage.setItem(key, value);
  } catch {
    // Storage unavailable: the choice lasts for this session only.
  }
}

interface BrowseState {
  /** Main menu collapsed to icons; null follows the window width. */
  navCollapsed: boolean | null;
  liveScope: LiveScope;
  /** Live TV limited to one source's playlist; null: every source. */
  livePlaylist: string | null;
  movieCategory: string;
  seriesCategory: string;
  setNavCollapsed: (collapsed: boolean) => void;
  setLiveScope: (scope: LiveScope) => void;
  setLivePlaylist: (id: string | null) => void;
  setMovieCategory: (id: string) => void;
  setSeriesCategory: (id: string) => void;
}

const storedNav = read(NAV_KEY);

export const useBrowse = create<BrowseState>()((set) => ({
  navCollapsed: storedNav === "1" ? true : storedNav === "0" ? false : null,
  liveScope: { kind: "all" },
  livePlaylist: null,
  movieCategory: "all",
  seriesCategory: "all",
  setNavCollapsed: (collapsed) => {
    write(NAV_KEY, collapsed ? "1" : "0");
    set({ navCollapsed: collapsed });
  },
  setLiveScope: (liveScope) => set({ liveScope }),
  setLivePlaylist: (livePlaylist) => set({ livePlaylist }),
  setMovieCategory: (movieCategory) => set({ movieCategory }),
  setSeriesCategory: (seriesCategory) => set({ seriesCategory }),
}));
