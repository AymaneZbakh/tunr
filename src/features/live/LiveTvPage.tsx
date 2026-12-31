// Live TV: the inline player and the selected channel's programme on top, a
// divider to share the height, and the full-width guide (or channel list)
// below, filtered by source and category from its toolbar. Picking another channel switches the stream in place; browsing,
// filtering and the guide never interrupt what is playing.
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type PointerEvent as ReactPointerEvent } from "react";
import { useQueryClient } from "@tanstack/react-query";
import {
  ArrowDownUp,
  CalendarClock,
  CircleDot,
  ChevronLeft,
  ChevronRight,
  ChartGantt,
  Clock,
  Heart,
  History,
  Info,
  LayoutList,
  ListChecks,
  Link2,
  ListVideo,
  Play,
  Rows3,
  Tv,
} from "lucide-react";

import type { SortOrder } from "@/bindings/SortOrder";
import { useBrowse } from "@/app/browseStore";
import { useNav } from "@/app/navStore";
import { useActiveLibrary, useCategories, useChannelList, useDebounced, useFavorites, useProviders } from "@/features/library/catalog";
import { useLibrary } from "@/features/library/libraryStore";
import { NoSourceState, SectionEmptyState } from "@/features/library/NoSourceState";
import type { Channel } from "@/features/library/types";
import { playItem, stopPlayback } from "@/features/player/play";
import { isDocked, usePlayerStore } from "@/features/player/playerStore";
import { setZapList } from "@/features/player/zap";
import { recordNow } from "@/features/media/mediaData";
import { plural } from "@/lib/format";
import { cn } from "@/ui/cn";
import { Button, IconButton } from "@/ui/Button";
import { ContextMenu, MenuItem, MenuSeparator, useContextMenu } from "@/ui/Popover";
import { EmptyState } from "@/ui/primitives";
import { SearchField } from "@/ui/SearchField";
import { Select } from "@/ui/Select";
import { SegmentedTabs, type TabItem } from "@/ui/Tabs";
import { ChannelList } from "./ChannelList";
import { DockedPlayer } from "./DockedPlayer";
import { GUIDE_HOURS, GuideView, type GuideHours, type GuideMode, type GuideSelection } from "./GuideView";
import {
  BLOCK,
  DAY,
  dayStart,
  liveKeys,
  useGuideGrid,
  useNowNext,
  useRecentChannels,
  useReorderFavorites,
  useToggleReminder,
  visibleBlocks,
  type GuideProgram,
} from "./liveData";
import { MatchGuideDialog } from "./MatchGuideDialog";
import { DEFAULT_SHARE, playerSize, shareFor, type PageSize } from "./playerSize";
import { ProgramPanel } from "./ProgramPanel";
import { useNow } from "./useNow";

type Tab = "channels" | "guide";

const TABS: TabItem<Tab>[] = [
  { value: "channels", label: "Channels", icon: <LayoutList /> },
  { value: "guide", label: "Guide", icon: <Rows3 /> },
];
const GUIDE_MODES: TabItem<GuideMode>[] = [
  { value: "timeline", label: "Timeline", icon: <ChartGantt /> },
  { value: "nownext", label: "Now & Next", icon: <ListChecks /> },
];
/** Below this toolbar width, the toolbar drops words and keeps icons, so it stays on one line. */
const NARROW = "@max-[1180px]:hidden";
const SORTS = [
  { value: "position", label: "Number" },
  { value: "title", label: "Name" },
] as const;
const FAVORITE_SORTS = [{ value: "custom", label: "My order" }, ...SORTS] as const;

const HOUR_OPTIONS = GUIDE_HOURS.map((h) => ({
  value: String(h) as `${GuideHours}`,
  label: `${h}h`,
}));
const SHARE_KEY = "tunr.live.top.v3";

function stored<T>(key: string, fallback: T, valid: (v: unknown) => v is T): T {
  try {
    const raw = localStorage.getItem(key);
    const v: unknown = raw === null ? null : JSON.parse(raw);
    return valid(v) ? v : fallback;
  } catch {
    return fallback;
  }
}
const remember = (key: string, value: unknown) => {
  try {
    localStorage.setItem(key, JSON.stringify(value));
  } catch {
    /* storage full or unavailable: not worth failing over */
  }
};

const dayLabel = new Intl.DateTimeFormat(undefined, {
  weekday: "long",
  day: "numeric",
  month: "short",
});

/** Starts a channel: imported channels play through the engine; preview ones only mark the row. */
export function usePlayChannel() {
  const setPreviewPlaying = useLibrary((s) => s.setPlaying);
  const qc = useQueryClient();
  return useCallback(
    (c: Channel, variant?: number) => {
      if (!c.ref) {
        setPreviewPlaying(c.id);
        return;
      }
      // Clicking the channel that is already on never restarts it.
      const np = usePlayerStore.getState().nowPlaying;
      if (np && np.status !== "error" && np.item.kind === "channel" && np.item.id === c.ref.channelId && np.variant === variant) return;
      void playItem({ kind: "channel", id: c.ref.channelId }, c.name, true, variant).then(() => qc.invalidateQueries({ queryKey: liveKeys.recent }));
    },
    [setPreviewPlaying, qc],
  );
}

/** Id of the channel row that is playing (imported or preview). A failed stream is not "playing". */
export function usePlayingChannelId(): string | null {
  const previewId = useLibrary((s) => s.playingChannelId);
  const item = usePlayerStore((s) => s.nowPlaying?.item);
  const failed = usePlayerStore((s) => s.nowPlaying?.status === "error" || s.issue?.status === "failed");
  if (item?.kind !== "channel") return previewId;
  return failed ? null : `c${item.id}`;
}

/** The page hosts the inline player; leaving it, a channel playing there goes on in the corner. */
function useDockHost() {
  useEffect(() => {
    usePlayerStore.getState().setDockHost(true);
    return () => {
      const s = usePlayerStore.getState();
      if (isDocked(s)) {
        if (s.nowPlaying?.status === "error" || s.issue?.status === "failed") stopPlayback();
        else s.setMini(true);
      }
      s.setDockHost(false);
    };
  }, []);
}

export function LiveTvPage() {
  const { mode } = useActiveLibrary();
  useDockHost();
  const fav = useFavorites();
  const playingChannelId = usePlayingChannelId();
  const startChannel = usePlayChannel();
  const { focus, clearFocus } = useNav();
  const now = useNow();
  const providers = useProviders().data;

  // Picked in the category panel beside the page.
  const scope = useBrowse((s) => s.liveScope);
  const setScope = useBrowse((s) => s.setLiveScope);
  const playlistId = useBrowse((s) => s.livePlaylist);
  const setPlaylistId = useBrowse((s) => s.setLivePlaylist);
  const [tab, setTabState] = useState<Tab>(() => stored("tunr.live.tab", "guide", (v): v is Tab => v === "guide" || v === "channels"));
  const setTab = (t: Tab) => {
    setTabState(t);
    remember("tunr.live.tab", t);
  };
  const [hours, setHoursState] = useState<GuideHours>(() =>
    stored("tunr.live.hours", 4, (v): v is GuideHours => (GUIDE_HOURS as readonly unknown[]).includes(v)),
  );
  const setHours = (h: GuideHours) => {
    setHoursState(h);
    remember("tunr.live.hours", h);
  };
  // The page element (a state, so measuring starts whenever it mounts: the
  // page first renders a loading or empty state without it).
  const [pageEl, setPageEl] = useState<HTMLDivElement | null>(null);
  const page = useRef<HTMLDivElement | null>(null);
  page.current = pageEl;
  const [pageSize, setPageSize] = useState<PageSize>({ width: 0, height: 0 });
  const [share, setShare] = useState<number>(() => stored(SHARE_KEY, DEFAULT_SHARE, (v): v is number => typeof v === "number" && v > 0 && v < 1));
  const player = playerSize(share, pageSize);
  const resizeTo = useCallback((h: number) => {
    const el = page.current;
    if (!el) return;
    const next = shareFor(h, { width: el.clientWidth, height: el.clientHeight });
    setShare(next);
    remember(SHARE_KEY, next);
  }, []);
  const startResize = (e: ReactPointerEvent<HTMLDivElement>) => {
    e.preventDefault();
    const startY = e.clientY;
    const startH = player.height;
    const el = e.currentTarget;
    el.setPointerCapture(e.pointerId);
    const move = (ev: PointerEvent) => resizeTo(startH + ev.clientY - startY);
    const up = () => {
      el.removeEventListener("pointermove", move);
      el.removeEventListener("pointerup", up);
      el.removeEventListener("pointercancel", up);
    };
    el.addEventListener("pointermove", move);
    el.addEventListener("pointerup", up);
    el.addEventListener("pointercancel", up);
  };
  // Measured before the first paint, then followed as the window is resized.
  useLayoutEffect(() => {
    const el = pageEl;
    if (!el) return;
    const fit = () =>
      setPageSize((p) => (p.width === el.clientWidth && p.height === el.clientHeight ? p : { width: el.clientWidth, height: el.clientHeight }));
    fit();
    const ro = new ResizeObserver(fit);
    ro.observe(el);
    return () => ro.disconnect();
  }, [pageEl]);
  const [guideMode, setGuideMode] = useState<GuideMode>("timeline");
  const [day, setDay] = useState(() => dayStart(Date.now()));
  const [jump, setJump] = useState(0);
  const [query, setQuery] = useState("");
  const search = useDebounced(query, 120);
  const [sort, setSort] = useState<SortOrder>("position");
  const [favSort, setFavSort] = useState<SortOrder>("custom");
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [selection, setSelection] = useState<(GuideSelection & { program: GuideProgram }) | null>(null);
  const [pendingChannel, setPendingChannel] = useState<number | null>(null);
  // Guide data is fetched by blocks of rows: the page re-renders when the
  // visible blocks change, not on every row scrolled past.
  const [blockRange, setBlockRange] = useState<[number, number]>([0, 0]);
  const [matching, setMatching] = useState<Channel | null>(null);
  const menu = useContextMenu();
  const [menuChannel, setMenuChannel] = useState<Channel | null>(null);
  const toggleReminder = useToggleReminder();
  const reorder = useReorderFavorites();

  const playlists = useMemo(
    () =>
      (providers ?? [])
        .filter((p) => p.enabled)
        .flatMap((p) =>
          p.playlists.map((pl) => ({
            id: pl.id,
            name: p.playlists.length > 1 ? `${p.name} · ${pl.name}` : p.name,
          })),
        ),
    [providers],
  );
  const { categories } = useCategories("live", playlistId);
  const favorites = scope.kind === "favorites";
  const activeSort = favorites ? favSort : sort;
  const list = useChannelList(
    {
      category: scope.kind === "category" ? scope.name : favorites ? "favorites" : "all",
      search,
      sort: activeSort,
      playlistId,
    },
    fav.isFavorite,
  );
  const recent = useRecentChannels(scope.kind === "recent");

  // Previous and next in the player follow the list the channel is picked from.
  const scopeCategory = scope.kind === "category" ? scope.name : null;
  const playChannel = useCallback(
    (c: Channel, variant?: number) => {
      const searched = search.trim();
      setZapList(
        scope.kind === "recent"
          ? null
          : { playlistId, category: scopeCategory, sort: activeSort, search: searched === "" ? null : searched, favoritesOnly: favorites },
      );
      startChannel(c, variant);
    },
    [startChannel, scope.kind, scopeCategory, playlistId, activeSort, search, favorites],
  );

  // Favourites moved by the user show in their new order until the list reloads.
  const [localOrder, setLocalOrder] = useState<string[] | null>(null);
  useEffect(() => setLocalOrder(null), [list.items]);
  const channels = useMemo(() => {
    if (scope.kind === "recent") {
      const q = search.trim().toLowerCase();
      return q ? recent.items.filter((c) => c.name.toLowerCase().includes(q) || String(c.number).startsWith(q)) : recent.items;
    }
    if (!localOrder) return list.items;
    const byId = new Map(list.items.map((c) => [c.id, c]));
    return localOrder.map((id) => byId.get(id)).filter((c): c is Channel => !!c);
  }, [scope.kind, search, recent.items, list.items, localOrder]);
  const canReorder = favorites && favSort === "custom" && search.trim() === "" && !list.hasMore && mode === "db";
  const move = useCallback(
    (from: number, to: number) => {
      const ids = channels.map((c) => c.id);
      const [moved] = ids.splice(from, 1);
      if (!moved) return;
      ids.splice(to, 0, moved);
      setLocalOrder(ids);
      reorder.mutate(ids.map((id) => Number(id.slice(1))));
    },
    [channels, reorder],
  );

  const blocks = useMemo(() => visibleBlocks(blockRange[0] * BLOCK, blockRange[1] * BLOCK), [blockRange]);
  const onRange = useCallback((first: number, last: number) => {
    const b0 = Math.floor(Math.max(0, first - 4) / BLOCK);
    const b1 = Math.floor(Math.max(0, last + 4) / BLOCK);
    setBlockRange((r) => (r[0] === b0 && r[1] === b1 ? r : [b0, b1]));
  }, []);
  const nowNext = useNowNext(channels, blocks, now);
  const programsOf = useGuideGrid(channels, tab === "guide" && guideMode === "timeline" ? blocks : [], day, now);

  // Reveal a channel picked in global search.
  useEffect(() => {
    if (focus?.kind !== "channel") return;
    setScope({ kind: "all" });
    setPlaylistId(null);
    if (focus.title) {
      setQuery(focus.title);
      setPendingChannel(Number(focus.id.slice(1)));
    } else {
      setQuery("");
      setSelectedId(focus.id);
    }
    clearFocus();
  }, [focus, clearFocus]);
  useEffect(() => {
    if (pendingChannel === null) return;
    const hit = channels.find((c) => c.ref?.channelId === pendingChannel);
    if (hit) {
      setSelectedId(hit.id);
      setPendingChannel(null);
    }
  }, [pendingChannel, channels]);

  // Switching channel in the player moves the selection with it.
  const wasPlaying = useRef(playingChannelId);
  useEffect(() => {
    if (playingChannelId === wasPlaying.current || !playingChannelId) return;
    wasPlaying.current = playingChannelId;
    setSelectedId(playingChannelId);
    setSelection((now) => (now && now.channelId !== playingChannelId ? null : now));
  }, [playingChannelId]);

  const selected = channels.find((c) => c.id === (selection?.channelId ?? selectedId)) ?? channels[0] ?? null;
  // The selected channel's programmes today, for "Coming up today".
  const selectedRow = useMemo(() => (selected ? [selected] : []), [selected]);
  const upcomingOf = useGuideGrid(selectedRow, selected ? [0] : [], dayStart(now), now);
  const upcoming = useMemo(() => {
    if (!selected) return [];
    const end = dayStart(now) + DAY + 3 * 3_600_000;
    return upcomingOf(selected)
      .filter((p) => p.start > now && p.start < end)
      .slice(0, 8);
  }, [selected, upcomingOf, now]);
  const selectChannel = useCallback((c: Channel) => {
    setSelectedId(c.id);
    setSelection(null);
  }, []);
  const selectProgram = useCallback((c: Channel, p: GuideProgram | null) => {
    setSelectedId(c.id);
    setSelection(p ? { channelId: c.id, start: p.start, program: p } : null);
  }, []);
  const activate = useCallback(
    (c: Channel, p: GuideProgram | null) => {
      if (!p || p.start <= Date.now()) playChannel(c);
      else selectProgram(c, p);
    },
    [playChannel, selectProgram],
  );
  const remind = useCallback(
    (c: Channel, p: GuideProgram) => {
      if (c.ref && p.id !== undefined) toggleReminder.mutate({ channelId: c.ref.channelId, programId: p.id });
    },
    [toggleReminder],
  );
  const openMenu = useCallback(
    (c: Channel, e: { preventDefault: () => void; clientX: number; clientY: number }) => {
      setMenuChannel(c);
      setSelectedId(c.id);
      menu.onContextMenu(e);
    },
    [menu],
  );
  // The selected programme follows refreshes (reminder flags, corrected times).
  const selectedProgram = useMemo(() => {
    if (!selection || !selected || selection.channelId !== selected.id) return null;
    const fresh = [...programsOf(selected), nowNext(selected).now, nowNext(selected).next].find((p) => p && p.start === selection.start);
    return fresh ?? selection.program;
  }, [selection, selected, programsOf, nowNext]);

  if (mode === "empty") {
    return (
      <div className="panel grid flex-1 place-items-center rounded-xl">
        <NoSourceState icon={<Tv />} title="No channels yet">
          Live channels, categories and guide data appear here after you add an M3U playlist or Xtream Codes account you are authorised to use.
        </NoSourceState>
      </div>
    );
  }
  if (mode === "db" && !list.loading && list.items.length === 0 && scope.kind === "all" && !playlistId && search.trim() === "") {
    return (
      <div className="panel grid flex-1 place-items-center rounded-xl">
        <SectionEmptyState icon={<Tv />} kind="channels" />
      </div>
    );
  }

  const loading = scope.kind === "recent" ? recent.loading : list.loading;
  const countLabel =
    scope.kind === "recent"
      ? plural(channels.length, "channel")
      : list.total !== null
        ? plural(list.total, "channel")
        : `${channels.length.toLocaleString()}${list.hasMore ? "+" : ""} channels`;
  const today = dayStart(now);
  // A week back (catch-up replays past programmes the guide keeps) and a week ahead.
  const days = Array.from({ length: 15 }, (_, i) => dayStart(today + (i - 7) * DAY + 2 * 3_600_000));
  const dayName = (d: number) =>
    d === today ? "Today" : d === dayStart(today - 1) ? "Yesterday" : d === dayStart(today + DAY + 3_600_000) ? "Tomorrow" : dayLabel.format(d);
  const stepDay = (dir: -1 | 1) => {
    const i = days.indexOf(day);
    const next = days[Math.min(days.length - 1, Math.max(0, i + dir))];
    if (next !== undefined) setDay(next);
  };

  const groupLabel =
    scope.kind === "all"
      ? "All channels"
      : scope.kind === "favorites"
        ? "Favorites"
        : scope.kind === "recent"
          ? "Recently watched"
          : (categories.find((c) => c.id === scope.name)?.name ?? scope.name);
  const sourceLabel = playlistId ? playlists.find((p) => p.id === playlistId)?.name : null;

  return (
    <div ref={setPageEl} className="flex min-h-0 flex-1 flex-col">
      {/* Inline player and programme */}
      <div className="flex shrink-0 gap-3" style={{ height: player.height }}>
        <DockedPlayer logo={selected?.logoUrl} className="h-full shrink-0" style={{ width: player.width }} />
        <div className={cn("panel flex min-w-0 flex-1 rounded-xl", pageSize.width < 720 ? "p-2.5" : "p-4")}>
          {selected ? (
            <ProgramPanel
              channel={selected}
              program={selectedProgram}
              guide={nowNext(selected)}
              upcoming={upcoming}
              now={now}
              playing={selected.id === playingChannelId}
              favorite={fav.isFavorite(selected)}
              onPlay={(variant) => playChannel(selected, variant)}
              onSelectProgram={(p) => selectProgram(selected, p)}
              onToggleFavorite={() => fav.toggle(selected)}
              onToggleReminder={(p) => remind(selected, p)}
              onMatchGuide={() => setMatching(selected)}
            />
          ) : (
            <div className="flex-1 text-sm text-ink-4">{loading ? "Loading channels…" : "No channel selected"}</div>
          )}
        </div>
      </div>

      {/* Drag to share the height between the player and the guide. */}
      <div
        role="separator"
        aria-orientation="horizontal"
        aria-label="Resize player and guide"
        aria-valuenow={player.height}
        tabIndex={0}
        onPointerDown={startResize}
        onKeyDown={(e) => {
          if (e.key === "ArrowUp" || e.key === "ArrowDown") {
            e.preventDefault();
            resizeTo(player.height + (e.key === "ArrowUp" ? -24 : 24));
          }
        }}
        onDoubleClick={() => {
          setShare(DEFAULT_SHARE);
          remember(SHARE_KEY, null);
        }}
        className="group focus-ring flex h-3 shrink-0 cursor-row-resize items-center justify-center rounded-sm"
      >
        <span className="h-1 w-14 rounded-full bg-line-2 transition-colors group-hover:bg-gold/70 group-active:bg-gold" />
      </div>

      {/* Guide or channel list */}
      <div className="panel flex min-h-0 flex-1 flex-col overflow-hidden rounded-xl">
        <div className="@container flex shrink-0 flex-wrap items-center gap-2 border-b border-line px-3 py-2">
          <span
            className="inline-flex max-w-[220px] min-w-0 items-center gap-1.5 px-1 text-xs font-semibold text-ink"
            title={sourceLabel ? `${groupLabel} · ${sourceLabel}` : groupLabel}
          >
            <Tv size={13} className="shrink-0 text-gold" />
            <span className="truncate">{sourceLabel ? `${groupLabel} · ${sourceLabel}` : groupLabel}</span>
          </span>
          <SearchField
            size="sm"
            value={query}
            onValueChange={setQuery}
            placeholder="Filter channels"
            aria-label="Filter channels"
            className="w-40 min-w-28 shrink"
          />
          {scope.kind !== "recent" &&
            (favorites ? (
              <Select
                label="Sort"
                labelClassName={NARROW}
                icon={<ArrowDownUp />}
                value={favSort}
                options={FAVORITE_SORTS}
                onChange={setFavSort}
                menuLabel="Sort favorites by"
              />
            ) : (
              <Select
                label="Sort"
                labelClassName={NARROW}
                icon={<ArrowDownUp />}
                value={sort}
                options={SORTS}
                onChange={setSort}
                menuLabel="Sort channels by"
              />
            ))}
          <span className="text-2xs text-ink-4 max-[1800px]:hidden">{countLabel}</span>
          <div className="mx-1 h-5 w-px bg-line" />
          <SegmentedTabs size="sm" label="Live TV view" items={TABS} value={tab} onChange={setTab} labelClassName={NARROW} />
          {tab === "guide" && (
            <SegmentedTabs size="sm" label="Guide layout" items={GUIDE_MODES} value={guideMode} onChange={setGuideMode} labelClassName={NARROW} />
          )}
          {tab === "guide" && guideMode === "timeline" && (
            <div className="ml-auto flex items-center gap-1">
              <Select
                label="Hours"
                labelClassName={NARROW}
                value={String(hours) as `${GuideHours}`}
                options={HOUR_OPTIONS}
                onChange={(v) => setHours(Number(v) as GuideHours)}
                menuLabel="Hours shown"
              />
              <IconButton size="sm" label="Previous day" onClick={() => stepDay(-1)} disabled={day === days[0]}>
                <ChevronLeft size={15} />
              </IconButton>
              <Select
                label="Day"
                labelClassName={NARROW}
                icon={<CalendarClock />}
                value={String(day)}
                options={days.map((d) => ({
                  value: String(d),
                  label: dayName(d),
                }))}
                onChange={(v) => setDay(Number(v))}
                menuLabel="Guide day"
              />
              <IconButton size="sm" label="Next day" onClick={() => stepDay(1)} disabled={day === days[days.length - 1]}>
                <ChevronRight size={15} />
              </IconButton>
              <Button
                size="sm"
                icon={<Clock size={13} />}
                onClick={() => {
                  setDay(today);
                  setJump((j) => j + 1);
                }}
              >
                Now
              </Button>
            </div>
          )}
        </div>
        {favorites && favSort === "custom" && tab === "channels" && channels.length > 1 && (
          <div className="shrink-0 border-b border-line px-4 py-1.5 text-2xs text-ink-4">
            {canReorder ? "Drag channels, or use Alt + ↑ ↓, to set their order." : "Clear the filter to change the order."}
          </div>
        )}

        {channels.length === 0 ? (
          loading ? (
            <div className="grid flex-1 place-items-center text-sm text-ink-4">Loading channels…</div>
          ) : (
            <EmptyState
              compact
              icon={<ListVideo />}
              title={scope.kind === "recent" ? "Nothing watched yet" : favorites ? "No favorite channels" : "No channels match"}
            >
              {scope.kind === "recent"
                ? "Channels you watch appear here."
                : favorites
                  ? "Add channels with the heart, or press F on a selected channel."
                  : "Try another category or clear the filter."}
            </EmptyState>
          )
        ) : tab === "channels" ? (
          <ChannelList
            channels={channels}
            now={now}
            selectedId={selected?.id ?? null}
            playingId={playingChannelId}
            isFavorite={fav.isFavorite}
            nowNext={nowNext}
            onSelect={selectChannel}
            onPlay={playChannel}
            onToggleFavorite={fav.toggle}
            onEndReached={list.loadMore}
            onRangeChange={onRange}
            onContextMenu={openMenu}
            onMove={canReorder ? move : undefined}
          />
        ) : (
          <GuideView
            mode={guideMode}
            channels={channels}
            day={day}
            now={now}
            hours={hours}
            programsOf={programsOf}
            nowNext={nowNext}
            selection={selection ?? (selected ? { channelId: selected.id, start: -1 } : null)}
            playingId={playingChannelId}
            isFavorite={fav.isFavorite}
            onToggleFavorite={fav.toggle}
            onSelect={selectProgram}
            onActivate={activate}
            onToggleReminder={remind}
            onContextMenu={openMenu}
            onEndReached={list.loadMore}
            onRangeChange={onRange}
            jumpToNow={jump}
          />
        )}
      </div>

      <ContextMenu at={menu.at} onClose={menu.close} label="Channel actions">
        {menuChannel && (
          <>
            <MenuItem
              icon={<Play />}
              hint="Enter"
              onSelect={() => {
                playChannel(menuChannel);
                menu.close();
              }}
            >
              Watch
            </MenuItem>
            <MenuItem
              icon={<Heart />}
              hint="F"
              onSelect={() => {
                fav.toggle(menuChannel);
                menu.close();
              }}
            >
              {fav.isFavorite(menuChannel) ? "Remove from favorites" : "Add to favorites"}
            </MenuItem>
            {menuChannel.ref && (
              <MenuItem
                icon={<Link2 />}
                onSelect={() => {
                  setMatching(menuChannel);
                  menu.close();
                }}
              >
                Match guide…
              </MenuItem>
            )}
            <MenuSeparator />
            {menuChannel.catchup ? (
              <MenuItem
                icon={<History />}
                onSelect={() => {
                  selectChannel(menuChannel);
                  menu.close();
                }}
              >
                Catch-up: pick a past programme…
              </MenuItem>
            ) : (
              <MenuItem icon={<History />} disabled>
                No catch-up on this channel
              </MenuItem>
            )}
            <MenuItem
              icon={<CircleDot />}
              disabled={!menuChannel.ref}
              onSelect={() => {
                const ref = menuChannel.ref;
                menu.close();
                if (ref) void recordNow(ref.channelId, menuChannel.name);
              }}
            >
              Record now
            </MenuItem>
            <MenuItem
              icon={<Info />}
              onSelect={() => {
                selectChannel(menuChannel);
                menu.close();
              }}
            >
              Channel details
            </MenuItem>
          </>
        )}
      </ContextMenu>
      <MatchGuideDialog channel={matching} mapped={!!matching?.ref && matchingMapped(matching)} onClose={() => setMatching(null)} />
    </div>
  );
}

/** Whether the channel's guide id was chosen by hand (shown as a "reset" option). */
function matchingMapped(c: Channel): boolean {
  return c.ref?.epgMapped ?? false;
}
