import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen, within } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { MatchView } from "@/bindings/MatchView";
import type { MetadataView } from "@/bindings/MetadataView";
import type { MoviePage } from "@/bindings/MoviePage";
import type { SeriesPage } from "@/bindings/SeriesPage";
import type { VariantView } from "@/bindings/VariantView";
import type { Movie, Series } from "@/features/library/types";
import { SeriesDetailView } from "@/features/series/SeriesPage";
import { createQueryClient } from "@/lib/queryClient";
import { DEFAULT_SETTINGS } from "@/lib/settings";
import { MovieDetailPage } from "./MoviesPage";

const playlist = { id: "pl", name: "pl", epgUrl: null, lastSyncAt: null, syncStatus: "ok", syncError: null, stats: null, epgStatus: "never", epgSyncedAt: null, epgError: null, epgStats: {} };
const provider = { id: "p", kind: "m3u", name: "p", config: {}, hasSecret: false, enabled: true, isDefault: true, createdAt: 0, updatedAt: 0, playlists: [playlist] };

type Call = { cmd: string; args: Record<string, unknown> };

/** IPC with the page call held open until `release` runs; records every call. */
function mockPage<T>(command: string, value: T) {
  let release = () => {};
  const gate = new Promise<void>((r) => (release = r));
  const calls: Call[] = [];
  mockIPC(async (cmd, args) => {
    calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
    if (cmd === "providers_list") return [provider];
    if (cmd === "library_totals") return { channels: 0, movies: 1, series: 1 };
    if (cmd === "player_attach") return { engine: "test", version: "0" };
    if (cmd === "player_play_item") return { title: "x", live: false, resumedFrom: null };
    if (cmd === "settings_get") return { ...DEFAULT_SETTINGS, onlineMetadata: true };
    if (cmd.startsWith("metadata_")) return null;
    if (cmd === command) {
      await gate;
      return value;
    }
    throw new Error(`unexpected command ${cmd}`);
  });
  return { release: () => release(), calls };
}

const wrap = (ui: React.ReactNode) => render(<QueryClientProvider client={createQueryClient()}>{ui}</QueryClientProvider>);

const variant = (id: number, source: string, quality: string | null, language: string | null, container: string | null): VariantView => ({
  id, playlistId: source, source, name: `${source} entry`, quality, language, container, category: null, number: null,
});

const NO_METADATA: MetadataView = {
  matches: [], suggestion: null, rating: null, genres: [], genresSource: null, overview: null, overviewSource: null,
  year: null, yearSource: null, poster: null, posterLarge: null, posterSource: null, correctedTitle: null, correctedYear: null,
};

const tvmaze = (over: Partial<MatchView> = {}): MatchView => ({
  service: "tvmaze", name: "TVmaze", externalId: "179", url: "https://www.tvmaze.com/shows/179/the-wire", status: "matched",
  confidence: 0.95, evidence: ["title", "year 2002"], method: "automatic", title: "The Wire", year: 2002,
  license: "CC BY-SA 4.0", attribution: "Data and images from TVmaze (CC BY-SA)", ...over,
});

const moviePage = (over: Partial<MoviePage> = {}): MoviePage => ({
  movieId: 7, variantId: 70, title: "Heat", year: 1995, overview: "A crew of thieves and the detective chasing them.",
  poster: null, rating: 8.3, runtimeMin: 170, quality: "fhd", container: "mkv", favorite: false, progress: null, canEnrich: false,
  backdrop: null, genres: [], cast: [], director: null, languages: [], source: "Alpha", lastVersion: null,
  versions: [variant(70, "Alpha", "fhd", "en", "mkv"), variant(71, "Beta", "4k", "fr", null)],
  resume: null, completed: false, metadata: NO_METADATA, ...over,
});

describe("movie page", () => {
  it("shows what the grid knew at once, then fills in place", async () => {
    const page = moviePage();
    const { release } = mockPage("library_movie_page", page);
    const initial: Movie = { id: "m7", title: "Heat", year: 1995, genres: [], addedAt: 0, ref: { movieId: 7, variants: 2 }, favorite: false };

    wrap(<MovieDetailPage id="m7" initial={initial} />);
    const heading = await screen.findByRole("heading", { name: "Heat" });
    expect(screen.queryByText(page.overview!)).toBeNull();

    release();
    expect(await screen.findByText(page.overview!)).toBeInTheDocument();
    expect(screen.getByText(/2h 50m/)).toBeInTheDocument();
    // The provider listed a rating of 8.3, but nothing verified it: it is not shown.
    expect(screen.queryByText("8.3")).toBeNull();
    expect(screen.getByText(/Not identified/)).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: "Heat" })).toBe(heading);
  });

  it("does not show fields the sources did not give", async () => {
    const { release } = mockPage("library_movie_page", moviePage({ rating: null, runtimeMin: null, overview: null }));
    wrap(<MovieDetailPage id="m7" />);
    release();
    await screen.findByRole("heading", { name: "Heat" });
    expect(await screen.findByRole("radiogroup", { name: "Versions" })).toBeInTheDocument();
    // No credits rows (director, cast, languages) at all.
    expect(screen.queryAllByRole("term")).toHaveLength(0);
    // What the source states, in words; a format it did not state is left out, not guessed.
    const beta = screen.getByRole("radio", { name: /Beta/ });
    expect(within(beta).getByText("4K")).toBeInTheDocument();
    expect(within(beta).getByText("French")).toBeInTheDocument();
    expect(within(beta).queryByText(/mkv|mp4|—/i)).toBeNull();
    const alpha = screen.getByRole("radio", { name: /Alpha/ });
    expect(within(alpha).getByText("mkv")).toBeInTheDocument();
    expect(within(alpha).getByText("Best match")).toBeInTheDocument();
  });

  it("lists every version and plays the one picked", async () => {
    const { release, calls } = mockPage("library_movie_page", moviePage({ cast: ["Al Pacino", "Robert De Niro"], director: "Michael Mann", languages: ["en", "fr"] }));
    wrap(<MovieDetailPage id="m7" />);
    release();
    expect(await screen.findByText("Michael Mann")).toBeInTheDocument();
    expect(screen.getByText("Al Pacino, Robert De Niro")).toBeInTheDocument();
    expect(screen.getByText("EN · FR")).toBeInTheDocument();
    expect(screen.getAllByRole("radio")).toHaveLength(2);

    fireEvent.click(screen.getByRole("radio", { name: /Beta/ }));
    fireEvent.click(screen.getByRole("button", { name: "Play" }));
    await new Promise((r) => setTimeout(r, 0));
    const play = calls.filter((c) => c.cmd === "player_play_item");
    expect(play.at(-1)?.args).toMatchObject({ item: { kind: "movie", id: 7 }, variant: 71, fromStart: false });

    fireEvent.click(screen.getByRole("button", { name: "Play the Alpha version" }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.filter((c) => c.cmd === "player_play_item").at(-1)?.args).toMatchObject({ variant: 70 });
  });

  it("offers resume and play from the beginning", async () => {
    const { release, calls } = mockPage("library_movie_page", moviePage({ resume: { positionMs: 750_000, durationMs: 10_200_000 } }));
    wrap(<MovieDetailPage id="m7" />);
    release();
    expect(await screen.findByRole("button", { name: "Resume from 12:30" })).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Play from beginning" }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.filter((c) => c.cmd === "player_play_item").at(-1)?.args).toMatchObject({ fromStart: true });
  });
});

const ep = (episodeId: number, number: number, title: string, progress: number | null = null) => ({
  episodeId, number, title, runtimeMin: 60, airDate: null, overview: `About ${title}`, still: null, progress, variants: 1, versions: [],
});

const seriesPage = (over: Partial<SeriesPage> = {}): SeriesPage => ({
  seriesId: 4, title: "The Wire", year: 2002, overview: "Baltimore, from every side.", poster: null, rating: null, favorite: false,
  backdrop: null, genres: ["Drama"], cast: [], director: null, languages: [], sources: ["Alpha"],
  seasons: [
    { seasonId: 41, number: 1, name: null, episodes: [ep(40, 1, "The Target", 1), ep(42, 2, "The Detail", 0.4)] },
    { seasonId: 43, number: 2, name: null, episodes: [ep(44, 1, "Ebb Tide")] },
    { seasonId: 45, number: 0, name: null, episodes: [ep(46, 1, "Prequel")] },
  ],
  metadata: NO_METADATA,
  upNext: { episodeId: 42, seriesId: 4, seriesTitle: "The Wire", season: 1, number: 2, title: "The Detail", still: null, reason: "resume", resume: { positionMs: 1_440_000, durationMs: 3_600_000 } },
  ...over,
});

describe("series page", () => {
  it("shows a series at once and fills its seasons in place", async () => {
    const { release } = mockPage("library_series_page", seriesPage());
    const initial: Series = { id: "s4", title: "The Wire", year: 2002, genres: [], addedAt: 0, seasons: [], ref: { seriesId: 4 }, favorite: false };
    wrap(<SeriesDetailView id="s4" initial={initial} />);
    const heading = await screen.findByRole("heading", { name: "The Wire" });
    expect(screen.getByLabelText("Loading seasons and episodes")).toBeInTheDocument();

    release();
    expect(await screen.findByText("The Target")).toBeInTheDocument();
    expect(screen.queryByLabelText("Loading seasons and episodes")).toBeNull();
    expect(screen.getByRole("heading", { name: "The Wire" })).toBe(heading);
  });

  it("marks watched episodes, resumes up next and switches seasons (specials last)", async () => {
    const { release, calls } = mockPage("library_series_page", seriesPage());
    wrap(<SeriesDetailView id="s4" />);
    release();
    await screen.findByText("The Target");
    expect(screen.getByText("Watched")).toBeInTheDocument();
    expect(screen.getByText("Up next")).toBeInTheDocument();
    const tabs = screen.getAllByRole("tab").map((t) => t.textContent);
    expect(tabs).toEqual(["Season 1", "Season 2", "Specials"]);

    fireEvent.click(screen.getByRole("button", { name: "Resume from 24:00" }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.filter((c) => c.cmd === "player_play_item").at(-1)?.args).toMatchObject({ item: { kind: "episode", id: 42 }, fromStart: false });

    fireEvent.click(screen.getByRole("tab", { name: "Season 2" }));
    expect(await screen.findByText("Ebb Tide")).toBeInTheDocument();
    expect(screen.queryByText("The Target")).toBeNull();
  });

  it("opens an episode's details with its own actions", async () => {
    const { release, calls } = mockPage("library_series_page", seriesPage());
    wrap(<SeriesDetailView id="s4" />);
    release();
    await screen.findByText("The Detail");
    fireEvent.click(screen.getByText("The Detail"));
    expect(screen.getByText("40% watched")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.filter((c) => c.cmd === "player_play_item").at(-1)?.args).toMatchObject({ item: { kind: "episode", id: 42 }, fromStart: false });
  });
});

describe("series languages", () => {
  const inLangs = (id: number, number: number, title: string, langs: string[]) => ({
    ...ep(id, number, title),
    versions: langs.map((language, i) => ({ variantId: id * 10 + i, language, title: language === "fr" ? `${title} (FR)` : title })),
  });
  const robot = () =>
    seriesPage({
      title: "Mr Robot",
      languages: ["es", "fr"],
      upNext: null,
      seasons: [
        {
          seasonId: 1,
          number: 1,
          name: null,
          episodes: [inLangs(10, 1, "Hello Friend", ["es", "fr"]), inLangs(11, 2, "Ones and Zeroes", ["es", "fr"]), inLangs(12, 3, "Da3m0ns", ["es"])],
        },
      ],
    });

  it("shows one language at a time, the most offered first, and switches", async () => {
    localStorage.clear();
    const { release, calls } = mockPage("library_series_page", robot());
    wrap(<SeriesDetailView id="s5" />);
    release();
    await screen.findByText("Hello Friend");
    expect(screen.getByRole("button", { name: "Language: Spanish" })).toBeInTheDocument();
    expect(screen.getByText("3 episodes")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: "Language: Spanish" }));
    const options = (await screen.findAllByRole("menuitemradio")).map((o) => o.textContent);
    expect(options).toEqual(["Spanish", "French"]);
    fireEvent.click(screen.getByRole("menuitemradio", { name: "French" }));
    expect(await screen.findByText("2 episodes")).toBeInTheDocument();
    expect(screen.queryByText("Da3m0ns")).toBeNull();
    // Named as the French copies name them.
    expect(screen.getByText("Ones and Zeroes (FR)")).toBeInTheDocument();
    expect(screen.queryByText("Ones and Zeroes")).toBeNull();

    fireEvent.click(screen.getByText("Hello Friend (FR)"));
    fireEvent.click(screen.getByRole("button", { name: "Play" }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.filter((c) => c.cmd === "player_play_item").at(-1)?.args).toMatchObject({ item: { kind: "episode", id: 10 }, variant: 101 });
    expect(localStorage.getItem("tunr.series-language.s5")).toBe("fr");
  });

  it("opens in the preferred language when the series has it", async () => {
    localStorage.clear();
    const { release } = mockPage("library_series_page", robot());
    mockIPC(async (cmd) => {
      if (cmd === "settings_get") return { ...DEFAULT_SETTINGS, preferredLanguage: "fr" };
      if (cmd === "library_series_page") return robot();
      if (cmd === "providers_list") return [provider];
      if (cmd === "library_totals") return { channels: 0, movies: 1, series: 1 };
      return null;
    });
    wrap(<SeriesDetailView id="s5" />);
    release();
    expect(await screen.findByRole("button", { name: "Language: French" })).toBeInTheDocument();
    expect(screen.queryByText("Da3m0ns")).toBeNull();
  });
});

describe("identification", () => {
  it("shows a verified rating with its source, and external data only where the sources had none", async () => {
    const metadata: MetadataView = {
      ...NO_METADATA,
      matches: [tvmaze()],
      rating: { value: 9.3, scale: 10, source: "TVmaze", url: "https://www.tvmaze.com/shows/179/the-wire" },
      genres: ["Crime"], genresSource: "TVmaze", overview: "Drugs, Baltimore and the police.", overviewSource: "TVmaze",
    };
    const { release } = mockPage("library_series_page", seriesPage({ rating: 6.1, overview: null, genres: [], metadata }));
    wrap(<SeriesDetailView id="s4" />);
    release();
    expect(await screen.findByText("9.3")).toBeInTheDocument();
    expect(screen.queryByText("6.1")).toBeNull();
    expect(screen.getByText("Drugs, Baltimore and the police.")).toBeInTheDocument();
    expect(screen.getByText("Synopsis from TVmaze")).toBeInTheDocument();
    expect(screen.getByText("Crime")).toBeInTheDocument();
    expect(screen.getByText("Matched automatically")).toBeInTheDocument();
    expect(screen.getByText(/Based on title, year 2002 · confidence 95%/)).toBeInTheDocument();
  });

  it("never uses a suggestion for display, and sends the user's decisions", async () => {
    const metadata: MetadataView = { ...NO_METADATA, suggestion: tvmaze({ status: "candidate", confidence: 0.65, evidence: ["title"] }) };
    const { release, calls } = mockPage("library_series_page", seriesPage({ overview: null, metadata }));
    wrap(<SeriesDetailView id="s4" />);
    release();
    expect(await screen.findByText("Possible match · not used")).toBeInTheDocument();

    fireEvent.click(screen.getByRole("button", { name: /It’s this title/ }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.find((c) => c.cmd === "metadata_confirm")?.args).toMatchObject({ target: { kind: "series", id: 4 }, service: "tvmaze" });

    fireEvent.click(screen.getByRole("button", { name: /Not this title/ }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.find((c) => c.cmd === "metadata_reject")?.args).toMatchObject({ target: { kind: "series", id: 4 }, service: "tvmaze" });
  });

  it("corrects the title and year", async () => {
    const { release, calls } = mockPage("library_movie_page", moviePage());
    wrap(<MovieDetailPage id="m7" />);
    release();
    fireEvent.click(await screen.findByRole("button", { name: /Correct title/ }));
    fireEvent.change(screen.getByLabelText("Title"), { target: { value: "Heat " } });
    fireEvent.change(screen.getByLabelText("Year"), { target: { value: "1995" } });
    fireEvent.click(screen.getByRole("button", { name: "Save and look up" }));
    await new Promise((r) => setTimeout(r, 0));
    expect(calls.find((c) => c.cmd === "metadata_correct")?.args).toMatchObject({ target: { kind: "movie", id: 7 }, title: "Heat", year: 1995 });
  });
});
