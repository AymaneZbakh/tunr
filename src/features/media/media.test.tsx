import { QueryClientProvider } from "@tanstack/react-query";
import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, describe, expect, it } from "vitest";

import { useNav } from "@/app/navStore";
import type { DownloadView } from "@/bindings/DownloadView";
import type { MediaSettingsView } from "@/bindings/MediaSettingsView";
import type { RecordingView } from "@/bindings/RecordingView";
import type { SourceSaving } from "@/bindings/SourceSaving";
import { queryClient } from "@/lib/queryClient";
import { DownloadButton } from "./DownloadButton";
import { DownloadsPage } from "./DownloadsPage";
import { MediaSettings } from "./MediaSettings";
import { GRID } from "./MultiviewPage";
import { RecordingsPage } from "./RecordingsPage";

const wrap = (ui: React.ReactNode) => render(<QueryClientProvider client={queryClient}>{ui}</QueryClientProvider>);

afterEach(() => {
  clearMocks();
  queryClient.clear();
});

const settingsView: MediaSettingsView = {
  settings: { downloadDir: null, recordingDir: null, padBeforeMin: 2, padAfterMin: 5, recordMinutes: 60, maxDownloads: 2, multiviewMax: 4 },
  downloadDir: "C:\\Users\\me\\Videos\\TUNR\\Downloads",
  recordingDir: "C:\\Users\\me\\Videos\\TUNR\\Recordings",
  downloadFree: 50 * 1024 ** 3,
  recordingFree: 50 * 1024 ** 3,
};

const dl = (over: Partial<DownloadView>): DownloadView => ({
  id: 1,
  item: { kind: "movie", id: 10 },
  title: "A Movie",
  subtitle: "2024",
  poster: null,
  language: null,
  quality: null,
  state: "downloading",
  bytesTotal: 1000,
  bytesDone: 250,
  attempts: 0,
  waiting: null,
  error: null,
  path: null,
  fileExists: false,
  createdAt: 0,
  completedAt: null,
  ...over,
});

const rec = (over: Partial<RecordingView>): RecordingView => ({
  id: 1,
  channelId: 5,
  channelName: "News One",
  programId: null,
  title: "Evening news",
  startMs: Date.UTC(2026, 0, 1, 18),
  endMs: Date.UTC(2026, 0, 1, 19),
  padBeforeS: 120,
  padAfterS: 300,
  state: "scheduled",
  path: null,
  bytes: 0,
  reconnects: 0,
  error: null,
  fileExists: false,
  startedAt: null,
  finishedAt: null,
  ...over,
});

describe("DownloadsPage", () => {
  it("separates the queue from finished titles and drives pause and delete through IPC", async () => {
    const calls: [string, unknown][] = [];
    let list = [dl({ id: 1 }), dl({ id: 2, title: "Done Movie", state: "completed", bytesDone: 1000, path: "x.mkv", fileExists: true })];
    mockIPC((cmd, args) => {
      calls.push([cmd, args]);
      if (cmd === "downloads_list") return list;
      if (cmd === "media_settings_get") return settingsView;
      if (cmd === "download_pause") return null;
      if (cmd === "download_remove") {
        list = list.filter((d) => d.id !== (args as { id: number }).id);
        return null;
      }
      throw new Error(`unexpected command ${cmd}`);
    });
    wrap(<DownloadsPage />);
    const queue = await screen.findByRole("list", { name: "Download queue" });
    expect(within(queue).getAllByText("A Movie").length).toBeGreaterThan(0);
    expect(within(queue).getByText(/2024 · .+ of .+/)).toBeInTheDocument();
    const done = screen.getByRole("list", { name: "Downloaded titles" });
    expect(within(done).getByRole("button", { name: "Play" })).toBeInTheDocument();

    const user = userEvent.setup();
    await user.click(within(queue).getByRole("button", { name: "Pause" }));
    await waitFor(() => expect(calls).toContainEqual(["download_pause", { id: 1 }]));

    await user.click(within(done).getByRole("button", { name: "Remove" }));
    await user.click(await screen.findByRole("button", { name: "Delete file" }));
    await waitFor(() => expect(calls).toContainEqual(["download_remove", { id: 2, deleteFile: true }]));
    await waitFor(() => expect(screen.queryAllByText("Done Movie")).toHaveLength(0));
  });

  it("explains how to start when there are no downloads", async () => {
    mockIPC((cmd) => (cmd === "downloads_list" ? [] : cmd === "media_settings_get" ? settingsView : null));
    wrap(<DownloadsPage />);
    expect(await screen.findByText("No downloads yet")).toBeInTheDocument();
    expect(screen.getByText(/only for content your subscription lets you keep/)).toBeInTheDocument();
  });
});

describe("RecordingsPage", () => {
  it("groups recordings by state and stops a running one", async () => {
    const calls: string[] = [];
    mockIPC((cmd) => {
      calls.push(cmd);
      if (cmd === "recordings_list")
        return [
          rec({ id: 1, state: "recording", title: "Live match", bytes: 2048, fileExists: true, path: "a.ts" }),
          rec({ id: 2, state: "scheduled", title: "Later show" }),
          rec({ id: 3, state: "partial", title: "Cut short", bytes: 4096, fileExists: true, path: "b.ts", error: "The stream ended early" }),
        ];
      if (cmd === "media_settings_get") return settingsView;
      if (cmd === "recording_stop") return null;
      throw new Error(`unexpected command ${cmd}`);
    });
    wrap(<RecordingsPage />);
    const now = await screen.findByRole("list", { name: "Recording now" });
    expect(within(now).getByText("Live match")).toBeInTheDocument();
    expect(within(screen.getByRole("list", { name: "Scheduled recordings" })).getByText("Later show")).toBeInTheDocument();
    const recorded = screen.getByRole("list", { name: "Recorded" });
    expect(within(recorded).getByText("The stream ended early")).toBeInTheDocument();
    expect(within(recorded).getByText("Partly recorded")).toBeInTheDocument();

    await userEvent.setup().click(within(now).getByRole("button", { name: "Stop" }));
    await waitFor(() => expect(calls).toContain("recording_stop"));
  });
});

describe("MediaSettings", () => {
  it("turns saving on per source and shows the account's connection limit", async () => {
    let sources: SourceSaving[] = [{ providerId: "p1", name: "My Source", kind: "xtream", allowSaving: false, maxConnections: null, reportedConnections: 2 }];
    const sets: unknown[] = [];
    mockIPC((cmd, args) => {
      if (cmd === "media_settings_get") return settingsView;
      if (cmd === "media_sources") return sources;
      if (cmd === "media_connections") return [{ providerId: "p1", kind: "playback", count: 1 }];
      if (cmd === "media_source_set") {
        sets.push(args);
        sources = [{ ...sources[0]!, allowSaving: (args as { allowSaving: boolean }).allowSaving }];
        return sources;
      }
      throw new Error(`unexpected command ${cmd}`);
    });
    wrap(<MediaSettings />);
    const toggle = await screen.findByRole("switch", { name: "Allow saving from My Source" });
    expect(toggle).toHaveAttribute("aria-checked", "false");
    expect(screen.getByText("Your account reports 2.")).toBeInTheDocument();
    expect(await screen.findByText("1 watching")).toBeInTheDocument();

    await userEvent.setup().click(toggle);
    await waitFor(() => expect(sets).toEqual([{ providerId: "p1", allowSaving: true, maxConnections: null }]));
    await waitFor(() => expect(toggle).toHaveAttribute("aria-checked", "true"));
  });
});

describe("DownloadButton", () => {
  it("queues a download, then reflects its state", async () => {
    let current: DownloadView | null = null;
    mockIPC((cmd) => {
      if (cmd === "download_of") return current;
      if (cmd === "downloads_list") return current ? [current] : [];
      if (cmd === "download_add") {
        current = dl({ state: "queued", bytesDone: 0 });
        return current;
      }
      throw new Error(`unexpected command ${cmd}`);
    });
    wrap(<DownloadButton item={{ kind: "movie", id: 10 }} title="A Movie" />);
    await userEvent.setup().click(await screen.findByRole("button", { name: "Download" }));
    expect(await screen.findByRole("button", { name: "Queued" })).toBeInTheDocument();
  });

  it("opens the Downloads page for a finished download", async () => {
    mockIPC((cmd) => (cmd === "download_of" ? dl({ state: "completed", bytesDone: 1000, fileExists: true }) : null));
    wrap(<DownloadButton item={{ kind: "movie", id: 10 }} title="A Movie" />);
    await userEvent.setup().click(await screen.findByRole("button", { name: "Downloaded" }));
    expect(useNav.getState().view).toBe("downloads");
  });
});

describe("multi-view layouts", () => {
  it("has one cell per channel in every layout", () => {
    expect(GRID[2].cells).toHaveLength(2);
    expect(GRID[3].cells).toHaveLength(3);
    expect(GRID[4].cells).toHaveLength(4);
  });
});
