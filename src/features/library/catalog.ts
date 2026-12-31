// Database-backed library. Lists are read page by page (keyset cursors) from
// SQLite through IPC, so a 1M-entry playlist costs only what is on screen.
// The library combines every enabled source: one row per channel, movie or
// series, each keeping all its provider versions (see library.rs).
// Every hook also serves the development-only interface preview, so pages
// render one code path whichever source the content comes from.
import { useEffect, useMemo, useState } from "react";
import { useInfiniteQuery, useQuery } from "@tanstack/react-query";
import { create } from "zustand";

import type { ContentKind } from "@/bindings/ContentKind";
import type { FavoriteTarget } from "@/bindings/FavoriteTarget";
import type { ItemRef } from "@/bindings/ItemRef";
import type { GuideProgress } from "@/bindings/GuideProgress";
import type { ImportProgress } from "@/bindings/ImportProgress";
import type { MovieDetail } from "@/bindings/MovieDetail";
import type { LibraryChannel } from "@/bindings/LibraryChannel";
import type { LibraryMovie } from "@/bindings/LibraryMovie";
import type { LibraryQuery } from "@/bindings/LibraryQuery";
import type { LibrarySeries } from "@/bindings/LibrarySeries";
import type { PlaylistView } from "@/bindings/PlaylistView";
import type { ProviderView } from "@/bindings/ProviderView";
import type { SeriesDetail } from "@/bindings/SeriesDetail";
import type { SortOrder } from "@/bindings/SortOrder";
import { call, isTauri } from "@/lib/ipc";
import { queryKeys, refreshCatalog } from "@/lib/queryClient";
import { useLibrary } from "./libraryStore";
import { matches } from "./search";
import type { Category, Channel, Movie, Series } from "./types";

export const PAGE_SIZE = 200;

/* ------------------------------------------------------------ sources */

export function useProviders() {
  return useQuery({ queryKey: queryKeys.providers, queryFn: () => call("providers_list"), enabled: isTauri() });
}

/** The default source's playlist (else the first enabled one's): its import status is the one shown. */
export function pickPlaylist(providers: readonly ProviderView[]): { provider: ProviderView; playlist: PlaylistView } | null {
  const enabled = providers.filter((p) => p.enabled && p.playlists.length > 0);
  const p = enabled.find((x) => x.isDefault) ?? enabled[0];
  const playlist = p?.playlists[0];
  return p && playlist ? { provider: p, playlist } : null;
}

export type LibraryMode = "empty" | "preview" | "db";

export interface ActiveLibrary {
  mode: LibraryMode;
  /** The default source's playlist (status display); lists combine every enabled source. */
  playlistId: string | null;
  playlist: PlaylistView | null;
  /** Distinct items across enabled sources (counted by the database). */
  totals: { channels: number; movies: number; series: number } | null;
}

/** Latest progress per playlist, fed by `sources://progress` (see sourcesStore). */
interface ProgressStore {
  byPlaylist: Record<string, ImportProgress>;
  set: (p: ImportProgress) => void;
  setAll: (ps: ImportProgress[]) => void;
}

export const useImportProgress = create<ProgressStore>()((set) => ({
  byPlaylist: {},
  set: (p) => set((s) => ({ byPlaylist: { ...s.byPlaylist, [p.playlistId]: p } })),
  setAll: (ps) => set({ byPlaylist: Object.fromEntries(ps.map((p) => [p.playlistId, p])) }),
}));

/** Latest guide (XMLTV) import progress per playlist, fed by `sources://guide`. */
export const useGuideProgress = create<{ byPlaylist: Record<string, GuideProgress>; set: (p: GuideProgress) => void; setAll: (ps: GuideProgress[]) => void }>()(
  (set) => ({
    byPlaylist: {},
    set: (p) => set((s) => ({ byPlaylist: { ...s.byPlaylist, [p.playlistId]: p } })),
    setAll: (ps) => set({ byPlaylist: Object.fromEntries(ps.map((p) => [p.playlistId, p])) }),
  }),
);
export const isGuideLoading = (p: GuideProgress | undefined) => !!p && (p.phase === "queued" || p.phase === "downloading");

const ACTIVE_PHASES = new Set(["queued", "connecting", "authenticating", "downloading", "parsing", "importing", "finalizing"]);
export const isImporting = (p: ImportProgress | undefined) => !!p && ACTIVE_PHASES.has(p.phase);

function reportTotals(stats: unknown): ActiveLibrary["totals"] {
  if (!stats || typeof stats !== "object") return null;
  const s = stats as Record<string, unknown>;
  const n = (k: string) => (typeof s[k] === "number" ? (s[k] as number) : 0);
  return "channels" in s ? { channels: n("channels"), movies: n("movies"), series: n("series") } : null;
}

export function useActiveLibrary(): ActiveLibrary {
  const preview = useLibrary((s) => s.library);
  const providers = useProviders().data;
  const active = useMemo(() => pickPlaylist(providers ?? []), [providers]);
  // No subscription to import progress here: 28 components read this hook, and
  // progress ticks twice a second. Counts follow the periodic catalog refresh.
  const counted = useQuery({
    queryKey: [...queryKeys.catalog, "totals"],
    enabled: active !== null && preview.origin !== "preview",
    queryFn: () => call("library_totals", {}),
    staleTime: 60_000,
  }).data;

  if (preview.origin === "preview") {
    return {
      mode: "preview",
      playlistId: null,
      playlist: null,
      totals: { channels: preview.channels.length, movies: preview.movies.length, series: preview.series.length },
    };
  }
  if (!active) return { mode: "empty", playlistId: null, playlist: null, totals: null };
  return {
    mode: "db",
    playlistId: active.playlist.id,
    playlist: active.playlist,
    totals: counted ?? reportTotals(active.playlist.stats),
  };
}

/* ------------------------------------------------------------ helpers */

export function useDebounced<T>(value: T, ms = 250): T {
  const [v, setV] = useState(value);
  useEffect(() => {
    const t = setTimeout(() => setV(value), ms);
    return () => clearTimeout(t);
  }, [value, ms]);
  return v;
}

const QUALITIES = new Set(["SD", "HD", "FHD", "4K"]);

export function channelFromRow(r: LibraryChannel): Channel {
  const q = r.quality?.toUpperCase();
  return {
    id: `c${r.channelId}`,
    number: r.number == null ? 0 : Number(r.number),
    name: r.name,
    categoryId: r.category ?? "",
    ...(r.logo ? { logoUrl: r.logo } : {}),
    ...(q && QUALITIES.has(q) ? { quality: q as NonNullable<Channel["quality"]> } : {}),
    catchup: Number(r.catchupDays) > 0,
    programs: [],
    ref: { channelId: r.channelId, epgId: r.epgId, variants: r.variants, epgMapped: r.epgMapped },
    favorite: r.favorite,
  };
}

export function movieFromRow(r: LibraryMovie): Movie {
  return {
    id: `m${r.movieId}`,
    title: r.title,
    ...(r.year != null ? { year: r.year } : {}),
    genres: [],
    ...(r.poster ? { posterUrl: r.poster } : {}),
    addedAt: (r.addedAt ?? 0) * 1000,
    ...(r.progress != null ? { progress: r.progress } : {}),
    ref: { movieId: r.movieId, variants: r.variants },
    favorite: r.favorite,
  };
}

export function movieFromDetail(d: MovieDetail): Movie {
  return {
    id: `m${d.movieId}`,
    title: d.title,
    ...(d.year != null ? { year: d.year } : {}),
    genres: d.quality ? [d.quality] : [],
    ...(d.runtimeMin != null ? { durationMin: d.runtimeMin } : {}),
    ...(d.poster ? { posterUrl: d.poster } : {}),
    ...(d.overview ? { overview: d.overview } : {}),
    addedAt: 0,
    ...(d.progress != null ? { progress: d.progress } : {}),
    ref: { movieId: d.movieId },
    favorite: d.favorite,
  };
}

export function seriesFromRow(r: LibrarySeries): Series {
  return {
    id: `s${r.seriesId}`,
    title: r.title,
    ...(r.year != null ? { year: r.year } : {}),
    genres: [],
    ...(r.poster ? { posterUrl: r.poster } : {}),
    addedAt: (r.addedAt ?? 0) * 1000,
    seasons: [],
    ref: { seriesId: r.seriesId },
    favorite: r.favorite,
  };
}

export function seriesFromDetail(d: SeriesDetail): Series {
  return {
    id: `s${d.seriesId}`,
    title: d.title,
    ...(d.year != null ? { year: d.year } : {}),
    genres: [],
    ...(d.poster ? { posterUrl: d.poster } : {}),
    ...(d.overview ? { overview: d.overview } : {}),
    addedAt: 0,
    seasons: d.seasons.map((s) => ({
      number: s.number,
      episodes: s.episodes.map((e) => ({
        id: `e${e.episodeId}`,
        number: e.number,
        title: e.title,
        ...(e.runtimeMin != null ? { durationMin: e.runtimeMin } : {}),
        ...(e.airDate ? { airDate: e.airDate } : {}),
        ...(e.overview ? { overview: e.overview } : {}),
        ...(e.progress != null ? { progress: e.progress } : {}),
        ref: { episodeId: e.episodeId, available: e.variants > 0 },
      })),
    })),
    ref: { seriesId: d.seriesId },
    favorite: d.favorite,
  };
}

/* ------------------------------------------------------------ lists */

export interface ListFilter {
  /** Category name (merged across sources), or "all". */
  category: string;
  search: string;
  sort: SortOrder;
  favoritesOnly?: boolean;
  /** One source only (all enabled sources when absent). */
  playlistId?: string | null;
}

export interface PagedList<T> {
  items: T[];
  /** Known total for the current filter, when the database can say cheaply. */
  total: number | null;
  hasMore: boolean;
  loading: boolean;
  error: unknown;
  loadMore: () => void;
}

type ListCommand = "library_channels" | "library_movies" | "library_series";

const mapped = new WeakMap<object, { map: unknown; items: unknown[] }>();

function mapPage<Row, T>(rows: Row[], map: (r: Row) => T): T[] {
  const hit = mapped.get(rows);
  if (hit && hit.map === map) return hit.items as T[];
  const items = rows.map(map);
  mapped.set(rows, { map, items });
  return items;
}

function useDbPages<Row, T>(
  command: ListCommand,
  enabled: boolean,
  filter: ListFilter,
  map: (r: Row) => T,
  limit = PAGE_SIZE,
): Omit<PagedList<T>, "total"> {
  const search = filter.search.trim();
  const base: Omit<LibraryQuery, "cursor"> = {
    playlistId: filter.playlistId ?? null,
    category: filter.category === "all" || filter.category === "favorites" ? null : filter.category,
    sort: filter.sort,
    search: search === "" ? null : search,
    favoritesOnly: filter.favoritesOnly ?? filter.category === "favorites",
    limit,
  };
  const q = useInfiniteQuery({
    queryKey: [...queryKeys.catalog, command, base],
    enabled,
    initialPageParam: null as string | null,
    queryFn: ({ pageParam }) =>
      call(command, { query: { ...base, cursor: pageParam } }) as Promise<{ items: Row[]; nextCursor: string | null }>,
    getNextPageParam: (page) => page.nextCursor,
    // Keep the previous list on screen while a new filter loads.
    placeholderData: (prev) => prev,
    staleTime: 60_000,
  });
  // Pages map once: items already on screen keep their identity when the next
  // page arrives, so memoized cards do not re-render and the work stays per page.
  const items = useMemo(() => (q.data?.pages ?? []).flatMap((p) => mapPage(p.items, map)), [q.data, map]);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = q;
  return {
    items,
    hasMore: !!hasNextPage,
    loading: q.isPending || isFetchingNextPage,
    error: q.error,
    loadMore: () => {
      if (hasNextPage && !isFetchingNextPage) void fetchNextPage();
    },
  };
}

export function useCategories(kind: ContentKind, playlistId: string | null = null): { categories: Category[]; counts: Map<string, number> } {
  const { mode } = useActiveLibrary();
  const preview = useLibrary((s) => s.library);
  const q = useQuery({
    queryKey: [...queryKeys.catalog, "categories", kind, playlistId],
    enabled: mode === "db",
    queryFn: () => call("library_categories", { kind, playlistId }),
    staleTime: 60_000,
  });
  return useMemo(() => {
    if (mode === "preview" && kind === "live") {
      const counts = new Map<string, number>();
      for (const c of preview.channels) counts.set(c.categoryId, (counts.get(c.categoryId) ?? 0) + 1);
      return { categories: preview.liveCategories, counts };
    }
    // Merged by name across sources; empty ones are already left out.
    const rows = q.data ?? [];
    return {
      categories: rows.map((r) => ({ id: r.name, name: r.name })),
      counts: new Map(rows.map((r) => [r.name, r.items])),
    };
  }, [mode, kind, preview, q.data]);
}

const previewList = <T,>(all: T[], loading = false): PagedList<T> => ({
  items: all,
  total: all.length,
  hasMore: false,
  loading,
  error: null,
  loadMore: () => undefined,
});

export function useChannelList(filter: ListFilter, isFavorite: (c: Channel) => boolean): PagedList<Channel> {
  const { mode, totals } = useActiveLibrary();
  const preview = useLibrary((s) => s.library.channels);
  const counts = useCategories("live", filter.playlistId ?? null).counts;
  const db = useDbPages("library_channels", mode === "db", filter, channelFromRow);
  const local = useMemo(() => {
    if (mode !== "preview") return [];
    const q = filter.search;
    const list = preview.filter(
      (c) =>
        (filter.category === "all" || (filter.category === "favorites" ? isFavorite(c) : c.categoryId === filter.category)) &&
        (matches(c.name, q) || String(c.number).startsWith(q.trim())),
    );
    if (filter.sort === "title") list.sort((a, b) => a.name.localeCompare(b.name));
    else list.sort((a, b) => a.number - b.number);
    return list;
  }, [mode, preview, filter, isFavorite]);
  if (mode === "preview") return previewList(local);
  const total =
    filter.search.trim() !== "" || filter.category === "favorites"
      ? null
      : filter.category === "all" && filter.playlistId
        ? null
        : filter.category === "all"
        ? (totals?.channels ?? null)
        : (counts.get(filter.category) ?? null);
  return { ...db, total };
}

export function useMovieList(filter: ListFilter, limit = PAGE_SIZE): PagedList<Movie> {
  const { mode, totals } = useActiveLibrary();
  const preview = useLibrary((s) => s.library.movies);
  const counts = useCategories("movie").counts;
  const db = useDbPages("library_movies", mode === "db", filter, movieFromRow, limit);
  const favorites = useLibrary((s) => s.favorites);
  const local = useMemo(() => {
    if (mode !== "preview") return [];
    const list = preview.filter(
      (m) =>
        (filter.category === "all" || m.genres.includes(filter.category)) &&
        (!filter.favoritesOnly || favorites.has(m.id)) &&
        matches(m.title, filter.search),
    );
    if (filter.sort === "title") list.sort((a, b) => a.title.localeCompare(b.title));
    else list.sort((a, b) => b.addedAt - a.addedAt);
    return list.slice(0, limit === PAGE_SIZE ? undefined : limit);
  }, [mode, preview, filter, favorites, limit]);
  if (mode === "preview") return previewList(local);
  const total =
    filter.search.trim() !== "" || filter.favoritesOnly
      ? null
      : filter.category === "all"
        ? (totals?.movies ?? null)
        : (counts.get(filter.category) ?? null);
  return { ...db, total };
}

export function useSeriesList(filter: ListFilter, limit = PAGE_SIZE): PagedList<Series> {
  const { mode, totals } = useActiveLibrary();
  const preview = useLibrary((s) => s.library.series);
  const counts = useCategories("series").counts;
  const db = useDbPages("library_series", mode === "db", filter, seriesFromRow, limit);
  const favorites = useLibrary((s) => s.favorites);
  const local = useMemo(() => {
    if (mode !== "preview") return [];
    const list = preview.filter(
      (s) =>
        (filter.category === "all" || s.genres.includes(filter.category)) &&
        (!filter.favoritesOnly || favorites.has(s.id)) &&
        matches(s.title, filter.search),
    );
    if (filter.sort === "title") list.sort((a, b) => a.title.localeCompare(b.title));
    else list.sort((a, b) => b.addedAt - a.addedAt);
    return list.slice(0, limit === PAGE_SIZE ? undefined : limit);
  }, [mode, preview, filter, favorites, limit]);
  if (mode === "preview") return previewList(local);
  const total =
    filter.search.trim() !== "" || filter.favoritesOnly
      ? null
      : filter.category === "all"
        ? (totals?.series ?? null)
        : (counts.get(filter.category) ?? null);
  return { ...db, total };
}

/* ------------------------------------------------------------ favourites */

/** Optimistic favourite flips, keyed by view-model id, until lists refetch. */
const useFavoriteOverrides = create<{ flips: Record<string, boolean>; set: (id: string, v: boolean) => void; clear: () => void }>()(
  (set) => ({
    flips: {},
    set: (id, v) => set((s) => ({ flips: { ...s.flips, [id]: v } })),
    clear: () => set({ flips: {} }),
  }),
);

type Favable = { id: string; favorite?: boolean; ref?: { channelId?: number; movieId?: number; seriesId?: number } };

export function favoriteTarget(item: Favable): FavoriteTarget | null {
  const r = item.ref;
  if (!r) return null;
  if (r.channelId !== undefined) return { kind: "channel", id: r.channelId };
  if (r.movieId !== undefined) return { kind: "movie", id: r.movieId };
  if (r.seriesId !== undefined) return { kind: "series", id: r.seriesId };
  return null;
}

/** A favourite changed elsewhere (the player's heart): lists show it at once. */
export function noteFavorite(target: FavoriteTarget, on: boolean): void {
  useFavoriteOverrides.getState().set(`${target.kind[0]}${target.id}`, on);
  void refreshCatalog();
}

/** One favourites API for preview items (UI state) and database items (persisted). */
export function useFavorites() {
  const previewFavs = useLibrary((s) => s.favorites);
  const togglePreview = useLibrary((s) => s.toggleFavorite);
  const flips = useFavoriteOverrides((s) => s.flips);
  return useMemo(() => {
    const isFavorite = (item: Favable): boolean => {
      if (!item.ref) return previewFavs.has(item.id);
      return flips[item.id] ?? item.favorite ?? false;
    };
    const toggle = (item: Favable) => {
      const target = favoriteTarget(item);
      if (!target) {
        togglePreview(item.id);
        return;
      }
      useFavoriteOverrides.getState().set(item.id, !isFavorite(item));
      void call("favorite_toggle", { target })
        .then((now) => useFavoriteOverrides.getState().set(item.id, now))
        // The flip holds the server's answer, so it stays valid for lists that are
        // not re-read now (long lists refresh when next opened).
        .finally(() => void refreshCatalog());
    };
    return { isFavorite, toggle };
  }, [previewFavs, togglePreview, flips]);
}

/* ------------------------------------------------------------ details */

export function useMovieDetail(movieId: number | null) {
  return useQuery({
    queryKey: [...queryKeys.catalog, "movie", movieId],
    enabled: movieId !== null,
    queryFn: async () => {
      const id = movieId ?? 0;
      let d = await call("library_movie_detail", { id });
      // Xtream: fetch plot/runtime on demand (cached for a week by the backend).
      if (d.canEnrich && !d.overview && (await call("movie_load_info", { id }).catch(() => false))) {
        d = await call("library_movie_detail", { id });
      }
      return movieFromDetail(d);
    },
  });
}

export function useSeriesDetail(seriesId: number | null) {
  return useQuery({
    queryKey: [...queryKeys.catalog, "series", seriesId],
    enabled: seriesId !== null,
    queryFn: async () => {
      const id = seriesId ?? 0;
      let d = await call("catalog_series_detail", { id });
      // Xtream lists series without episodes; load them the first time it is
      // opened (and listings still to load, e.g. a series' other languages).
      const load = call("series_load_episodes", { id });
      if ((await (d.seasons.length === 0 ? load : load.catch(() => 0))) > 0) {
        d = await call("catalog_series_detail", { id });
      }
      return seriesFromDetail(d);
    },
  });
}

/**
 * Everything a movie page shows. Xtream sources give plot, credits and
 * artwork on demand: fetched once, the first time the page opens.
 */
export function useMoviePage(movieId: number | null) {
  return useQuery({
    queryKey: [...queryKeys.catalog, "movie-page", movieId],
    enabled: movieId !== null,
    queryFn: async () => {
      const id = movieId ?? 0;
      let p = await call("library_movie_page", { id });
      if (p.canEnrich && !p.overview && (await call("movie_load_info", { id }).catch(() => false))) {
        p = await call("library_movie_page", { id });
      }
      return p;
    },
    staleTime: 30_000,
  });
}

/** Everything a series page shows; Xtream episodes load the first time it opens. */
export function useSeriesPage(seriesId: number | null) {
  return useQuery({
    queryKey: [...queryKeys.catalog, "series-page", seriesId],
    enabled: seriesId !== null,
    queryFn: async () => {
      const id = seriesId ?? 0;
      let p = await call("library_series_page", { id });
      // Listings whose episodes aren't loaded yet (none, or another language's) load now.
      if ((await call("series_load_episodes", { id }).catch(() => 0)) > 0) {
        p = await call("library_series_page", { id });
      }
      return p;
    },
    staleTime: 30_000,
  });
}

/** Unfinished movies or episodes, most recent first. */
export function useContinueWatching(kind: "movie" | "episode", enabled = true) {
  return useQuery({
    queryKey: [...queryKeys.catalog, "continue", kind],
    enabled: enabled && isTauri(),
    queryFn: () => call("library_continue", { kind, limit: 20 }),
    staleTime: 30_000,
  });
}

/** Every provider version of an item, best first (only fetched when there is a choice). */
export function useVariants(item: ItemRef | null, enabled = true) {
  return useQuery({
    queryKey: [...queryKeys.catalog, "variants", item?.kind, item?.id],
    enabled: enabled && item !== null,
    queryFn: () => call("library_variants", { item: item ?? { kind: "movie", id: 0 } }),
    staleTime: 60_000,
  });
}

/** Parses a view-model id ("c12", "m5", "s9", "e3") back to its number. */
export function refNumber(id: string): number | null {
  const n = Number(id.slice(1));
  return Number.isInteger(n) && n > 0 ? n : null;
}
