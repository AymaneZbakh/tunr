// Watch history: what was played, newest first, one row per item at its latest
// play. Every control here acts on the database (resume, remove one entry,
// mark watched, clear a kind or everything).
import { useState } from "react";
import { useInfiniteQuery, useMutation, useQueryClient } from "@tanstack/react-query";
import { Check, Eye, EyeOff, History, Info, MoreHorizontal, Play, RotateCcw, Trash2, Tv } from "lucide-react";

import type { HistoryKind } from "@/bindings/HistoryKind";
import type { WatchedItem } from "@/bindings/WatchedItem";
import { useNav } from "@/app/navStore";
import { useActiveLibrary } from "@/features/library/catalog";
import { episodeTitle } from "@/features/player/progress";
import { playItem } from "@/features/player/play";
import { call } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { Button, IconButton } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { Artwork, ChannelLogo } from "@/ui/media";
import { MenuButton, MenuItem, MenuSeparator } from "@/ui/Popover";
import { EmptyState, Placeholder, ProgressBar } from "@/ui/primitives";
import { PageHeader } from "@/ui/Section";
import { SegmentedTabs } from "@/ui/Tabs";

type Tab = "all" | HistoryKind;
const PAGE = 40;

export const historyKey = [...queryKeys.catalog, "history"] as const;

const KIND_LABEL: Record<HistoryKind, string> = { channel: "Live TV", movie: "Movies", episode: "Episodes" };

/** "Just now", "12 min ago", "Yesterday", "3 Mar". */
export function whenPlayed(atS: number, nowMs = Date.now()): string {
  const diff = Math.max(0, nowMs / 1000 - atS);
  if (diff < 60) return "Just now";
  if (diff < 3600) return `${Math.floor(diff / 60)} min ago`;
  const then = new Date(atS * 1000);
  const today = new Date(nowMs);
  today.setHours(0, 0, 0, 0);
  if (then >= today) return then.toLocaleTimeString(undefined, { hour: "2-digit", minute: "2-digit" });
  if (then.getTime() >= today.getTime() - 86_400_000) return "Yesterday";
  return then.toLocaleDateString(undefined, { day: "numeric", month: "short", ...(then.getFullYear() !== today.getFullYear() ? { year: "numeric" } : {}) });
}

function useWatched(kind: HistoryKind | null, enabled: boolean) {
  return useInfiniteQuery({
    queryKey: [...historyKey, kind ?? "all"],
    enabled,
    initialPageParam: 0,
    queryFn: ({ pageParam }) => call("watched_list", { kind, offset: pageParam, limit: PAGE }),
    getNextPageParam: (p) => p.next ?? undefined,
  });
}

/** Refreshes every view that reflects history or resume points. */
function useRefresh() {
  const qc = useQueryClient();
  return () => void qc.invalidateQueries({ queryKey: queryKeys.catalog });
}

function play(item: WatchedItem, fromStart = false) {
  const t = item.target;
  if (t.kind === "channel") void playItem(t, item.title, true);
  else if (t.kind === "movie") void playItem(t, item.title, false, undefined, fromStart);
  else {
    const m = /^S(\d+) · E(\d+)/.exec(item.subtitle ?? "");
    const title = m ? episodeTitle({ seriesTitle: item.title, season: Number(m[1]), number: Number(m[2]) }) : item.title;
    void playItem(t, title, false, undefined, fromStart);
  }
}

function Row({ item }: { item: WatchedItem }) {
  const reveal = useNav((s) => s.reveal);
  const refresh = useRefresh();
  const forget = useMutation({ mutationFn: () => call("history_forget", { target: item.target }), onSettled: refresh });
  const mark = useMutation({
    mutationFn: (watched: boolean) =>
      item.target.kind === "channel" ? Promise.resolve() : call("progress_mark", { target: item.target, watched }),
    onSettled: refresh,
  });
  const t = item.target;
  const progress = item.positionMs != null && item.durationMs ? Math.min(1, item.positionMs / item.durationMs) : null;
  const started = progress != null && progress > 0 && !item.completed;

  const details = () => {
    if (t.kind === "channel") reveal({ kind: "channel", id: `c${t.id}`, title: item.title });
    else if (t.kind === "movie") reveal({ kind: "movie", id: `m${t.id}`, title: item.title });
    else if (item.seriesId != null) reveal({ kind: "series", id: `s${item.seriesId}`, title: item.title });
  };

  return (
    <li className="panel group flex items-center gap-4 rounded-lg p-2.5 pr-3">
      <button
        type="button"
        onClick={() => play(item)}
        aria-label={`${started ? "Resume" : "Play"} ${item.title}`}
        className="pressable focus-ring relative shrink-0 overflow-hidden rounded-md"
      >
        {t.kind === "channel" ? (
          <div className="grid h-[60px] w-[106px] place-items-center bg-surface-2">
            <ChannelLogo name={item.title} url={item.image ?? undefined} size={40} />
          </div>
        ) : (
          <div className="relative h-[60px] w-[106px]">
            <Artwork src={item.image} seed={`${t.kind}${t.id}`} title={item.title} />
          </div>
        )}
        <span className="on-picture absolute inset-0 grid place-items-center bg-black/45 opacity-0 transition-opacity group-hover:opacity-100">
          <Play size={18} fill="currentColor" aria-hidden />
        </span>
        {progress != null && progress > 0 && !item.completed && (
          <ProgressBar value={progress} className="absolute inset-x-1.5 bottom-1.5" />
        )}
      </button>
      <div className="min-w-0 flex-1">
        <div className="truncate text-sm font-semibold">{item.title}</div>
        <div className="truncate text-xs text-ink-3">
          {item.subtitle ?? KIND_LABEL[t.kind]}
        </div>
        <div className="mt-0.5 flex items-center gap-2 text-2xs text-ink-4">
          <span>{whenPlayed(item.lastPlayedAt)}</span>
          {item.plays > 1 && <span>· {item.plays} plays</span>}
          {item.completed && (
            <span className="inline-flex items-center gap-1 text-gold">
              · <Check size={11} aria-hidden /> Watched
            </span>
          )}
        </div>
      </div>
      <Button size="sm" variant={started ? "primary" : "secondary"} icon={<Play size={13} fill="currentColor" />} onClick={() => play(item)}>
        {t.kind === "channel" ? "Watch" : started ? "Resume" : "Play"}
      </Button>
      <MenuButton
        label={`${item.title} options`}
        placement="bottom-end"
        trigger={(p) => (
          <IconButton {...p} label="More options" size="sm" tooltip={false}>
            <MoreHorizontal size={16} />
          </IconButton>
        )}
      >
        {(close) => (
          <>
            {t.kind !== "channel" && started && (
              <MenuItem icon={<RotateCcw />} onSelect={() => (close(), play(item, true))}>
                Play from start
              </MenuItem>
            )}
            {(t.kind !== "episode" || item.seriesId != null) && (
              <MenuItem icon={<Info />} onSelect={() => (close(), details())}>
                {t.kind === "channel" ? "Show in Live TV" : t.kind === "movie" ? "Movie details" : "Go to series"}
              </MenuItem>
            )}
            {t.kind !== "channel" && (
              <MenuItem icon={item.completed ? <EyeOff /> : <Eye />} onSelect={() => (close(), mark.mutate(!item.completed))}>
                {item.completed ? "Mark as unwatched" : "Mark as watched"}
              </MenuItem>
            )}
            <MenuSeparator />
            <MenuItem icon={<Trash2 />} onSelect={() => (close(), forget.mutate())}>
              Remove from history
            </MenuItem>
          </>
        )}
      </MenuButton>
    </li>
  );
}

function ListSkeleton() {
  return (
    <ul aria-busy className="flex flex-col gap-2">
      {Array.from({ length: 6 }, (_, i) => (
        <li key={i} className="panel flex items-center gap-4 rounded-lg p-2.5">
          <Placeholder className="h-[60px] w-[106px] rounded-md" />
          <div className="flex flex-1 flex-col gap-2">
            <Placeholder className="h-3.5 w-1/3 rounded" />
            <Placeholder className="h-3 w-1/4 rounded" />
          </div>
        </li>
      ))}
    </ul>
  );
}

export function HistoryPage() {
  const { mode } = useActiveLibrary();
  const [tab, setTab] = useState<Tab>("all");
  const [confirm, setConfirm] = useState(false);
  const refresh = useRefresh();
  const kind = tab === "all" ? null : tab;
  const q = useWatched(kind, mode === "db");
  const clear = useMutation({
    mutationFn: () => call("history_clear_kind", { kind }),
    onSettled: () => {
      setConfirm(false);
      refresh();
    },
  });
  const items = q.data?.pages.flatMap((p) => p.items) ?? [];
  const what = kind ? KIND_LABEL[kind].toLowerCase() : "everything";

  if (mode !== "db") {
    return (
      <EmptyState icon={<History />} title="No history yet">
        Add a source and play something: channels, movies and episodes you watch are listed here.
      </EmptyState>
    );
  }

  return (
    <div className="flex flex-col gap-6">
      <PageHeader
        subtitle="What you played, newest first"
        actions={
          <>
            <SegmentedTabs
              label="History type"
              size="sm"
              value={tab}
              onChange={setTab}
              items={[
                { value: "all", label: "All" },
                { value: "channel", label: "Live TV" },
                { value: "movie", label: "Movies" },
                { value: "episode", label: "Episodes" },
              ]}
            />
            <Button size="sm" variant="ghost" icon={<Trash2 size={14} />} disabled={items.length === 0} onClick={() => setConfirm(true)}>
              Clear
            </Button>
          </>
        }
      />

      {q.isPending ? (
        <ListSkeleton />
      ) : q.isError ? (
        <EmptyState icon={<History />} title="History could not be loaded" actions={<Button onClick={() => void q.refetch()}>Try again</Button>}>
          {String((q.error as Error).message ?? q.error)}
        </EmptyState>
      ) : items.length === 0 ? (
        <EmptyState icon={tab === "channel" ? <Tv /> : <History />} title={tab === "all" ? "Nothing watched yet" : `No ${KIND_LABEL[tab].toLowerCase()} watched yet`}>
          Channels, movies and episodes you play are listed here, with the place you stopped.
        </EmptyState>
      ) : (
        <>
          <ul className="flex flex-col gap-2">
            {items.map((i) => (
              <Row key={`${i.target.kind}${i.target.id}`} item={i} />
            ))}
          </ul>
          {q.hasNextPage && (
            <div className="flex justify-center">
              <Button onClick={() => void q.fetchNextPage()} disabled={q.isFetchingNextPage}>
                {q.isFetchingNextPage ? "Loading…" : "Show more"}
              </Button>
            </div>
          )}
        </>
      )}

      <Dialog
        open={confirm}
        onClose={() => setConfirm(false)}
        size="sm"
        title={kind ? `Clear ${what} history?` : "Clear all history?"}
        description="Removes the play entries. Resume points and watched marks are kept; clear those in Settings › Privacy."
        footer={
          <>
            <Button variant="ghost" onClick={() => setConfirm(false)}>
              Cancel
            </Button>
            <Button variant="primary" onClick={() => clear.mutate()} disabled={clear.isPending}>
              Clear history
            </Button>
          </>
        }
      >
        {null}
      </Dialog>
    </div>
  );
}
