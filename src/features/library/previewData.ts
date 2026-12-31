// DEVELOPMENT-ONLY interface preview data.
//
// Fictional names generated from word lists so the Stage 01 layouts can be
// inspected at realistic density. It is loaded only through a dynamic import
// guarded by `import.meta.env.DEV`, is never written to the database, and
// the UI marks it as preview data wherever it is shown.
import type { Category, Channel, LibrarySnapshot, Movie, Program, Series } from "./types";

function rng(seed: number) {
  let a = seed;
  return () => {
    a |= 0;
    a = (a + 0x6d2b79f5) | 0;
    let t = Math.imul(a ^ (a >>> 15), 1 | a);
    t = (t + Math.imul(t ^ (t >>> 7), 61 | t)) ^ t;
    return ((t ^ (t >>> 14)) >>> 0) / 4294967296;
  };
}

const CATEGORIES: (Category & { suffix: string; shows: string[] })[] = [
  { id: "news", name: "News", suffix: "News", shows: ["Morning Bulletin", "World Desk", "Market Watch", "Evening Report", "The Briefing", "Late Edition"] },
  { id: "sports", name: "Sports", suffix: "Sport", shows: ["Matchday Live", "Highlights Hour", "The Paddock", "Courtside", "Season Preview", "Post-Match"] },
  { id: "movies", name: "Movies", suffix: "Cinema", shows: ["Feature Presentation", "Classic Matinee", "Double Bill", "Director's Cut", "Midnight Movie"] },
  { id: "documentary", name: "Documentary", suffix: "Docs", shows: ["Wild Coasts", "Engineering Giants", "Hidden Cities", "Deep Time", "The Workshop"] },
  { id: "kids", name: "Kids", suffix: "Kids", shows: ["Paper Planes", "Moonbeam Club", "Little Builders", "Story Hour", "Puzzle Park"] },
  { id: "music", name: "Music", suffix: "Music", shows: ["Studio Sessions", "Top Rotation", "Unplugged", "Night Shift Mix", "Live at the Hall"] },
  { id: "entertainment", name: "Entertainment", suffix: "One", shows: ["Saturday Stage", "The Quiz Room", "Home Kitchen", "Talk Tonight", "Open House"] },
  { id: "lifestyle", name: "Lifestyle", suffix: "Living", shows: ["Garden Notes", "Table for Two", "Weekend Escapes", "Fresh Start", "Design Matters"] },
];

const BRANDS = [
  "Meridian", "Northline", "Harbor", "Atlas", "Ember", "Granite", "Lumen", "Summit", "Vantage", "Orchard",
  "Beacon", "Solace", "Driftwood", "Keystone", "Pinnacle", "Riverside", "Halcyon", "Juniper", "Quarry", "Marlow",
];

const ADJ = ["Silent", "Last", "Golden", "Northern", "Hollow", "Broken", "Distant", "Velvet", "Burning", "Quiet", "Hidden", "Iron", "Winter", "Paper", "Midnight", "Glass", "Wild", "Long"];
const NOUN = ["Harbour", "Signal", "Orchard", "Frontier", "Archive", "Tide", "Meridian", "Corridor", "Lantern", "Horizon", "Ledger", "Garden", "Crossing", "Summit", "Canyon", "Echo", "Assembly", "Station"];
const GENRES = ["Action", "Drama", "Comedy", "Thriller", "Sci-Fi", "Documentary", "Animation", "Romance", "Crime", "Family"];
const EPISODE_WORDS = ["Arrival", "Ground Rules", "The Offer", "Crossroads", "Old Debts", "Night Watch", "Second Chances", "The Long Way", "Fault Lines", "Homecoming", "Inventory", "Open Water"];

function pick<T>(r: () => number, list: readonly T[]): T {
  return list[Math.floor(r() * list.length)] as T;
}

function schedule(r: () => number, shows: string[], now: number): Program[] {
  const slot = 30 * 60_000;
  let t = Math.floor(now / slot) * slot - slot * (1 + Math.floor(r() * 4));
  const out: Program[] = [];
  while (t < now + 8 * 3_600_000) {
    const length = slot * (1 + Math.floor(r() * 3));
    out.push({ title: pick(r, shows), start: t, end: t + length, description: "Preview guide entry — not real programme data." });
    t += length;
  }
  return out;
}

export function buildPreviewLibrary(now = Date.now()): LibrarySnapshot {
  const r = rng(20261201);
  const channels: Channel[] = [];
  let number = 101;
  for (const cat of CATEGORIES) {
    const count = 10 + Math.floor(r() * 12);
    const used = new Set<string>();
    for (let i = 0; i < count; i++) {
      let name = `${pick(r, BRANDS)} ${cat.suffix}`;
      if (used.has(name)) name = `${name} ${2 + Math.floor(r() * 3)}`;
      if (used.has(name)) continue;
      used.add(name);
      channels.push({
        id: `ch-${number}`,
        number: number++,
        name,
        categoryId: cat.id,
        quality: pick(r, ["HD", "FHD", "FHD", "4K", "SD"] as const),
        catchup: r() < 0.35,
        programs: schedule(r, cat.shows, now),
      });
    }
  }

  const day = 86_400_000;
  const movies: Movie[] = Array.from({ length: 84 }, (_, i) => {
    const title = r() < 0.5 ? `The ${pick(r, ADJ)} ${pick(r, NOUN)}` : `${pick(r, ADJ)} ${pick(r, NOUN)}`;
    const g1 = pick(r, GENRES);
    const g2 = pick(r, GENRES);
    return {
      id: `mv-${i}`,
      title,
      year: 1978 + Math.floor(r() * 48),
      genres: g1 === g2 ? [g1] : [g1, g2],
      durationMin: 84 + Math.floor(r() * 70),
      overview: "Preview item generated for interface review. Real titles, artwork and synopses arrive with source import and metadata enrichment.",
      addedAt: now - Math.floor(r() * 60) * day,
      ...(i % 17 === 3 ? { progress: 0.15 + r() * 0.7 } : {}),
    };
  });

  const series: Series[] = Array.from({ length: 30 }, (_, i) => {
    const seasons = Array.from({ length: 1 + Math.floor(r() * 4) }, (_, s) => ({
      number: s + 1,
      episodes: Array.from({ length: 6 + Math.floor(r() * 5) }, (_, e) => ({
        id: `se-${i}-${s + 1}-${e + 1}`,
        number: e + 1,
        title: pick(r, EPISODE_WORDS),
        durationMin: 38 + Math.floor(r() * 24),
        airDate: `${2015 + s}-${String(1 + Math.floor(r() * 12)).padStart(2, "0")}-${String(1 + Math.floor(r() * 28)).padStart(2, "0")}`,
        overview: "Preview episode for interface review.",
        ...(i % 7 === 1 && s === 0 && e < 3 ? { progress: e < 2 ? 1 : 0.4 } : {}),
      })),
    }));
    return {
      id: `sr-${i}`,
      title: `${pick(r, NOUN)}${r() < 0.4 ? ` ${pick(r, ["Street", "Bay", "House", "Line", "Unit"])}` : ""}`,
      year: 2012 + Math.floor(r() * 14),
      genres: [pick(r, GENRES)],
      overview: "Preview series generated for interface review.",
      addedAt: now - Math.floor(r() * 45) * day,
      seasons,
    };
  });

  return {
    origin: "preview",
    liveCategories: CATEGORIES.map(({ id, name }) => ({ id, name })),
    channels,
    movies,
    series,
  };
}
