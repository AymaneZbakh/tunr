// Live TV data: guide grid and now/next for the rows on screen (fetched in
// blocks of channels, never the whole guide), programme details, reminders,
// recently watched channels and the user's favourite order.
import { useCallback, useMemo } from "react";
import { useMutation, useQueries, useQuery, useQueryClient } from "@tanstack/react-query";

import type { NowNext } from "@/bindings/NowNext";
import type { ProgramView } from "@/bindings/ProgramView";
import { channelFromRow, useActiveLibrary } from "@/features/library/catalog";
import type { Channel } from "@/features/library/types";
import { call, isTauri } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";

/** Channels per guide request: rows on screen are fetched block by block. */
export const BLOCK = 40;
export const HOUR = 3_600_000;
export const DAY = 24 * HOUR;

export const liveKeys = {
  all: [...queryKeys.catalog, "live"] as const,
  nowNext: (ids: readonly number[]) => [...queryKeys.catalog, "live", "now-next", ids.join(",")] as const,
  grid: (ids: readonly number[], day: number) => [...queryKeys.catalog, "live", "grid", day, ids.join(",")] as const,
  program: (channel: number, program: number) => [...queryKeys.catalog, "live", "program", channel, program] as const,
  reminders: [...queryKeys.catalog, "live", "reminders"] as const,
  recent: [...queryKeys.catalog, "live", "recent"] as const,
};

/** A guide programme as the UI uses it (database rows and preview data alike). */
export interface GuideProgram {
  /** Database id; absent for preview programmes. */
  id?: number;
  title: string;
  start: number;
  end: number;
  category?: string | null;
  episode?: string | null;
  description?: string;
  hasDetails: boolean;
  catchup: boolean;
  reminder: boolean;
}

export function fromView(p: ProgramView): GuideProgram {
  return {
    id: p.id,
    title: p.title,
    start: p.startMs,
    end: p.endMs,
    category: p.category,
    episode: p.episode,
    hasDetails: p.hasDetails,
    catchup: p.catchup,
    reminder: p.reminder,
  };
}

/** Preview channels carry their programmes inline. */
function previewPrograms(c: Channel, now: number): GuideProgram[] {
  return c.programs.map((p) => ({
    title: p.title,
    start: p.start,
    end: p.end,
    ...(p.description ? { description: p.description } : {}),
    hasDetails: !!p.description,
    catchup: c.catchup && p.start < now,
    reminder: false,
  }));
}

export interface NowNextView {
  now: GuideProgram | null;
  next: GuideProgram | null;
}

const EMPTY: NowNextView = { now: null, next: null };
const NO_PROGRAMS: GuideProgram[] = [];

function blocksOf(ids: readonly number[]): number[][] {
  const out: number[][] = [];
  for (let i = 0; i < ids.length; i += BLOCK) out.push(ids.slice(i, i + BLOCK));
  return out;
}

/** Indexes of the blocks covering rows [first, last] of a list. */
export function visibleBlocks(first: number, last: number): number[] {
  const out: number[] = [];
  for (let b = Math.floor(Math.max(0, first) / BLOCK); b <= Math.floor(Math.max(0, last) / BLOCK); b++) out.push(b);
  return out;
}

/**
 * Now/next for the rows on screen. `channels` is the whole loaded list; only
 * the blocks in `blocks` are requested. Refreshed every minute.
 */
export function useNowNext(channels: readonly Channel[], blocks: readonly number[], now: number): (c: Channel) => NowNextView {
  const ids = useMemo(() => channels.map((c) => c.ref?.channelId ?? 0), [channels]);
  const groups = useMemo(() => blocksOf(ids), [ids]);
  const wanted = blocks.filter((b) => b < groups.length);
  const results = useQueries({
    queries: wanted.map((b) => {
      const block = (groups[b] ?? []).filter((id) => id > 0);
      return {
        queryKey: liveKeys.nowNext(block),
        enabled: isTauri() && block.length > 0,
        queryFn: () => call("guide_now_next", { channelIds: block }),
        staleTime: 60_000,
        refetchInterval: 60_000,
      };
    }),
  });
  const byId = useMemo(() => {
    // Converted once per refresh, so rows can compare by reference.
    const map = new Map<number, NowNextView>();
    for (const r of results)
      for (const row of (r.data as NowNext[] | undefined) ?? [])
        map.set(row.channelId, { now: row.now ? fromView(row.now) : null, next: row.next ? fromView(row.next) : null });
    return map;
    // `results` is a new array every render: key on when each block last changed.
  }, [results.map((r) => r.dataUpdatedAt).join(",")]);
  return useCallback(
    (c: Channel): NowNextView => {
      if (!c.ref) {
        const list = previewPrograms(c, now);
        const i = list.findIndex((p) => p.start <= now && p.end > now);
        return { now: list[i] ?? null, next: list.find((p) => p.start >= (i >= 0 ? list[i]!.end : now)) ?? null };
      }
      const row = byId.get(c.ref.channelId);
      if (!row) return EMPTY;
      // Roll over locally when the current programme ends before the next refresh.
      if (row.now && row.now.end <= now) return { now: row.next && row.next.start <= now ? row.next : null, next: null };
      return row;
    },
    [byId, now],
  );
}

/** Start of the local day containing `ms`. */
export function dayStart(ms: number): number {
  const d = new Date(ms);
  d.setHours(0, 0, 0, 0);
  return d.getTime();
}

/**
 * Guide grid for the rows on screen, one local day at a time (plus the
 * evening before, for programmes running past midnight). Keyed by block and
 * day, so scrolling back is instant.
 */
export function useGuideGrid(channels: readonly Channel[], blocks: readonly number[], day: number, now: number): (c: Channel) => GuideProgram[] {
  const ids = useMemo(() => channels.map((c) => c.ref?.channelId ?? 0), [channels]);
  const groups = useMemo(() => blocksOf(ids), [ids]);
  const wanted = blocks.filter((b) => b < groups.length);
  const results = useQueries({
    queries: wanted.map((b) => {
      const block = (groups[b] ?? []).filter((id) => id > 0);
      return {
        queryKey: liveKeys.grid(block, day),
        enabled: isTauri() && block.length > 0,
        queryFn: () => call("guide_grid", { channelIds: block, fromMs: day - 6 * HOUR, toMs: day + DAY + 6 * HOUR }),
        staleTime: 5 * 60_000,
        placeholderData: (prev: unknown) => prev,
      };
    }),
  });
  const byId = useMemo(() => {
    const map = new Map<number, GuideProgram[]>();
    for (const r of results) for (const row of (r.data as { channelId: number; programs: ProgramView[] }[] | undefined) ?? []) map.set(row.channelId, row.programs.map(fromView));
    return map;
  }, [results.map((r) => r.dataUpdatedAt).join(",")]);
  return useCallback((c: Channel) => (c.ref ? (byId.get(c.ref.channelId) ?? NO_PROGRAMS) : previewPrograms(c, now)), [byId, now]);
}

export function useProgramDetail(channelId: number | null, programId: number | null) {
  return useQuery({
    queryKey: liveKeys.program(channelId ?? 0, programId ?? 0),
    enabled: isTauri() && channelId !== null && programId !== null,
    queryFn: () => call("guide_program", { channelId: channelId ?? 0, programId: programId ?? 0 }),
    staleTime: 5 * 60_000,
  });
}

export function useReminders() {
  return useQuery({
    queryKey: liveKeys.reminders,
    enabled: isTauri(),
    queryFn: () => call("reminders_list"),
    staleTime: 30_000,
    refetchInterval: 60_000,
  });
}

/** Sets or clears a programme reminder, then refreshes everything that shows it. */
export function useToggleReminder() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ channelId, programId }: { channelId: number; programId: number }) => call("reminder_toggle", { channelId, programId }),
    onSettled: () => void qc.invalidateQueries({ queryKey: liveKeys.all }),
  });
}

export function useRecentChannels(enabled: boolean) {
  const { mode } = useActiveLibrary();
  const q = useQuery({
    queryKey: liveKeys.recent,
    enabled: enabled && mode === "db",
    queryFn: () => call("library_recent_channels", { limit: 50 }),
    staleTime: 30_000,
  });
  const items = useMemo(() => (q.data ?? []).map(channelFromRow), [q.data]);
  return { items, loading: q.isPending && enabled && mode === "db" };
}

/** Saves the favourite channels' order and refreshes the lists. */
export function useReorderFavorites() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: (channelIds: number[]) => call("favorites_reorder", { channelIds }),
    onSettled: () => void qc.invalidateQueries({ queryKey: queryKeys.catalog }),
  });
}

/** Points a channel at a guide entry (null: back to the provider's id). */
export function useMapGuide() {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: ({ channelId, epgChannel }: { channelId: number; epgChannel: string | null }) => call("epg_mapping_set", { channelId, epgChannel }),
    onSettled: () => void qc.invalidateQueries({ queryKey: queryKeys.catalog }),
  });
}

/** "Starts in 5 min", "Ended", "42 min left". */
export function relativeLabel(p: GuideProgram, now: number): string {
  if (p.end <= now) return "Ended";
  if (p.start <= now) return `${Math.max(1, Math.round((p.end - now) / 60_000))} min left`;
  const mins = Math.round((p.start - now) / 60_000);
  if (mins < 60) return `Starts in ${Math.max(1, mins)} min`;
  const h = Math.floor(mins / 60);
  return `Starts in ${h} h${mins % 60 ? ` ${mins % 60} min` : ""}`;
}

export function progressOf(p: GuideProgram, now: number): number {
  return Math.min(1, Math.max(0, (now - p.start) / (p.end - p.start)));
}
