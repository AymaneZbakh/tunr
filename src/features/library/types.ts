// UI-side view models for library content, filled from the database (see
// catalog.ts) or, in development builds only, from the interface preview.

export interface Category {
  id: string;
  name: string;
}

export interface Program {
  title: string;
  /** Unix ms */
  start: number;
  end: number;
  description?: string;
}

export interface Channel {
  id: string;
  number: number;
  name: string;
  categoryId: string;
  logoUrl?: string;
  quality?: "SD" | "HD" | "FHD" | "4K";
  catchup: boolean;
  /** Guide entries in time order (may be empty when no EPG is mapped). */
  programs: Program[];
  /** Database identity (absent for preview items). */
  ref?: { channelId: number; epgId: string | null; variants: number; epgMapped?: boolean };
  /** Favourite state as loaded from the database. */
  favorite?: boolean;
}

export interface Movie {
  id: string;
  title: string;
  year?: number;
  rating?: number;
  genres: string[];
  durationMin?: number;
  posterUrl?: string;
  overview?: string;
  addedAt: number;
  /** 0–1 watch progress, absent when never started. */
  progress?: number;
  /** `variants`: provider versions, when the listing reported them. */
  ref?: { movieId: number; variants?: number };
  favorite?: boolean;
}

export interface Episode {
  id: string;
  number: number;
  title: string;
  durationMin?: number;
  airDate?: string;
  overview?: string;
  progress?: number;
  ref?: { episodeId: number; available: boolean };
}

export interface Season {
  number: number;
  episodes: Episode[];
}

export interface Series {
  id: string;
  title: string;
  year?: number;
  rating?: number;
  genres: string[];
  posterUrl?: string;
  overview?: string;
  addedAt: number;
  seasons: Season[];
  ref?: { seriesId: number };
  favorite?: boolean;
}

export interface LibrarySnapshot {
  /** "empty": no preview loaded. "preview": development-only sample data. Imported content is paged from SQLite instead (catalog.ts). */
  origin: "empty" | "preview";
  liveCategories: Category[];
  channels: Channel[];
  movies: Movie[];
  series: Series[];
}

export const EMPTY_LIBRARY: LibrarySnapshot = {
  origin: "empty",
  liveCategories: [],
  channels: [],
  movies: [],
  series: [],
};

export function currentProgram(channel: Channel, now: number): Program | undefined {
  return channel.programs.find((p) => p.start <= now && p.end > now);
}

export function nextProgram(channel: Channel, now: number): Program | undefined {
  return channel.programs.find((p) => p.start > now);
}
