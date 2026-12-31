import { clearMocks, mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import { afterEach, beforeEach, describe, expect, it } from "vitest";

import { channelAway, setZapList } from "./zap";

const names: Record<number, string> = { 1: "One", 2: "Two", 3: "##### SPORTS #####", 4: "Four", 5: "Five", 6: "Six" };
const row = (channelId: number) => ({ channelId, name: names[channelId], category: "News" });

/** "Sports" holds 4–6 over two pages; every category query else gets 1–5. */
function mock() {
  mockWindows("main");
  mockIPC((cmd, args) => {
    const a = args as { ids?: number[]; query?: { category: string | null; cursor: string | null } };
    if (cmd === "library_channels_by_id") return (a.ids ?? []).filter((id) => names[id]).map(row);
    if (cmd !== "library_channels") throw new Error(cmd);
    if (a.query?.category !== "Sports") return { items: [1, 2, 3, 4, 5].map(row), nextCursor: null };
    return a.query.cursor ? { items: [row(6)], nextCursor: null } : { items: [4, 5].map(row), nextCursor: "p2" };
  });
}
const list = (category: string) => ({ playlistId: null, category, sort: "position" as const, search: null, favoritesOnly: false });

describe("Previous and next channel", () => {
  beforeEach(() => {
    mock();
    setZapList(null);
  });
  afterEach(clearMocks);

  it("follows the channel's own category, past headings, and stops at the ends", async () => {
    expect((await channelAway(1, 1))?.channelId).toBe(2);
    expect((await channelAway(2, 1))?.channelId).toBe(4);
    expect((await channelAway(4, -1))?.channelId).toBe(2);
    expect((await channelAway(1, -1))?.channelId).toBe(1);
    expect((await channelAway(5, 1))?.channelId).toBe(5);
  });

  it("follows the list it was picked from, past its loaded page", async () => {
    setZapList(list("Sports"));
    expect((await channelAway(5, 1))?.channelId).toBe(6);
    expect((await channelAway(6, 1))?.channelId).toBe(6);
  });

  it("goes back to the own category for a channel that is not in that list", async () => {
    setZapList(list("Sports"));
    expect((await channelAway(1, 1))?.channelId).toBe(2);
    expect(await channelAway(99, 1)).toBeNull();
  });
});
