import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";

import type { PlaylistGroup } from "@/bindings/PlaylistGroup";
import { queryClient } from "@/lib/queryClient";
import { GroupKinds } from "./GroupKinds";

type Call = { cmd: string; args: Record<string, unknown> };

function mock(groups: PlaylistGroup[]): Call[] {
  const calls: Call[] = [];
  mockIPC(async (cmd, args) => {
    calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
    if (cmd === "group_kinds_list") return groups;
    if (cmd === "group_kind_set") return null;
    if (cmd === "source_refresh") return "job";
    throw new Error(`unexpected command ${cmd}`);
  });
  return calls;
}

const wrap = () =>
  render(
    <QueryClientProvider client={queryClient}>
      <GroupKinds />
    </QueryClientProvider>,
  );

const group = (name: string, kinds: PlaylistGroup["kinds"]): PlaylistGroup => ({ playlistId: "p1", source: "My list", name, kinds, chosen: null });

describe("Playlist groups", () => {
  beforeEach(() => queryClient.clear());

  it("saves a group's type and contacts the provider only when asked to", async () => {
    const calls = mock([group("Cinema 24", ["live"]), group("News", ["live"])]);
    wrap();
    fireEvent.click(await screen.findByRole("button", { name: /Type of Cinema 24/ }));
    fireEvent.click(await screen.findByRole("menuitem", { name: "Movies" }).catch(() => screen.getByText("Movies")));
    await waitFor(() => expect(calls.find((c) => c.cmd === "group_kind_set")?.args).toEqual({ playlistId: "p1", name: "Cinema 24", kind: "movie" }));
    expect(calls.some((c) => c.cmd === "source_refresh")).toBe(false);
    fireEvent.click(await screen.findByRole("button", { name: "Refresh now" }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "source_refresh")?.args).toEqual({ playlistId: "p1" }));
  });

  it("shows nothing without M3U groups", async () => {
    const calls = mock([]);
    const { container } = wrap();
    await waitFor(() => expect(calls).toHaveLength(1));
    expect(container.textContent).toBe("");
  });
});
