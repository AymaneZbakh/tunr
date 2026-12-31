import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import type { AppSettings } from "@/bindings/AppSettings";
import { MotionSetting } from "@/features/settings/SettingsPage";
import { media } from "@/test/setup";
import { applyMotion, prefersReducedMotion } from "./motion";
import { createQueryClient } from "./queryClient";

afterEach(() => {
  media.reduceMotion = false;
});

describe("applyMotion", () => {
  it("follows Windows when set to system", () => {
    media.reduceMotion = true;
    applyMotion("system");
    expect(document.documentElement.dataset["motion"]).toBe("reduced");
    expect(prefersReducedMotion()).toBe(true);
    media.reduceMotion = false;
    applyMotion("system");
    expect(prefersReducedMotion()).toBe(false);
  });

  it("lets the user override Windows either way", () => {
    media.reduceMotion = true;
    applyMotion("full");
    expect(document.documentElement.dataset["motion"]).toBe("full");
    media.reduceMotion = false;
    applyMotion("reduced");
    expect(document.documentElement.dataset["motion"]).toBe("reduced");
  });
});

describe("MotionSetting", () => {
  it("explains when Windows animations are off and saves an override immediately", async () => {
    media.reduceMotion = true;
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
    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return stored;
      if (cmd === "settings_update") {
        stored = { ...stored, ...(args as { changes: Partial<AppSettings> }).changes };
        return stored;
      }
      throw new Error(`unexpected ${cmd}`);
    });
    render(
      <QueryClientProvider client={createQueryClient()}>
        <MotionSetting />
      </QueryClientProvider>,
    );
    expect(await screen.findByText(/Windows animation effects are off/)).toBeInTheDocument();
    await userEvent.setup().click(screen.getByRole("tab", { name: "Always animate" }));
    await waitFor(() => expect(stored.motion).toBe("full"));
    expect(document.documentElement.dataset["motion"]).toBe("full");
  });
});
