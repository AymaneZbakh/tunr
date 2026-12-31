// Previous and next channel. The order is the list the channel was picked
// from on the Live TV page; picked anywhere else, its own category.
import type { LibraryChannel } from "@/bindings/LibraryChannel";
import type { LibraryQuery } from "@/bindings/LibraryQuery";
import { call } from "@/lib/ipc";
import { playItem } from "./play";
import { usePlayerStore } from "./playerStore";

/** A channel list, whatever page of it is loaded. */
export type ZapList = Omit<LibraryQuery, "cursor" | "limit">;

/** Pressed several times quickly, only the last channel is opened (providers limit connections). */
const SETTLE_MS = 250;
const PAGE = 200;
/** A list read less than this ago is not read again. */
const FRESH_MS = 60_000;

let picked: ZapList | null = null;

/** The list the next channel is picked from (null: each channel's own category). */
export function setZapList(list: ZapList | null): void {
  picked = list;
}

let read: { key: string; at: number; items: LibraryChannel[]; cursor: string | null; more: boolean } | null = null;

/** Playlists dress headings up as channels ("##### SPORTS #####"): stepping skips them. */
const isHeading = (name: string) => /^\s*([#=*_~|•-])\1/.test(name);

/** `steps` away from a channel in a list, stopping at its ends; null when the channel is not in it. */
async function within(list: ZapList, from: number, steps: number): Promise<LibraryChannel | null> {
  const key = JSON.stringify(list);
  if (read?.key !== key || Date.now() - read.at > FRESH_MS) read = { key, at: Date.now(), items: [], cursor: null, more: true };
  const r = read;
  for (;;) {
    const items = r.items.filter((c) => c.channelId === from || !isHeading(c.name));
    const at = items.findIndex((c) => c.channelId === from);
    if (at >= 0 && (at + steps < items.length || !r.more)) return items[Math.min(items.length - 1, Math.max(0, at + steps))] ?? null;
    if (!r.more) return null;
    const page = await call("library_channels", { query: { ...list, cursor: r.cursor, limit: PAGE } });
    r.items.push(...page.items);
    r.cursor = page.nextCursor;
    r.more = page.nextCursor !== null;
  }
}

/** The channel `steps` after (or, negative, before) this one. */
export async function channelAway(from: number, steps: number): Promise<LibraryChannel | null> {
  const here = picked && (await within(picked, from, steps));
  if (here) return here;
  const [own] = await call("library_channels_by_id", { ids: [from] });
  if (!own) return null;
  return within({ playlistId: null, category: own.category, sort: "position", search: null, favoritesOnly: false }, from, steps);
}

let pending = 0;
let timer = 0;

/** Switches to the next (1) or previous (-1) channel. */
export function zap(step: 1 | -1): void {
  pending += step;
  window.clearTimeout(timer);
  timer = window.setTimeout(() => {
    const steps = pending;
    pending = 0;
    const item = usePlayerStore.getState().nowPlaying?.item;
    if (item?.kind !== "channel" || steps === 0) return;
    void channelAway(item.id, steps)
      .then((to) => {
        // Something else was started meanwhile, or this is the end of the list.
        if (!to || to.channelId === item.id || usePlayerStore.getState().nowPlaying?.item !== item) return;
        void playItem({ kind: "channel", id: to.channelId }, to.name, true);
      })
      .catch(() => undefined);
  }, SETTLE_MS);
}
