import type { Channel, LibrarySnapshot, Movie, Series } from "./types";

export function normalize(s: string): string {
  return s
    .normalize("NFKD")
    .replace(/\p{Diacritic}/gu, "")
    .toLowerCase()
    .trim();
}

export function matches(text: string, query: string): boolean {
  const q = normalize(query);
  return q === "" || normalize(text).includes(q);
}

export interface SearchResults {
  channels: Channel[];
  movies: Movie[];
  series: Series[];
  total: number;
}

/**
 * In-memory search over the loaded snapshot. Stage 02 replaces this with the
 * SQLite FTS5 index; the result shape stays the same.
 */
export function searchLibrary(lib: LibrarySnapshot, query: string, limit = 5): SearchResults {
  if (normalize(query) === "") return { channels: [], movies: [], series: [], total: 0 };
  const channels = lib.channels.filter((c) => matches(c.name, query) || String(c.number) === query.trim());
  const movies = lib.movies.filter((m) => matches(m.title, query));
  const series = lib.series.filter((s) => matches(s.title, query));
  return {
    channels: channels.slice(0, limit),
    movies: movies.slice(0, limit),
    series: series.slice(0, limit),
    total: channels.length + movies.length + series.length,
  };
}
