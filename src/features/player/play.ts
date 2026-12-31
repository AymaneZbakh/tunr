import type { ItemRef } from "@/bindings/ItemRef";
import { call, IpcCallError } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";
import { usePlayerStore } from "./playerStore";

let attaching: Promise<void> | null = null;

/** Attaches the native engine once per app session (idempotent on the backend). */
export function ensureAttached(): Promise<void> {
  attaching ??= call("player_attach")
    .then((info) => usePlayerStore.getState().setInfo(info))
    .catch((e: unknown) => {
      attaching = null;
      throw e;
    });
  return attaching;
}

export function describeError(e: unknown): string {
  if (e instanceof IpcCallError) return e.message;
  return e instanceof Error ? e.message : String(e);
}

/**
 * Starts playback of a library item; the backend picks the version (the one
 * given, else the best under the user's preferences), resolves its stream and
 * supervises recovery. A movie or episode left unfinished resumes where it
 * stopped unless `fromStart` is set.
 */
export async function playItem(item: ItemRef, title: string, live: boolean, variant?: number, fromStart = false): Promise<void> {
  const { setNowPlaying } = usePlayerStore.getState();
  setNowPlaying({ item, title, live, status: "starting", ...(variant !== undefined ? { variant } : {}) });
  try {
    await ensureAttached();
    const started = await call("player_play_item", { item, variant: variant ?? null, fromStart });
    const np = usePlayerStore.getState().nowPlaying;
    if (np?.item === item) {
      usePlayerStore.setState({ nowPlaying: { ...np, title: started.title, live: started.live, status: "playing" } });
    }
    // The play is in the history now: refresh the lists that show it.
    for (const key of ["history", "home"]) void queryClient.invalidateQueries({ queryKey: [...queryKeys.catalog, key] });
    void queryClient.invalidateQueries({ queryKey: [...queryKeys.catalog, "live", "recent"] });
  } catch (e) {
    // A newer selection replaced this one: not a failure.
    if (e instanceof IpcCallError && e.kind === "cancelled") return;
    const np = usePlayerStore.getState().nowPlaying;
    if (np?.item === item) usePlayerStore.setState({ nowPlaying: { ...np, status: "error", error: describeError(e) } });
  }
}

export function stopPlayback(): void {
  usePlayerStore.getState().setNowPlaying(null);
  void call("player_command", { command: { type: "stop" } }).catch(() => undefined);
}
