import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { act, cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { useNav } from "@/app/navStore";
import { applyLayout } from "./layout";
import { NowPlaying } from "./NowPlaying";
import { isDocked, playerCover, type NowPlaying as Playing, usePlayerStore } from "./playerStore";

type Call = { cmd: string; args: Record<string, unknown> };

const movie = (id: number): Playing => ({ item: { kind: "movie", id }, title: `Movie ${id}`, live: false, status: "playing" });

function mock(): Call[] {
  const calls: Call[] = [];
  mockWindows("main");
  mockIPC(
    async (cmd, args) => {
      calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
      if (cmd.startsWith("plugin:window")) return false;
      if (cmd === "player_set_bounds" || cmd === "player_command" || cmd === "player_stop" || cmd === "player_set_fill" || cmd === "player_ease") return null;
      throw new Error(`unexpected command ${cmd}`);
    },
    { shouldMockEvents: true },
  );
  return calls;
}

const reset = () =>
  usePlayerStore.setState({
    info: null,
    state: null,
    nowPlaying: null,
    issue: null,
    fullscreen: false,
    fill: false,
    dockHost: false,
    expanded: false,
    mini: false,
  });

describe("Mini player", () => {
  beforeEach(reset);
  // Unmount and let the async event unlistens settle before the mocks are cleared.
  afterEach(async () => {
    cleanup();
    await new Promise((r) => setTimeout(r, 0));
    reset();
  });

  it("stays mini for the same item and opens full size for a new one", () => {
    const store = usePlayerStore.getState();
    store.setNowPlaying(movie(1));
    store.setMini(true);
    store.setNowPlaying({ ...movie(1), status: "starting" });
    expect(usePlayerStore.getState().mini).toBe(true);
    store.setNowPlaying(movie(2));
    expect(usePlayerStore.getState().mini).toBe(false);
    store.setMini(true);
    store.setNowPlaying(null);
    expect(usePlayerStore.getState().mini).toBe(false);
  });

  it("shrinks to the corner, leaves the keys to the page, and expands again", async () => {
    const calls = mock();
    usePlayerStore.setState({ info: { engine: "mpv", version: "test" }, nowPlaying: movie(1) });
    render(<NowPlaying />);

    fireEvent.click(screen.getByRole("button", { name: "Mini player" }));
    const mini = await screen.findByRole("region", { name: "Mini player" });
    expect(mini.textContent).toContain("Movie 1");
    // The video follows the mini player's own box (a new owner reports itself).
    const before = calls.filter((c) => c.cmd === "player_set_bounds").length;
    await waitFor(() => expect(calls.filter((c) => c.cmd === "player_set_bounds").length).toBeGreaterThan(before));

    // Space while browsing must not pause the video.
    usePlayerStore.setState({ state: { phase: "playing", paused: false } as never });
    act(() => void window.dispatchEvent(new KeyboardEvent("keydown", { key: " " })));
    expect(calls.some((c) => c.cmd === "player_command")).toBe(false);

    fireEvent.click(screen.getByRole("button", { name: "Back to the player" }));
    expect(screen.queryByRole("region", { name: "Mini player" })).toBeNull();
    expect(screen.getByRole("button", { name: "Close player" })).toBeTruthy();
  });

  it("leaves the page visible while mini", () => {
    const base = { dockHost: false, expanded: false, nowPlaying: movie(1), fill: false, fullscreen: false, mini: false };
    expect(playerCover(base)).toBe("page");
    expect(playerCover({ ...base, mini: true })).toBeNull();
    expect(playerCover({ ...base, mini: true, fullscreen: true })).toBe("theater");
    expect(playerCover({ ...base, nowPlaying: null })).toBeNull();
  });

  const channel: Playing = { item: { kind: "channel", id: 1 }, title: "News", live: true, status: "playing" };

  it("takes a channel in the corner back to Live TV", () => {
    useNav.setState({ view: "movies" });
    mock();
    usePlayerStore.setState({ nowPlaying: channel, mini: true });
    render(<NowPlaying />);
    fireEvent.click(screen.getByRole("button", { name: "Back to Live TV" }));
    expect(useNav.getState().view).toBe("live");
    // What the page does as it opens.
    act(() => usePlayerStore.getState().setDockHost(true));
    const s = usePlayerStore.getState();
    expect([s.mini, s.fill, isDocked(s)]).toEqual([false, false, true]);
  });

  it("fills the window with a channel, not with a film, which has all of it", () => {
    mock();
    const store = usePlayerStore.getState();
    const filled = () => usePlayerStore.getState().fill;
    usePlayerStore.setState({ fullscreen: false, fill: false });
    store.setNowPlaying(movie(1));
    applyLayout("fill");
    expect(filled()).toBe(false);
    store.setNowPlaying(channel);
    applyLayout("fill");
    expect(filled()).toBe(true);
    store.setNowPlaying(movie(1));
    expect(filled()).toBe(false);
  });

  it("gives way to filling the window", () => {
    mock();
    usePlayerStore.setState({ info: { engine: "mpv", version: "test" }, nowPlaying: movie(1), mini: true, fill: true });
    render(<NowPlaying />);
    expect(screen.queryByRole("region", { name: "Mini player" })).toBeNull();
  });
});
