/// <reference types="node" />
import { readFileSync } from "node:fs";
import { mockIPC, clearMocks } from "@tauri-apps/api/mocks";
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { render, screen, waitFor } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import { ThemeSetting } from "@/features/settings/SettingsPage";
import { DEFAULT_SETTINGS } from "./settings";
import { applyTheme, themeName, THEMES } from "./theme";

const css = readFileSync("src/themes.css", "utf8").replace(/\r/g, "");
const block = (theme: string) => css.slice(css.indexOf(`[data-theme="${theme}"]`)).split("}")[0] ?? "";
const color = (theme: string, name: string) => {
  const m = new RegExp(`--${name}: (\\d+) (\\d+) (\\d+)`).exec(block(theme));
  if (!m) throw new Error(`${theme} has no ${name}`);
  return m.slice(1).map(Number);
};
const luminance = (rgb: number[]) =>
  rgb.map((v) => (v / 255 <= 0.04045 ? v / 255 / 12.92 : ((v / 255 + 0.055) / 1.055) ** 2.4)).reduce((sum, v, i) => sum + v * [0.2126, 0.7152, 0.0722][i]!, 0);
const contrast = (a: number[], b: number[]) => {
  const [hi, lo] = [luminance(a), luminance(b)].sort((x, y) => y - x) as [number, number];
  return (hi + 0.05) / (lo + 0.05);
};

describe("Themes", () => {
  afterEach(() => {
    clearMocks();
    localStorage.clear();
  });

  it.each(THEMES.map((t) => t.value))("%s is readable", (theme) => {
    for (const ground of ["rgb-bg", "rgb-surface"]) {
      expect(contrast(color(theme, "rgb-ink"), color(theme, ground))).toBeGreaterThan(7);
      expect(contrast(color(theme, "rgb-gold"), color(theme, ground))).toBeGreaterThan(4.5);
    }
  });

  it("falls back to the first theme", () => {
    expect(themeName("system")).toBe("dark");
    expect(themeName("nope")).toBe("dark");
    applyTheme("forest");
    expect(document.documentElement.dataset["theme"]).toBe("forest");
  });

  it("applies the picked theme at once and saves it, and goes back when it can't", async () => {
    let fail = false;
    let saved = { ...DEFAULT_SETTINGS };
    mockIPC((cmd, args) => {
      if (cmd === "settings_get") return saved;
      if (cmd === "settings_update") {
        if (fail) throw { kind: "database", message: "no" };
        return (saved = { ...saved, ...(args as { changes: Partial<typeof saved> }).changes });
      }
      throw new Error(cmd);
    });
    render(
      <QueryClientProvider client={new QueryClient({ defaultOptions: { queries: { retry: false } } })}>
        <ThemeSetting />
      </QueryClientProvider>,
    );
    const user = userEvent.setup();
    await waitFor(() => expect(screen.getByRole("radio", { name: "Ocean" })).toBeEnabled());
    expect(screen.getByRole("radio", { name: "Dark" })).toHaveAttribute("aria-checked", "true");
    await user.click(screen.getByRole("radio", { name: "Ocean" }));
    await waitFor(() => expect(saved.theme).toBe("ocean"));
    expect(document.documentElement.dataset["theme"]).toBe("ocean");
    fail = true;
    await user.click(screen.getByRole("radio", { name: "White" }));
    expect(await screen.findByRole("alert")).toBeInTheDocument();
    expect(document.documentElement.dataset["theme"]).toBe("ocean");
  });
});
