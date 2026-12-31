import { create } from "zustand";

import { EMPTY_LIBRARY, type LibrarySnapshot } from "./types";

const PREVIEW_KEY = "tunr.dev.interfacePreview";

/** True only in `vite dev` builds; preview data is tree-shaken from production. */
export const PREVIEW_AVAILABLE = import.meta.env.DEV;

interface LibraryState {
  library: LibrarySnapshot;
  previewEnabled: boolean;
  /**
   * Favourites are UI state for now. Persisting them (and history/resume)
   * belongs to the library stage, alongside real imported content.
   */
  favorites: ReadonlySet<string>;
  /** Channel the user last started, for the "now playing" indicator. */
  playingChannelId: string | null;
  setPreview: (enabled: boolean) => Promise<void>;
  toggleFavorite: (id: string) => void;
  setPlaying: (id: string | null) => void;
}

export const useLibrary = create<LibraryState>()((set, get) => ({
  library: EMPTY_LIBRARY,
  previewEnabled: false,
  favorites: new Set(),
  playingChannelId: null,
  setPreview: async (enabled) => {
    if (!PREVIEW_AVAILABLE) return;
    localStorage.setItem(PREVIEW_KEY, enabled ? "1" : "0");
    if (!enabled) {
      set({ library: EMPTY_LIBRARY, previewEnabled: false, favorites: new Set(), playingChannelId: null });
      return;
    }
    const { buildPreviewLibrary } = await import("./previewData");
    const library = buildPreviewLibrary();
    const favorites = new Set([
      ...library.channels.filter((_, i) => i % 9 === 2).map((c) => c.id),
      ...library.movies.filter((_, i) => i % 11 === 4).map((m) => m.id),
      ...library.series.filter((_, i) => i % 6 === 2).map((s) => s.id),
    ]);
    set({ library, previewEnabled: true, favorites, playingChannelId: library.channels[3]?.id ?? null });
  },
  toggleFavorite: (id) => {
    const next = new Set(get().favorites);
    if (next.has(id)) next.delete(id);
    else next.add(id);
    set({ favorites: next });
  },
  setPlaying: (id) => set({ playingChannelId: id }),
}));

/** Restores the dev preview toggle from the last session. */
export function initLibrary(): void {
  if (PREVIEW_AVAILABLE && localStorage.getItem(PREVIEW_KEY) === "1") {
    void useLibrary.getState().setPreview(true);
  }
}
