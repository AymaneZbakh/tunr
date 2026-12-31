// Stage 09: Home on real data, global search, favourite folders, watch history
// and startup restoration, driven through the real components with the IPC
// layer mocked (the database side is covered by the Rust tests).
import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import type { ReactNode } from "react";
import { beforeEach, describe, expect, it, vi } from "vitest";

import type { Collection } from "@/bindings/Collection";
import type { DiscoverItem } from "@/bindings/DiscoverItem";
import type { HomeView } from "@/bindings/HomeView";
import type { SearchResults } from "@/bindings/SearchResults";
import type { WatchedItem } from "@/bindings/WatchedItem";
import { GlobalSearch, airTime } from "@/app/GlobalSearch";
import { restoreUiState, useNav } from "@/app/navStore";
import { createQueryClient } from "@/lib/queryClient";
import { FavoritesPage } from "./favorites/FavoritesPage";
import { HistoryPage, whenPlayed } from "./history/HistoryPage";
import { HomePage } from "./home/HomePage";

const playlist = { id: "pl", name: "pl", epgUrl: null, lastSyncAt: null, syncStatus: "ok", syncError: null, stats: null, epgStatus: "never", epgSyncedAt: null, epgError: null, epgStats: {} };
const provider = (id: string, name: string, pl = playlist) => ({
  id, kind: "m3u", name, config: {}, hasSecret: false, enabled: true, isDefault: id === "p", createdAt: 0, updatedAt: 0, playlists: [pl],
});

// eslint-disable-next-line @typescript-eslint/no-explicit-any -- recorded arguments, read loosely
type Call = { cmd: string; args: any };
// eslint-disable-next-line @typescript-eslint/no-explicit-any -- test doubles read whatever the command sends
type Handler = (args: any) => unknown;

const EMPTY_PAGE = { items: [], nextCursor: null };

/** Records every call; `handlers` answer specific commands, the rest get empty data. */
function mockBackend(handlers: Record<string, Handler>, providers = [provider("p", "Home source")]) {
  const calls: Call[] = [];
  mockIPC(async (cmd, raw) => {
    const args = (raw ?? {}) as Record<string, unknown>;
    calls.push({ cmd, args });
    const h = handlers[cmd];
    if (h) return h(args);
    switch (cmd) {
      case "providers_list":
        return providers;
      case "library_totals":
        return { channels: 3, movies: 4, series: 2 };
      case "library_channels":
      case "library_movies":
      case "library_series":
        return EMPTY_PAGE;
      case "library_recent_channels":
      case "library_channels_by_id":
      case "guide_now_next":
      case "folders_list":
      case "search_recent":
      case "metadata_prioritize":
        return [];
      case "player_attach":
        return { engine: "test", version: "0" };
      case "player_play_item":
        return { title: "x", live: false, resumedFrom: null };
    }
    return null;
  });
  return calls;
}

const wrap = (ui: ReactNode) => render(<QueryClientProvider client={createQueryClient()}>{ui}</QueryClientProvider>);
const tick = () => act(() => new Promise((r) => setTimeout(r, 0)));

const card = (id: number, title: string, over: Partial<DiscoverItem> = {}): DiscoverItem => ({
  kind: "movie", id, title, year: 2000 + id, poster: null, backdrop: null, rating: null, progress: null, subtitle: null, favorite: false, play: null, overview: null, genres: [], runtimeMin: null, cast: [], source: null, ...over,
});

beforeEach(() => {
  useNav.setState({ view: "home", settingsTab: "general", focus: null });
});

/* -------------------------------------------------------------------- Home */

describe("Home", () => {
  const home = (over: Partial<HomeView> = {}): HomeView => ({
    featured: [], continueMovies: [], continueSeries: [], recommended: null, top: null, recentMovies: [], recentSeries: [], ...over,
  });

  it("builds every row from the user's data and leaves empty ones out", async () => {
    const heat = card(1, "Heat", { progress: 0.4, play: { kind: "movie", id: 1 } });
    mockBackend({
      home_view: () =>
        home({
          featured: [heat],
          continueMovies: [heat],
          recentMovies: [card(5, "Ronin"), card(6, "Collateral")],
        }),
    });
    wrap(<HomePage />);
    const hero = await screen.findByRole("region", { name: "Featured" });
    expect(within(hero).getByRole("heading", { name: "Heat" })).toBeInTheDocument();
    expect(screen.getByRole("heading", { name: /Continue watching movies/i })).toBeInTheDocument();
    expect(screen.getAllByText("Collateral").length).toBeGreaterThan(0);
    // No series in progress and no recommendations: those rows do not exist.
    expect(screen.queryByRole("heading", { name: /Continue watching series/i })).toBeNull();
    expect(screen.queryByText(/recommended|because you/i)).toBeNull();
    expect(screen.queryByText(/trending|popular|top 10/i)).toBeNull();
  });

  it("ends with the library's collections: more of what was watched, and genres", async () => {
    const row = (id: string, title: string, layout: Collection["layout"], items: DiscoverItem[]): Collection => ({
      id, title, subtitle: "", layout, attribution: null, items,
    });
    const heat = row("because-movies-9", "Because you watched Heat", "poster", [card(7, "Ronin")]);
    mockBackend({
      home_view: () => home({ recommended: heat }),
      discover_home: () => [
        // Home has these itself: they are not shown twice.
        row("continue", "Continue watching", "wide", [card(3, "Fargo")]),
        row("recent-movies", "New movies", "poster", [card(4, "Sicario")]),
        heat,
        row("because-movies-8", "Because you watched Thief", "poster", [card(8, "Collateral")]),
        row("genre-movies-crime", "Crime movies", "set", [card(9, "Dogville")]),
      ],
    });
    wrap(<HomePage />);
    // One row, switching the title it is based on.
    fireEvent.click(await screen.findByRole("button", { name: /Heat/ }));
    expect(screen.getAllByText("Ronin").length).toBeGreaterThan(0);
    fireEvent.click(await screen.findByRole("menuitemradio", { name: "Thief" }));
    expect((await screen.findAllByText("Collateral")).length).toBeGreaterThan(0);
    expect(screen.queryAllByText("Ronin")).toHaveLength(0);
    // A collection opens to its titles.
    fireEvent.click(screen.getByRole("button", { name: /Crime movies/ }));
    expect(await screen.findByRole("dialog", { name: "Crime movies" })).toBeInTheDocument();
    expect(screen.queryAllByText(/Fargo|Sicario/)).toHaveLength(0);
  });

  it("resumes from the banner and opens details from a card", async () => {
    const calls = mockBackend({
      home_view: () =>
        home({
          featured: [card(1, "Heat", { progress: 0.5, play: { kind: "movie", id: 1 } }), card(4, "Thief")],
          recentMovies: [card(6, "Collateral")],
          top: {
            id: "top-rated", title: "Top 10 in your library", subtitle: "Best rated", layout: "ranked",
            attribution: "Ratings from TVmaze (CC BY-SA)", items: [card(2, "Lost")],
          },
        }),
    });
    wrap(<HomePage />);
    fireEvent.click(await screen.findByRole("button", { name: "Resume" }));
    await tick();
    expect(calls.find((c) => c.cmd === "player_play_item")?.args).toMatchObject({ item: { kind: "movie", id: 1 } });
    fireEvent.click(screen.getByRole("tab", { name: "Thief" }));
    expect(screen.getByRole("tab", { name: "Thief" })).toHaveAttribute("aria-selected", "true");
    // The numbered top ten, with its rating source credited.
    expect(screen.getByRole("button", { name: "1. Lost" })).toBeInTheDocument();
    expect(screen.getByText("Ratings from TVmaze (CC BY-SA)")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: /Collateral/ }));
    expect(useNav.getState()).toMatchObject({ view: "movies", focus: { kind: "movie", id: "m6" } });
  });

  it("opens at Home when Discover, now part of it, was open last", async () => {
    const off = await restoreUiState(() => Promise.resolve({ view: "discover", settingsTab: "general" }), vi.fn());
    expect(useNav.getState().view).toBe("home");
    off();
  });

  it("offers quick navigation that switches section", async () => {
    mockBackend({ home_view: () => home() });
    wrap(<HomePage />);
    fireEvent.click(await screen.findByRole("button", { name: /History/ }));
    expect(useNav.getState().view).toBe("history");
  });

  it("shows an error with a retry when Home cannot load", async () => {
    let fail = true;
    mockBackend({
      home_view: () => {
        if (fail) throw { kind: "internal", message: "database is locked" };
        return home({ recentMovies: [card(9, "Thief")] });
      },
    });
    const client = createQueryClient();
    client.setDefaultOptions({ queries: { retry: false } });
    render(<QueryClientProvider client={client}><HomePage /></QueryClientProvider>);
    const retry = await screen.findByRole("button", { name: /try again/i });
    fail = false;
    fireEvent.click(retry);
    expect((await screen.findAllByText("Thief")).length).toBeGreaterThan(0);
  });
});

/* ------------------------------------------------------------------ Search */

const results = (over: Partial<SearchResults> = {}): SearchResults => ({ channels: [], movies: [], series: [], episodes: [], programs: [], ...over });

describe("Global search", () => {
  it("searches the database in groups, including episodes and the guide", async () => {
    const now = Date.now();
    const calls = mockBackend({
      search_all: () =>
        results({
          movies: [card(1, "Amélie")],
          episodes: [{ episodeId: 7, seriesId: 3, seriesTitle: "The Office", season: 2, number: 4, title: "The Fire" }],
          programs: [{ programId: 11, channelId: 4, channelName: "News 24", channelLogo: null, title: "Morning News", startMs: now - 60_000, endMs: now + 600_000 }],
        }),
    });
    wrap(<GlobalSearch />);
    await tick();
    const field = screen.getByRole("combobox", { name: "Search library" });
    fireEvent.change(field, { target: { value: "amelie" } });
    const list = await screen.findByRole("listbox", { name: "Search results" });
    expect(await within(list).findByText("Amélie")).toBeInTheDocument();
    expect(within(list).getByText("The Fire")).toBeInTheDocument();
    expect(within(list).getByText("The Office · S2 E4")).toBeInTheDocument();
    expect(within(list).getByText("News 24 · Now")).toBeInTheDocument();
    const req = calls.find((c) => c.cmd === "search_all")?.args.request as Record<string, unknown>;
    expect(req).toMatchObject({ text: "amelie", groups: [], playlistId: null });

    // Keyboard: down to the episode, Enter opens its series and remembers the search.
    fireEvent.keyDown(field, { key: "ArrowDown" });
    fireEvent.keyDown(field, { key: "Enter" });
    expect(useNav.getState()).toMatchObject({ view: "series", focus: { kind: "series", id: "s3", title: "The Office" } });
    await waitFor(() => expect(calls.some((c) => c.cmd === "search_remember" && c.args.text === "amelie")).toBe(true));
  });

  it("filters by type with Alt+number and by source when there are several", async () => {
    const calls = mockBackend({ search_all: () => results({ channels: [] }) }, [
      provider("p", "Home source"),
      provider("q", "Sports", { ...playlist, id: "pl2", name: "pl2" }),
    ]);
    wrap(<GlobalSearch />);
    const field = screen.getByRole("combobox", { name: "Search library" });
    await waitFor(() => expect(field).toHaveAttribute("placeholder", expect.stringContaining("guide")));
    fireEvent.change(field, { target: { value: "match" } });
    await waitFor(() => expect(calls.some((c) => c.cmd === "search_all")).toBe(true));
    fireEvent.keyDown(field, { key: "5", altKey: true });
    await waitFor(() => expect(calls.some((c) => (c.args.request as { groups?: string[] })?.groups?.[0] === "programs")).toBe(true));
    fireEvent.click(await screen.findByRole("button", { name: "Sports" }));
    await waitFor(() =>
      expect(calls.some((c) => (c.args.request as { playlistId?: string })?.playlistId === "pl2")).toBe(true),
    );
    expect(await screen.findByText(/No matches for “match”/)).toBeInTheDocument();
  });

  it("lists recent searches on an empty field, and removes them", async () => {
    let recent = ["heat", "news"];
    const calls = mockBackend({
      search_recent: () => recent,
      search_forget: (a) => {
        recent = a.text ? recent.filter((t) => t !== a.text) : [];
        return 1;
      },
    });
    wrap(<GlobalSearch />);
    const field = screen.getByRole("combobox", { name: "Search library" });
    fireEvent.focus(field);
    expect(await screen.findByText("heat")).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Remove “news” from recent searches" }));
    await waitFor(() => expect(screen.queryByText("news")).toBeNull());
    expect(calls.find((c) => c.cmd === "search_forget")?.args).toEqual({ text: "news" });
    // Choosing a recent search fills the field and searches it.
    fireEvent.click(screen.getByText("heat"));
    expect(field).toHaveValue("heat");
  });

  it("formats guide times relative to now", () => {
    const base = new Date(2026, 0, 5, 12, 0).getTime();
    expect(airTime(base - 1000, base + 1000, base)).toBe("Now");
    expect(airTime(base + 3_600_000, base + 7_200_000, base)).toMatch(/^13[:.]00/);
    expect(airTime(base + 86_400_000, base + 90_000_000, base)).toMatch(/^Tomorrow /);
  });
});

/* --------------------------------------------------------------- Favorites */

const favMovie = (id: number, title: string) => ({
  movieId: id, title, year: 2001, poster: null, rating: null, genres: [], category: null, quality: null, qualities: [], languages: [], variants: 1,
  favorite: true, progress: null, added: null, sortTitle: title,
});

describe("Favorite folders", () => {
  it("creates a folder, filters by it and files items through the menu", async () => {
    let folders = [{ id: 1, name: "Weekend", count: 1 }];
    const calls = mockBackend({
      library_movies: () => ({ items: [favMovie(10, "Heat"), favMovie(11, "Ronin")], nextCursor: null }),
      folders_list: () => folders,
      folder_items: () => [{ kind: "movie", id: 10 }],
      folder_create: (a) => {
        const f = { id: 2, name: String(a.name), count: 0 };
        folders = [...folders, f];
        return f;
      },
      favorite_folders_of: () => [1],
      folder_set: () => null,
    });
    wrap(<FavoritesPage />);
    expect((await screen.findAllByText("Ronin")).length).toBeGreaterThan(0);

    // Filter: only the folder's movie.
    fireEvent.click(await screen.findByRole("button", { name: /Weekend/ }));
    await waitFor(() => expect(screen.queryAllByText("Ronin")).toHaveLength(0));
    expect((await screen.findAllByText("Heat")).length).toBeGreaterThan(0);
    expect(calls.find((c) => c.cmd === "folder_items")?.args).toEqual({ folder: 1 });

    // Create a folder.
    fireEvent.click(screen.getByRole("button", { name: "New folder" }));
    fireEvent.change(await screen.findByRole("textbox", { name: "Folder name" }), { target: { value: "Classics" } });
    fireEvent.click(screen.getByRole("button", { name: "Create" }));
    await waitFor(() => expect(calls.some((c) => c.cmd === "folder_create" && c.args.name === "Classics")).toBe(true));
    expect(await screen.findByRole("button", { name: /Classics/ })).toBeInTheDocument();

    // Right-click a favourite: its folders are ticked; untick to take it out.
    fireEvent.click(screen.getByRole("button", { name: /All favorites/ }));
    fireEvent.contextMenu((await screen.findAllByText("Heat"))[0]!);
    const weekend = await screen.findByRole("menuitemradio", { name: "Weekend" });
    await waitFor(() => expect(weekend).toHaveAttribute("aria-checked", "true"));
    fireEvent.click(weekend);
    await waitFor(() =>
      expect(calls.find((c) => c.cmd === "folder_set")?.args).toEqual({ folder: 1, target: { kind: "movie", id: 10 }, member: false }),
    );
  });

  it("explains how to start when there are no favorites", async () => {
    mockBackend({});
    wrap(<FavoritesPage />);
    expect(await screen.findByText("No favorites yet")).toBeInTheDocument();
  });
});

/* ----------------------------------------------------------------- History */

const watched = (over: Partial<WatchedItem>): WatchedItem => ({
  target: { kind: "movie", id: 1 }, title: "Heat", subtitle: null, image: null, seriesId: null,
  lastPlayedAt: Math.floor(Date.now() / 1000) - 30, plays: 1, positionMs: 600_000, durationMs: 6_000_000, completed: false, ...over,
});

describe("History", () => {
  it("lists plays with resume, mark watched and remove", async () => {
    let items = [
      watched({}),
      watched({ target: { kind: "episode", id: 7 }, title: "The Office", subtitle: "S2 · E4 · The Fire", seriesId: 3, completed: true, plays: 3 }),
      watched({ target: { kind: "channel", id: 4 }, title: "News 24", positionMs: null, durationMs: null }),
    ];
    const calls = mockBackend({
      watched_list: () => ({ items, next: null }),
      history_forget: (a) => {
        const t = a.target as { kind: string; id: number };
        items = items.filter((i) => !(i.target.kind === t.kind && i.target.id === t.id));
        return 1;
      },
      progress_mark: () => null,
    });
    wrap(<HistoryPage />);
    expect((await screen.findAllByText("Heat")).length).toBeGreaterThan(0);
    expect(screen.getByText("S2 · E4 · The Fire")).toBeInTheDocument();
    expect(screen.getAllByText("Just now")).toHaveLength(3);

    // Resume the movie.
    fireEvent.click(screen.getByRole("button", { name: "Resume" }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "player_play_item")?.args).toMatchObject({ item: { kind: "movie", id: 1 }, fromStart: false }));

    // Mark the finished episode unwatched.
    const menus = screen.getAllByRole("button", { name: "More options" });
    fireEvent.click(menus[1]!);
    fireEvent.click(await screen.findByRole("menuitem", { name: /Mark as unwatched/ }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "progress_mark")?.args).toEqual({ target: { kind: "episode", id: 7 }, watched: false }));

    // Remove the channel.
    fireEvent.click(screen.getAllByRole("button", { name: "More options" })[2]!);
    fireEvent.click(await screen.findByRole("menuitem", { name: /Remove from history/ }));
    await waitFor(() => expect(screen.queryAllByText("News 24")).toHaveLength(0));
  });

  it("clears one kind after asking", async () => {
    const calls = mockBackend({
      watched_list: (a) => ({ items: a.kind === "movie" ? [watched({})] : [], next: null }),
      history_clear_kind: () => 1,
    });
    wrap(<HistoryPage />);
    fireEvent.click(await screen.findByRole("tab", { name: /Movies/ }));
    await screen.findAllByText("Heat");
    fireEvent.click(screen.getByRole("button", { name: "Clear" }));
    fireEvent.click(await screen.findByRole("button", { name: "Clear history" }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "history_clear_kind")?.args).toEqual({ kind: "movie" }));
  });

  it("has an empty state", async () => {
    mockBackend({ watched_list: () => ({ items: [], next: null }) });
    wrap(<HistoryPage />);
    expect(await screen.findByText("Nothing watched yet")).toBeInTheDocument();
  });

  it("words play times", () => {
    const now = new Date(2026, 0, 5, 12, 0).getTime();
    expect(whenPlayed(now / 1000 - 10, now)).toBe("Just now");
    expect(whenPlayed(now / 1000 - 600, now)).toBe("10 min ago");
    expect(whenPlayed(now / 1000 - 86_400, now)).toBe("Yesterday");
  });
});

/* ------------------------------------------------------ Startup restoration */

describe("Startup restoration", () => {
  it("reopens the stored section and saves later changes", async () => {
    vi.useFakeTimers();
    try {
      const saved: unknown[] = [];
      const off = await restoreUiState(
        async () => ({ view: "favorites", settingsTab: "storage" }),
        async (ui) => saved.push(ui),
        100,
      );
      expect(useNav.getState()).toMatchObject({ view: "favorites", settingsTab: "storage" });
      expect(saved).toEqual([]);
      useNav.getState().setView("movies");
      useNav.getState().setView("history");
      vi.advanceTimersByTime(150);
      // Debounced: one write for the burst of changes.
      expect(saved).toEqual([{ view: "history", settingsTab: "storage" }]);
      off();
      useNav.getState().setView("live");
      vi.advanceTimersByTime(150);
      expect(saved).toHaveLength(1);
    } finally {
      vi.useRealTimers();
    }
  });

  it("falls back to Home for unknown values and never reopens the playback lab", async () => {
    const off = await restoreUiState(async () => ({ view: "nowhere", settingsTab: "lab" }), async () => undefined);
    expect(useNav.getState()).toMatchObject({ view: "home", settingsTab: "general" });
    off();
  });

  it("does not override a section the user already opened", async () => {
    useNav.getState().setView("live");
    const off = await restoreUiState(async () => ({ view: "series", settingsTab: "general" }), async () => undefined);
    expect(useNav.getState().view).toBe("live");
    off();
  });
});
