import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { Candidate } from "@/bindings/Candidate";
import { createQueryClient } from "@/lib/queryClient";
import { DEFAULT_SETTINGS } from "@/lib/settings";
import { ShowInfo } from "./ShowInfo";

const show = (id: string, year: number, overview: string): Candidate => ({
  service: "tvmaze",
  externalId: id,
  kind: "series",
  title: "The Office",
  alternates: [],
  year,
  language: "en",
  ids: [],
  rating: { value: 8.6, scale: 10 },
  genres: ["Comedy"],
  overview,
  poster: null,
  posterLarge: null,
  url: `https://www.tvmaze.com/shows/${id}`,
});

function setup(online: boolean, shows: Candidate[]) {
  const asked: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "settings_get") return { ...DEFAULT_SETTINGS, onlineMetadata: online };
    if (cmd === "guide_show_info") {
      asked.push(args);
      return shows;
    }
    throw new Error(`unexpected command ${cmd}`);
  });
  render(
    <QueryClientProvider client={createQueryClient()}>
      <ShowInfo title="The Office" />
    </QueryClientProvider>,
  );
  return asked;
}

describe("ShowInfo", () => {
  it("asks TVmaze only when the button is pressed, and shows every namesake", async () => {
    const asked = setup(true, [show("526", 2005, "Scranton paper company."), show("2", 2001, "Slough paper company.")]);
    const button = await screen.findByRole("button", { name: "About this show" });
    expect(asked).toHaveLength(0);
    fireEvent.click(button);
    expect(await screen.findByText("Scranton paper company.")).toBeTruthy();
    expect(asked).toEqual([{ title: "The Office" }]);
    expect(screen.getByText(/2 shows have this name/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Next show with this name" }));
    expect(await screen.findByText("Slough paper company.")).toBeTruthy();
    expect(screen.getByText("8.6")).toBeTruthy();
  });

  it("says so when TVmaze has nothing", async () => {
    setup(true, []);
    fireEvent.click(await screen.findByRole("button", { name: "About this show" }));
    expect(await screen.findByText(/TVmaze has no show called/)).toBeTruthy();
  });

  it("offers nothing while online lookups are off", async () => {
    setup(false, []);
    await new Promise((r) => setTimeout(r, 50));
    expect(screen.queryByRole("button", { name: "About this show" })).toBeNull();
  });
});
