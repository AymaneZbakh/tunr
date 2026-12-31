import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { UnmatchedChannels } from "@/bindings/UnmatchedChannels";
import { createQueryClient } from "@/lib/queryClient";
import { UnmatchedGuide } from "./UnmatchedGuide";

type Call = { cmd: string; args: Record<string, unknown> };

const report: UnmatchedChannels = {
  total: 3,
  guideChannels: 120,
  items: [
    {
      channelId: 1,
      name: "UK: BBC One HD",
      logo: null,
      epgId: "bbc1.uk",
      mapped: false,
      suggestion: { epgChannel: "bbcone.uk", displayName: "BBC One", icon: null, guide: "My guide" },
    },
    { channelId: 2, name: "Local TV", logo: null, epgId: null, mapped: false, suggestion: null },
  ],
};

function mock(data: UnmatchedChannels): Call[] {
  const calls: Call[] = [];
  mockIPC(async (cmd, args) => {
    calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
    if (cmd === "guide_unmatched") return data;
    if (cmd === "epg_mapping_set") return null;
    if (cmd === "guide_channels_search") return [];
    throw new Error(`unexpected command ${cmd}`);
  });
  return calls;
}

const wrap = () =>
  render(
    <QueryClientProvider client={createQueryClient()}>
      <UnmatchedGuide />
    </QueryClientProvider>,
  );

describe("Channels without a guide", () => {
  it("maps a suggestion in one click and opens the picker for the rest", async () => {
    const calls = mock(report);
    wrap();
    expect(await screen.findByText(/3 channels are not listed in any guide/)).toBeTruthy();
    expect(screen.getByText(/Showing 2 of 3/)).toBeTruthy();
    expect(screen.getByText("BBC One")).toBeTruthy();
    expect(screen.getAllByRole("button", { name: "Use suggestion" })).toHaveLength(1);

    fireEvent.click(screen.getByRole("button", { name: "Use suggestion" }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "epg_mapping_set")?.args).toEqual({ channelId: 1, epgChannel: "bbcone.uk" }));

    fireEvent.click(screen.getAllByRole("button", { name: "Choose…" })[1]!);
    expect(await screen.findByRole("dialog", { name: "Guide for Local TV" })).toBeTruthy();
  });

  it("says when no guide has been read, and when every channel is listed", async () => {
    mock({ total: 5, guideChannels: 0, items: [] });
    const { unmount } = wrap();
    expect(await screen.findByText(/No guide has been read yet/)).toBeTruthy();
    unmount();
    mock({ total: 0, guideChannels: 40, items: [] });
    wrap();
    expect(await screen.findByText("Every channel is listed in a guide.")).toBeTruthy();
  });
});
