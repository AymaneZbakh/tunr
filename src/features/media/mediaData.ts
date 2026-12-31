// Recordings, downloads, catch-up and multi-view: queries, backend events and
// actions. The backend owns every job; this module only reads and asks.
import { useEffect } from "react";
import { useQuery } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";

import type { DownloadView } from "@/bindings/DownloadView";
import type { ItemRef } from "@/bindings/ItemRef";
import type { RecordingView } from "@/bindings/RecordingView";
import type { SavedKind } from "@/bindings/SavedKind";
import { ensureAttached, describeError } from "@/features/player/play";
import { usePlayerStore } from "@/features/player/playerStore";
import { call, IpcCallError, isTauri } from "@/lib/ipc";
import { queryClient } from "@/lib/queryClient";

export const mediaKeys = {
  all: ["media"] as const,
  downloads: ["media", "downloads"] as const,
  recordings: ["media", "recordings"] as const,
  planned: ["media", "planned"] as const,
  settings: ["media", "settings"] as const,
  sources: ["media", "sources"] as const,
  connections: ["media", "connections"] as const,
  downloadOf: (item: ItemRef) => ["media", "download-of", item.kind, item.id] as const,
};

/* ---------------------------------------------------------------- notices */

export interface Notice {
  id: number;
  text: string;
  tone: "ok" | "error";
}

interface NoticeStore {
  notices: Notice[];
  push: (text: string, tone?: Notice["tone"]) => void;
  dismiss: (id: number) => void;
}

let nextNotice = 1;

/** Short confirmations and errors for actions started from anywhere in the app. */
export const useNotices = create<NoticeStore>()((set, get) => ({
  notices: [],
  push: (text, tone = "ok") => {
    const id = nextNotice++;
    set({ notices: [...get().notices.slice(-2), { id, text, tone }] });
    window.setTimeout(() => get().dismiss(id), tone === "error" ? 7000 : 4000);
  },
  dismiss: (id) => set({ notices: get().notices.filter((n) => n.id !== id) }),
}));

export const notify = (text: string, tone: Notice["tone"] = "ok") => useNotices.getState().push(text, tone);

export function errorText(e: unknown): string {
  const raw = e instanceof IpcCallError ? e.message : e instanceof Error ? e.message : String(e);
  // Backend messages start lower-case ("invalid input: …" is stripped there); make them read as sentences.
  return raw.charAt(0).toUpperCase() + raw.slice(1);
}

/** Runs an action, reporting failure as a notice; resolves to whether it worked. */
export async function attempt(run: () => Promise<unknown>, done?: string): Promise<boolean> {
  try {
    await run();
    if (done) notify(done);
    return true;
  } catch (e) {
    if (!(e instanceof IpcCallError && e.kind === "cancelled")) notify(errorText(e), "error");
    return false;
  }
}

/* ----------------------------------------------------------------- events */

const TOPIC_KEYS: Record<string, readonly (readonly string[])[]> = {
  downloads: [mediaKeys.downloads, ["media", "download-of"]],
  recordings: [mediaKeys.recordings, mediaKeys.planned],
  connections: [mediaKeys.connections],
};

/**
 * Refreshes media lists when the backend reports a change. Progress arrives
 * about once a second per job; refetches are coalesced per topic.
 */
export function useMediaEvents(): void {
  useEffect(() => {
    if (!isTauri()) return;
    const pending = new Map<string, number>();
    const off = listen<string>("media://changed", (e) => {
      const topic = e.payload;
      if (pending.has(topic)) return;
      pending.set(
        topic,
        window.setTimeout(() => {
          pending.delete(topic);
          for (const key of TOPIC_KEYS[topic] ?? []) void queryClient.invalidateQueries({ queryKey: key });
        }, 400),
      );
    });
    return () => {
      for (const t of pending.values()) window.clearTimeout(t);
      void off.then((f) => f());
    };
  }, []);
}

/* ---------------------------------------------------------------- queries */

export const useDownloads = () => useQuery({ queryKey: mediaKeys.downloads, queryFn: () => call("downloads_list"), enabled: isTauri() });
export const useRecordings = () => useQuery({ queryKey: mediaKeys.recordings, queryFn: () => call("recordings_list"), enabled: isTauri() });
export const useMediaSettings = () => useQuery({ queryKey: mediaKeys.settings, queryFn: () => call("media_settings_get"), enabled: isTauri() });
export const useMediaSources = () => useQuery({ queryKey: mediaKeys.sources, queryFn: () => call("media_sources"), enabled: isTauri() });

export function useDownloadOf(item: ItemRef | null) {
  return useQuery({
    queryKey: item ? mediaKeys.downloadOf(item) : ["media", "download-of", "none"],
    queryFn: () => (item ? call("download_of", { item }) : null),
    enabled: isTauri() && !!item,
  });
}

/** Scheduled and running recordings of these channels in a window (guide markers). */
export function usePlannedRecordings(channels: number[], from: number, to: number) {
  return useQuery({
    queryKey: [...mediaKeys.planned, channels.join(","), from, to],
    queryFn: () => call("recordings_planned", { channels, from, to }),
    enabled: isTauri() && channels.length > 0,
    staleTime: 30_000,
  });
}

const refresh = (key: readonly unknown[]) => void queryClient.invalidateQueries({ queryKey: key });

/* ---------------------------------------------------------------- actions */

export async function downloadItem(item: ItemRef, title: string): Promise<boolean> {
  return attempt(async () => {
    await call("download_add", { item });
    refresh(mediaKeys.downloads);
    refresh(mediaKeys.downloadOf(item));
  }, `“${title}” added to Downloads`);
}

export async function recordNow(channelId: number, channel: string): Promise<boolean> {
  return attempt(async () => {
    const r = await call("recording_now", { channelId });
    refresh(mediaKeys.recordings);
    refresh(mediaKeys.planned);
    notify(`Recording “${r.title}” on ${channel}`);
  });
}

export async function recordProgram(channelId: number, programId: number): Promise<boolean> {
  return attempt(async () => {
    const r = await call("recording_schedule", {
      request: { channelId, programId, title: null, startMs: null, endMs: null, padBeforeMin: null, padAfterMin: null },
    });
    refresh(mediaKeys.recordings);
    refresh(mediaKeys.planned);
    notify(r.startMs - r.padBeforeS * 1000 <= Date.now() ? `Recording “${r.title}”` : `“${r.title}” will be recorded`);
  });
}

export async function stopRecording(r: Pick<RecordingView, "id" | "title" | "state">): Promise<boolean> {
  return attempt(async () => {
    await call("recording_stop", { id: r.id });
    refresh(mediaKeys.recordings);
    refresh(mediaKeys.planned);
  }, r.state === "recording" ? `Stopping “${r.title}”` : `“${r.title}” will not be recorded`);
}

/**
 * Plays a finished download or a recording in the main player. A download of
 * a title still in the library keeps its resume point; with no library item
 * (it left every source) nothing is tracked.
 */
export async function playSaved(kind: SavedKind, id: number, libraryItem: ItemRef | null, title: string): Promise<void> {
  const { setNowPlaying } = usePlayerStore.getState();
  const item: ItemRef = libraryItem ?? { kind: "channel", id: 0 };
  const retry = () => void playSaved(kind, id, libraryItem, title);
  setNowPlaying({ item, title, live: !libraryItem, status: "starting", retry });
  try {
    await ensureAttached();
    await call("media_play_file", { kind, id });
    const np = usePlayerStore.getState().nowPlaying;
    if (np?.item === item) usePlayerStore.setState({ nowPlaying: { ...np, status: "playing" } });
  } catch (e) {
    const np = usePlayerStore.getState().nowPlaying;
    if (np?.item === item) usePlayerStore.setState({ nowPlaying: { ...np, status: "error", error: describeError(e) } });
  }
}

/** Replays a past programme from the provider's catch-up. */
export async function playReplay(channelId: number, programId: number, title: string): Promise<void> {
  const item: ItemRef = { kind: "channel", id: channelId };
  const retry = () => void playReplay(channelId, programId, title);
  usePlayerStore.getState().setNowPlaying({ item, title, live: false, status: "starting", retry });
  try {
    await ensureAttached();
    const started = await call("catchup_play", { channelId, programId });
    const np = usePlayerStore.getState().nowPlaying;
    if (np?.item === item) usePlayerStore.setState({ nowPlaying: { ...np, title: started.title, status: "playing" } });
  } catch (e) {
    if (e instanceof IpcCallError && e.kind === "cancelled") return;
    const np = usePlayerStore.getState().nowPlaying;
    if (np?.item === item) usePlayerStore.setState({ nowPlaying: { ...np, status: "error", error: describeError(e) } });
  }
}

/* -------------------------------------------------------------- formatting */

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(n < 100 * 1024 ** 2 ? 1 : 0)} MB`;
  return `${(n / 1024 ** 3).toFixed(2)} GB`;
}

export const DOWNLOAD_STATE: Record<DownloadView["state"], string> = {
  queued: "Queued",
  downloading: "Downloading",
  paused: "Paused",
  completed: "Downloaded",
  failed: "Failed",
  cancelled: "Cancelled",
};

export const RECORDING_STATE: Record<RecordingView["state"], string> = {
  scheduled: "Scheduled",
  recording: "Recording",
  completed: "Recorded",
  partial: "Partly recorded",
  failed: "Failed",
  cancelled: "Cancelled",
};
