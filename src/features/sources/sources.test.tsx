import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { LibraryChannel } from "@/bindings/LibraryChannel";
import type { ProviderInput } from "@/bindings/ProviderInput";
import { channelFromRow, pickPlaylist } from "@/features/library/catalog";
import { createQueryClient } from "@/lib/queryClient";
import { addressProblem, SourceDialog, toInput, useSourceDialog, xtreamFromUrl, type Form } from "./SourceDialog";

const blank: Form = {
  mode: "url",
  name: "",
  url: "",
  path: "",
  server: "",
  username: "",
  password: "",
  mac: "",
  userAgent: "",
  referer: "",
  origin: "",
  headers: "",
  sections: { live: true, movies: true, series: true },
};

describe("source input", () => {
  it("recognises Xtream-style playlist links and keeps the chosen sections", () => {
    expect(xtreamFromUrl("http://s.example:8080/get.php?username=me&password=pw&type=m3u_plus")).toEqual({
      server: "http://s.example:8080",
      username: "me",
      password: "pw",
    });
    expect(xtreamFromUrl("https://s.example/panel/player_api.php?username=a&password=b")?.server).toBe("https://s.example/panel");
    expect(xtreamFromUrl("http://s.example/list.m3u")).toBeNull();
    expect(xtreamFromUrl("http://s.example/get.php?username=me")).toBeNull();
    const input = toInput({ ...blank, mode: "url", url: "http://x/list.m3u", sections: { live: true, movies: false, series: true } }, false);
    expect((input.config as { sections: unknown }).sections).toEqual({ live: true, movies: false, series: true });
  });

  it("keeps credential-bearing URLs, passwords and auth headers out of the stored settings", () => {
    const m3u = toInput(
      { ...blank, url: "http://p.example/get.php?username=u&password=hunter2", headers: "Authorization: Bearer t0k\nX-Device: tv" },
      false,
    );
    expect(JSON.stringify(m3u.config)).not.toContain("hunter2");
    expect(JSON.stringify(m3u.config)).not.toContain("t0k");
    expect(m3u.secret).toEqual({
      url: "http://p.example/get.php?username=u&password=hunter2",
      password: null,
      mac: null,
      headers: [["Authorization", "Bearer t0k"]],
    });
    expect((m3u.config as { profile: { headers: unknown } }).profile.headers).toEqual([["X-Device", "tv"]]);

    const xt = toInput({ ...blank, mode: "xtream", server: "http://s.example:8080", username: "me", password: "pw" }, false);
    expect(xt.kind).toBe("xtream");
    expect(JSON.stringify(xt.config)).not.toContain('pw"');
    expect((xt.secret as { password: string }).password).toBe("pw");
    expect(xt.name).toBe("s.example:8080");

    const st = toInput({ ...blank, mode: "stalker", server: "http://portal.example/c/", mac: "00:1A:79:12:34:56" }, false);
    expect(st.kind).toBe("stalker");
    expect(JSON.stringify(st.config)).not.toContain("00:1A:79");
    expect((st.secret as { mac: string }).mac).toBe("00:1A:79:12:34:56");
    expect(st.name).toBe("portal.example");
  });

  it("explains what is wrong with an address", () => {
    expect(addressProblem("", "xtream")).toBeNull();
    expect(addressProblem("provider.example:8080", "xtream")).toBeNull();
    expect(addressProblem("http://provider.example:8080/c/", "stalker")).toBeNull();
    expect(addressProblem("https://example.com/list.m3u", "url")).toBeNull();
    expect(addressProblem("example.com/list.m3u", "url")).toMatch(/http:\/\//);
    expect(addressProblem("ftp://provider.example", "xtream")).toMatch(/http:\/\//);
    expect(addressProblem("http://", "xtream")).toMatch(/not a valid address/);
    expect(addressProblem("http://host:99999", "xtream")).toMatch(/not a valid address/);
    expect(addressProblem("my server", "xtream")).toMatch(/spaces/);
  });

  it("keeps the stored secret when editing without new credentials", () => {
    expect(toInput({ ...blank, mode: "xtream", server: "http://s", username: "me" }, true).secret).toBeNull();
    expect(toInput({ ...blank, mode: "file", path: "C:\\lists\\tv.m3u" }, true).secret).toBeNull();
    expect(toInput({ ...blank, mode: "stalker", server: "http://portal/c/" }, true).secret).toBeNull();
  });
});

describe("catalog mapping", () => {
  it("maps library rows to view models keyed by the stable item id", () => {
    const row: LibraryChannel = {
      channelId: 3,
      name: "News HD",
      number: 12,
      logo: null,
      epgId: "news.tv",
      category: "News",
      quality: "hd",
      qualities: ["HD", "SD"],
      languages: [],
      variants: 2,
      catchupDays: 2,
      epgMapped: false,
      favorite: true,
    };
    const c = channelFromRow(row);
    expect(c).toMatchObject({ id: "c3", number: 12, categoryId: "News", quality: "HD", catchup: true, favorite: true });
    expect(c.ref).toEqual({ channelId: 3, epgId: "news.tv", variants: 2, epgMapped: false });
  });

  it("shows the default enabled source", () => {
    const pl = (id: string) => ({
      id,
      name: id,
      epgUrl: null,
      lastSyncAt: null,
      syncStatus: "never",
      syncError: null,
      stats: null,
      epgStatus: "never",
      epgSyncedAt: null,
      epgError: null,
      epgStats: {},
      epgOffsetMin: 0,
    });
    const p = (id: string, isDefault: boolean, enabled = true) => ({
      id,
      kind: "m3u" as const,
      name: id,
      config: {},
      hasSecret: false,
      enabled,
      isDefault,
      createdAt: 0,
      updatedAt: 0,
      playlists: [pl(`${id}-pl`)],
    });
    expect(pickPlaylist([p("a", false), p("b", true)])?.playlist.id).toBe("b-pl");
    expect(pickPlaylist([p("a", false, false), p("b", true, false)])).toBeNull();
    expect(pickPlaylist([p("a", false), p("b", true, false)])?.playlist.id).toBe("a-pl");
  });
});

describe("SourceDialog", () => {
  it("tests the connection and creates the source with secrets kept apart", async () => {
    // A Tauri window, so the dialog's actions are enabled.
    (window as unknown as Record<string, unknown>)["__TAURI_INTERNALS__"] ??= {};
    let created: ProviderInput | null = null;
    mockIPC((cmd, args) => {
      if (cmd === "source_test") return { strategy: "xtream", account: null, message: "Account active · Xtream API verified" };
      if (cmd === "provider_create") {
        created = (args as { input: ProviderInput }).input;
        return { id: "p1", playlists: [] };
      }
      if (cmd === "providers_list") return [];
      return null;
    });
    useSourceDialog.getState().show();
    render(
      <QueryClientProvider client={createQueryClient()}>
        <SourceDialog />
      </QueryClientProvider>,
    );
    const user = userEvent.setup();
    await user.click(screen.getByRole("tab", { name: "Xtream Codes" }));
    await user.type(screen.getByLabelText("Server"), "http://s.example:8080");
    await user.type(screen.getByLabelText("User name"), "me");
    await user.type(screen.getByLabelText("Password"), "pw");
    await user.click(screen.getByRole("button", { name: "Test connection" }));
    expect(await screen.findByText("Account active · Xtream API verified")).toBeInTheDocument();
    await user.click(screen.getByRole("button", { name: "Add and import" }));
    await expect.poll(() => created).not.toBeNull();
    const input = created as unknown as ProviderInput;
    expect(input.kind).toBe("xtream");
    expect(JSON.stringify(input.config)).not.toContain('"pw"');
    expect(useSourceDialog.getState().open).toBe(false);
  });

  it("offers to add an Xtream-style link as an Xtream account, with only the chosen sections", async () => {
    (window as unknown as Record<string, unknown>)["__TAURI_INTERNALS__"] ??= {};
    let created: ProviderInput | null = null;
    mockIPC((cmd, args) => {
      if (cmd === "provider_create") {
        created = (args as { input: ProviderInput }).input;
        return { id: "p2", playlists: [] };
      }
      if (cmd === "providers_list") return [];
      return null;
    });
    useSourceDialog.getState().show();
    render(
      <QueryClientProvider client={createQueryClient()}>
        <SourceDialog />
      </QueryClientProvider>,
    );
    const user = userEvent.setup();
    await user.type(screen.getByLabelText(/^Playlist address/), "http://s.example:8080/get.php?username=me&password=pw&type=m3u_plus");
    await user.click(screen.getByRole("button", { name: "Advanced options" }));
    await user.click(screen.getByRole("switch", { name: "Import Movies" }));
    await user.click(screen.getByRole("button", { name: "Use Xtream (recommended)" }));
    expect(screen.getByLabelText("Server")).toHaveValue("http://s.example:8080");
    expect(screen.getByLabelText("User name")).toHaveValue("me");
    await user.click(screen.getByRole("button", { name: "Add and import" }));
    await expect.poll(() => created).not.toBeNull();
    const input = created as unknown as ProviderInput;
    expect(input.kind).toBe("xtream");
    expect((input.config as { sections: unknown }).sections).toEqual({ live: true, movies: false, series: true });
    expect(JSON.stringify(input.config)).not.toContain("pw");
  });
});
