import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { AppSettings } from "@/bindings/AppSettings";
import { createQueryClient } from "@/lib/queryClient";
import { PlaybackSettings } from "./SettingsPage";

function renderPage() {
  return render(
    <QueryClientProvider client={createQueryClient()}>
      <PlaybackSettings />
    </QueryClientProvider>,
  );
}

describe("PlaybackSettings", () => {
  it("loads, edits and saves settings through IPC", async () => {
    let stored: AppSettings = {
      theme: "system",
      hardwareDecoding: true,
      defaultVolume: 80,
      motion: "system",
      preferredLanguage: null,
      preferredQuality: "auto",
      backgroundRefresh: true,
      refreshHours: 12,
      bufferProfile: "automatic",
      subtitleStyle: { size: "medium", color: "white", background: "outline", raised: false },
      subtitlesAlways: false,
      subtitleLanguage: null,
      deinterlace: "auto",
      toneMapping: "auto",
      dynamicPeak: true,
      autoNextEpisode: true,
      onlineMetadata: false, checkUpdates: true,
    };
    const calls: string[] = [];
    const sent: Partial<AppSettings>[] = [];
    mockIPC((cmd, args) => {
      calls.push(cmd);
      if (cmd === "settings_get") return stored;
      if (cmd === "settings_update") {
        sent.push((args as { changes: Partial<AppSettings> }).changes);
        stored = { ...stored, ...(args as { changes: Partial<AppSettings> }).changes };
        return stored;
      }
      throw new Error(`unexpected command ${cmd}`);
    });

    renderPage();
    const hw = await screen.findByRole("switch", { name: "Hardware decoding" });
    expect(hw).toHaveAttribute("aria-checked", "true");
    expect(screen.getByRole("button", { name: "Save" })).toBeDisabled();

    const user = userEvent.setup();
    await user.click(hw);
    expect(hw).toHaveAttribute("aria-checked", "false");
    await user.click(screen.getByRole("button", { name: "Save" }));

    await waitFor(() => expect(stored).toMatchObject({ theme: "system", hardwareDecoding: false, defaultVolume: 80, motion: "system", refreshHours: 12 }));
    expect(await screen.findByText("Saved")).toBeInTheDocument();
    expect(calls).toContain("settings_update");
    // Only what was edited is sent: saving must not undo what was changed elsewhere meanwhile.
    expect(sent).toEqual([{ hardwareDecoding: false }]);
  });

  it("shows backend validation errors", async () => {
    mockIPC((cmd) => {
      if (cmd === "settings_get")
        return {
          theme: "system", hardwareDecoding: true, defaultVolume: 80, motion: "system", preferredLanguage: null, preferredQuality: "auto",
          backgroundRefresh: true, refreshHours: 12, bufferProfile: "automatic", deinterlace: "auto", toneMapping: "auto", dynamicPeak: true, autoNextEpisode: true, onlineMetadata: false, checkUpdates: true,
          subtitleStyle: { size: "medium", color: "white", background: "outline", raised: false },
          subtitlesAlways: false,
          subtitleLanguage: null,
        } satisfies AppSettings;
      throw { kind: "invalid_input", message: "defaultVolume must be between 0 and 100" };
    });
    renderPage();
    const user = userEvent.setup();
    await user.click(await screen.findByRole("switch", { name: "Hardware decoding" }));
    await user.click(screen.getByRole("button", { name: "Save" }));
    expect(await screen.findByRole("alert")).toHaveTextContent("invalid_input");
  });

  it("fills in player settings an older backend does not send", async () => {
    mockIPC((cmd) => {
      if (cmd === "settings_get") return { theme: "system", hardwareDecoding: true, defaultVolume: 80, motion: "system", refreshHours: 12 };
      throw new Error(`unexpected command ${cmd}`);
    });
    renderPage();
    expect(await screen.findByText("Raise above the bottom edge")).toBeInTheDocument();
    expect(screen.getByRole("switch", { name: "Raise subtitles" })).toHaveAttribute("aria-checked", "false");
  });
});
