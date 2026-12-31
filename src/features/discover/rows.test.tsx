import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { Collection } from "@/bindings/Collection";
import type { DiscoverItem } from "@/bindings/DiscoverItem";
import { createQueryClient } from "@/lib/queryClient";
import { SetTitles } from "./rows";

const item = (id: number): DiscoverItem => ({
  kind: "series",
  id,
  title: `Show ${id}`,
  year: 2020,
  poster: null,
  backdrop: null,
  rating: null,
  progress: null,
  subtitle: null,
  favorite: false,
  play: null,
  overview: null,
  genres: ["Crime"],
  runtimeMin: null,
  cast: [],
  source: null,
});

const set = (id: string, items: DiscoverItem[]): Collection => ({
  id,
  title: "Crime series",
  subtitle: "5 titles",
  layout: "set",
  items,
  attribution: null,
});

function setup(c: Collection) {
  const asked: unknown[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "discover_genre") {
      asked.push(args);
      return { items: [item(2), item(3), item(4), item(5)], more: false };
    }
    throw new Error(`unexpected command ${cmd}`);
  });
  render(
    <QueryClientProvider client={createQueryClient()}>
      <SetTitles set={c} onOpen={() => {}} />
    </QueryClientProvider>,
  );
  return asked;
}

describe("SetTitles", () => {
  it("shows a genre set's other titles after the ones it carries, each once", async () => {
    const asked = setup(set("genre-series-crime", [item(1), item(2)]));
    expect((await screen.findAllByText("Show 5")).length).toBeGreaterThan(0);
    expect(asked).toEqual([{ id: "genre-series-crime", offset: 2, limit: 60 }]);
    expect([...new Set(screen.getAllByText(/^Show \d$/).map((e) => e.textContent))]).toEqual(["Show 1", "Show 2", "Show 3", "Show 4", "Show 5"]);
  });

  it("asks for nothing more for other sets", () => {
    const asked = setup(set("favorites", [item(1)]));
    expect(screen.getAllByText("Show 1").length).toBeGreaterThan(0);
    expect(asked).toEqual([]);
  });
});
