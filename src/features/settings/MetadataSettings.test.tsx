import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { createQueryClient } from "@/lib/queryClient";
import { DEFAULT_SETTINGS } from "@/lib/settings";
import { MetadataSettings } from "./MetadataSettings";

const GOOD = "0123456789abcdef0123456789abcdef";

function backend() {
  let stored: string | null = null;
  const calls: string[] = [];
  mockIPC((cmd, args) => {
    calls.push(cmd);
    if (cmd === "settings_get") return { ...DEFAULT_SETTINGS, onlineMetadata: true };
    if (cmd === "metadata_sources") return [];
    if (cmd === "metadata_tmdb_configured") return stored !== null;
    if (cmd === "metadata_tmdb_set_key") {
      const key = (args as { key: string }).key;
      if (key !== GOOD) throw new Error("invalid input: TMDB did not accept this key.");
      stored = key;
      return null;
    }
    if (cmd === "metadata_tmdb_remove_key") {
      stored = null;
      return null;
    }
    throw new Error(`unexpected command ${cmd}`);
  });
  return calls;
}

describe("TMDB key", () => {
  it("is checked when saved, said so when refused, and never shown back", async () => {
    const calls = backend();
    render(
      <QueryClientProvider client={createQueryClient()}>
        <MetadataSettings />
      </QueryClientProvider>,
    );
    const field = await screen.findByLabelText("TMDB API key");
    expect(field).toHaveAttribute("type", "password");

    fireEvent.change(field, { target: { value: "ffffffffffffffffffffffffffffffff" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("TMDB did not accept this key.");

    fireEvent.change(screen.getByLabelText("TMDB API key"), { target: { value: GOOD } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    fireEvent.click(await screen.findByRole("button", { name: "Remove key" }));
    expect(await screen.findByLabelText("TMDB API key")).toHaveValue("");
    expect(calls).toContain("metadata_tmdb_remove_key");
    expect(document.body.textContent).not.toContain(GOOD);
  });
});
