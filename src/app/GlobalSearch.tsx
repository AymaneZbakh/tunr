import { useCallback, useEffect, useMemo, useRef, useState, type KeyboardEvent, type ReactNode } from "react";
import { CalendarClock, Clapperboard, Clock, Film, ListVideo, SearchX, Tv, X } from "lucide-react";

import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import type { SearchGroup } from "@/bindings/SearchGroup";
import type { SearchResults as DbResults } from "@/bindings/SearchResults";
import { isImporting, useActiveLibrary, useDebounced, useImportProgress, useProviders } from "@/features/library/catalog";
import { useLibrary } from "@/features/library/libraryStore";
import { searchLibrary, type SearchResults } from "@/features/library/search";
import { formatClock } from "@/lib/format";
import { call } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { useHotkey } from "@/lib/hooks";
import { smoothScroller, useSmoothWheel } from "@/lib/smoothScroll";
import { HoverSlide } from "@/ui/HoverSlide";
import { cn } from "@/ui/cn";
import { ChannelLogo } from "@/ui/media";
import { Popover } from "@/ui/Popover";
import { SearchField } from "@/ui/SearchField";
import { useNav, type Focus } from "./navStore";

interface Hit {
  key: string;
  focus: NonNullable<Focus>;
  title: string;
  meta: string;
  icon: ReactNode;
}

interface Group {
  id: SearchGroup;
  label: string;
  hits: Hit[];
}

const GROUPS: { id: SearchGroup; label: string; icon: ReactNode }[] = [
  { id: "channels", label: "Channels", icon: <Tv size={12} /> },
  { id: "movies", label: "Movies", icon: <Film size={12} /> },
  { id: "series", label: "Series", icon: <Clapperboard size={12} /> },
  { id: "episodes", label: "Episodes", icon: <ListVideo size={12} /> },
  { id: "programs", label: "On TV", icon: <CalendarClock size={12} /> },
];
const GROUP_ICON = Object.fromEntries(GROUPS.map((g) => [g.id, g.icon])) as Record<SearchGroup, ReactNode>;

const recentKey = ["search-recent"] as const;

/** "Now", "20:30", "Tomorrow 20:30" or "Fri 20:30". */
export function airTime(startMs: number, endMs: number, nowMs = Date.now()): string {
  if (startMs <= nowMs && endMs > nowMs) return "Now";
  const day = (t: number) => new Date(t).setHours(0, 0, 0, 0);
  const days = Math.round((day(startMs) - day(nowMs)) / 86_400_000);
  const clock = formatClock(startMs);
  if (days <= 0) return clock;
  if (days === 1) return `Tomorrow ${clock}`;
  return `${new Date(startMs).toLocaleDateString(undefined, { weekday: "short" })} ${clock}`;
}

/** Turns the database's grouped results into the rows the panel lists. */
export function dbGroups(r: DbResults, nowMs = Date.now()): Group[] {
  const all: Group[] = [
    {
      id: "channels",
      label: "Channels",
      hits: r.channels.map((c) => ({
        key: `c${c.channelId}`,
        focus: { kind: "channel", id: `c${c.channelId}`, title: c.name },
        title: c.name,
        meta: c.category ?? "",
        icon: <ChannelLogo name={c.name} url={c.logo ?? undefined} size={28} />,
      })),
    },
    ...(["movies", "series"] as const).map((id) => ({
      id,
      label: id === "movies" ? "Movies" : "Series",
      hits: r[id].map((i) => ({
        key: `${id}${i.id}`,
        focus: { kind: i.kind, id: `${i.kind === "movie" ? "m" : "s"}${i.id}`, title: i.title },
        title: i.title,
        meta: i.year ? String(i.year) : "",
        icon: id === "movies" ? <Film size={15} /> : <Clapperboard size={15} />,
      })),
    })),
    {
      id: "episodes",
      label: "Episodes",
      hits: r.episodes.map((e) => ({
        key: `e${e.episodeId}`,
        focus: { kind: "series", id: `s${e.seriesId}`, title: e.seriesTitle },
        title: e.title,
        meta: `${e.seriesTitle} · S${e.season} E${e.number}`,
        icon: <ListVideo size={15} />,
      })),
    },
    {
      id: "programs",
      label: "On TV",
      hits: r.programs.map((p) => ({
        key: `p${p.programId}`,
        focus: { kind: "channel", id: `c${p.channelId}`, title: p.channelName },
        title: p.title,
        meta: `${p.channelName} · ${airTime(p.startMs, p.endMs, nowMs)}`,
        icon: <ChannelLogo name={p.channelName} url={p.channelLogo ?? undefined} size={28} />,
      })),
    },
  ];
  return all.filter((g) => g.hits.length > 0);
}

/** A filter chip inside the panel; keeps the focus in the search field. */
function Chip({ on, onPick, children }: { on: boolean; onPick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      tabIndex={-1}
      aria-pressed={on}
      onMouseDown={(e) => e.preventDefault()}
      onClick={onPick}
      className={cn(
        "pressable inline-flex h-6 shrink-0 items-center gap-1 rounded-full border px-2.5 text-2xs font-medium whitespace-nowrap",
        on ? "border-gold-line bg-gold-soft text-gold" : "border-line text-ink-3 hover:border-line-2 hover:text-ink",
      )}
    >
      {children}
    </button>
  );
}

export function GlobalSearch() {
  const { library } = useLibrary();
  const { mode } = useActiveLibrary();
  const reveal = useNav((s) => s.reveal);
  const qc = useQueryClient();
  const input = useRef<HTMLInputElement>(null);
  const [wrap, setWrap] = useState<HTMLDivElement | null>(null);
  const [query, setQuery] = useState("");
  const [open, setOpen] = useState(false);
  const [active, setActive] = useState(0);
  const [group, setGroup] = useState<SearchGroup | null>(null);
  const [source, setSource] = useState<string | null>(null);
  const [resultsEl, setResultsEl] = useState<HTMLDivElement | null>(null);
  useSmoothWheel(resultsEl, "y");
  const importing = useImportProgress((s) => Object.values(s.byPlaylist).some(isImporting));
  const isDb = mode === "db";

  // Keep the keyboard-selected result in view (eased).
  useEffect(() => {
    const option = resultsEl?.querySelector<HTMLElement>('[role="option"][aria-selected="true"]');
    if (!resultsEl || !option) return;
    const top = option.offsetTop;
    const bottom = top + option.offsetHeight;
    const view = smoothScroller(resultsEl);
    if (top < view.targetY + 8) view.to(0, top - 32);
    else if (bottom > view.targetY + resultsEl.clientHeight - 8) view.to(0, bottom - resultsEl.clientHeight + 8);
  }, [active, resultsEl]);

  useHotkey(
    "k",
    useCallback(() => {
      input.current?.focus();
      input.current?.select();
      setOpen(true);
    }, []),
  );

  // Sources the user can narrow to (only worth offering with more than one).
  const providers = useProviders();
  const sources = useMemo(() => {
    const list = (providers.data ?? []).filter((p) => p.enabled);
    return list.flatMap((p) => p.playlists.map((pl) => ({ id: pl.id, name: p.playlists.length > 1 ? `${p.name} · ${pl.name}` : p.name })));
  }, [providers.data]);
  const sourceId = sources.some((s) => s.id === source) ? source : null;

  const text = useDebounced(query.trim(), 150);
  // Imported content: SQLite FTS5 (accent-insensitive) over what the enabled sources offer.
  const db = useQuery({
    queryKey: [...queryKeys.catalog, "search", text, group ?? "all", sourceId ?? "all"],
    enabled: isDb && text !== "",
    queryFn: () => call("search_all", { request: { text, groups: group ? [group] : [], playlistId: sourceId, limit: group ? 20 : 6 } }),
    placeholderData: (prev) => prev,
    staleTime: 30_000,
  });
  const recent = useQuery({ queryKey: recentKey, enabled: isDb && open, queryFn: () => call("search_recent"), staleTime: 60_000 });
  const forget = useMutation({
    mutationFn: (t: string | null) => call("search_forget", { text: t }),
    onSettled: () => void qc.invalidateQueries({ queryKey: recentKey }),
  });

  const results: SearchResults = useMemo(() => searchLibrary(library, isDb ? "" : query), [library, query, isDb]);
  const groups: Group[] = useMemo(() => {
    if (isDb) return text === "" || !db.data ? [] : dbGroups(db.data);
    const g: Group[] = [
      {
        id: "channels",
        label: "Channels",
        hits: results.channels.map((c) => ({
          key: c.id,
          focus: { kind: "channel", id: c.id },
          title: c.name,
          meta: `Ch ${c.number}`,
          icon: <ChannelLogo name={c.name} size={28} />,
        })),
      },
      {
        id: "movies",
        label: "Movies",
        hits: results.movies.map((m) => ({
          key: m.id,
          focus: { kind: "movie", id: m.id },
          title: m.title,
          meta: [m.year, m.genres[0]].filter(Boolean).join(" · "),
          icon: <Film size={15} />,
        })),
      },
      {
        id: "series",
        label: "Series",
        hits: results.series.map((s) => ({
          key: s.id,
          focus: { kind: "series", id: s.id },
          title: s.title,
          meta: `${s.seasons.length} season${s.seasons.length === 1 ? "" : "s"}`,
          icon: <Clapperboard size={15} />,
        })),
      },
    ];
    return g.filter((x) => x.hits.length > 0);
  }, [results, isDb, db.data, text]);

  const typing = query.trim() !== "";
  const recents = isDb && !typing ? (recent.data ?? []) : [];
  const flat = groups.flatMap((g) => g.hits);
  const count = typing ? flat.length : recents.length;

  const choose = (hit: Hit | undefined) => {
    if (!hit) return;
    if (isDb && text) {
      void call("search_remember", { text })
        .then(() => qc.invalidateQueries({ queryKey: recentKey }))
        .catch(() => undefined);
    }
    reveal(hit.focus);
    setOpen(false);
    setQuery("");
    input.current?.blur();
  };
  const pickRecent = (t: string) => {
    setQuery(t);
    setActive(0);
  };

  const pickGroup = (g: SearchGroup | null) => {
    setGroup(g);
    setActive(0);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "ArrowDown") {
      e.preventDefault();
      setOpen(true);
      setActive((i) => Math.min(count - 1, i + 1));
    } else if (e.key === "ArrowUp") {
      e.preventDefault();
      setActive((i) => Math.max(0, i - 1));
    } else if (e.key === "Enter") {
      if (typing) choose(flat[active]);
      else if (recents[active]) pickRecent(recents[active]);
    } else if (e.key === "Delete" && !typing && recents[active]) {
      e.preventDefault();
      forget.mutate(recents[active]);
    } else if (e.altKey && isDb && /^[0-5]$/.test(e.key)) {
      // Alt+0 all groups, Alt+1…5 one group.
      e.preventDefault();
      const n = Number(e.key);
      pickGroup(n === 0 ? null : (GROUPS[n - 1]?.id ?? null));
    } else if (e.key === "Escape") {
      if (typing) {
        e.preventDefault();
        setQuery("");
      } else {
        setOpen(false);
        input.current?.blur();
      }
    }
  };

  const showPanel = open && (typing || recents.length > 0);
  const loading = isDb && typing && (db.isPending || text !== query.trim());
  let index = -1;

  return (
    <div ref={setWrap} className="w-full max-w-[460px]">
      <SearchField
        ref={input}
        value={query}
        onValueChange={(v) => {
          setQuery(v);
          setActive(0);
          setOpen(true);
        }}
        onFocus={() => setOpen(true)}
        onKeyDown={onKeyDown}
        shortcut="Ctrl K"
        placeholder={isDb ? "Search channels, movies, series and the guide" : "Search channels, movies and series"}
        aria-label="Search library"
        aria-expanded={showPanel}
        aria-controls="global-search-results"
        role="combobox"
        aria-autocomplete="list"
      />
      <Popover
        anchor={wrap}
        open={showPanel}
        onClose={() => setOpen(false)}
        width={wrap?.offsetWidth ?? 460}
        role="listbox"
        label="Search results"
      >
        {isDb && typing && (
          <div className="flex flex-col gap-1.5 border-b border-line px-1.5 pt-1 pb-2">
            <div className="flex flex-wrap gap-1" role="group" aria-label="Result type">
              <Chip on={group === null} onPick={() => pickGroup(null)}>
                All
              </Chip>
              {GROUPS.map((g) => (
                <Chip key={g.id} on={group === g.id} onPick={() => pickGroup(group === g.id ? null : g.id)}>
                  {g.icon}
                  {g.label}
                </Chip>
              ))}
            </div>
            {sources.length > 1 && (
              <div className="flex flex-wrap gap-1" role="group" aria-label="Source">
                <Chip on={sourceId === null} onPick={() => setSource(null)}>
                  All sources
                </Chip>
                {sources.map((s) => (
                  <Chip key={s.id} on={sourceId === s.id} onPick={() => (setSource(s.id), setActive(0))}>
                    {s.name}
                  </Chip>
                ))}
              </div>
            )}
          </div>
        )}
        <div ref={setResultsEl} id="global-search-results" className="relative max-h-[420px] overflow-y-auto">
          <HoverSlide
            mode="active"
            activeSelector='[role="option"][aria-selected="true"]'
            activeKey={`${active}|${query}|${group}|${sourceId}`}
            className="rounded-sm bg-[rgb(var(--rgb-ink)/0.075)]"
          />
          {!typing ? (
            <div>
              <div className="flex items-center justify-between px-2.5 pt-2 pb-1 text-2xs font-semibold text-ink-4">
                <span>Recent searches</span>
                <button
                  type="button"
                  tabIndex={-1}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => forget.mutate(null)}
                  className="rounded-sm px-1 font-medium text-ink-3 hover:text-ink"
                >
                  Clear
                </button>
              </div>
              {recents.map((t, i) => (
                <div
                  key={t}
                  role="option"
                  aria-selected={i === active}
                  onMouseMove={() => setActive(i)}
                  onMouseDown={(e) => e.preventDefault()}
                  onClick={() => pickRecent(t)}
                  className={cn("group relative flex h-9 cursor-default items-center gap-3 rounded-sm px-2.5", i === active && "text-ink")}
                >
                  <Clock size={14} className="text-ink-4" aria-hidden />
                  <span className="min-w-0 flex-1 truncate text-sm">{t}</span>
                  <button
                    type="button"
                    tabIndex={-1}
                    aria-label={`Remove “${t}” from recent searches`}
                    onMouseDown={(e) => e.preventDefault()}
                    onClick={(e) => {
                      e.stopPropagation();
                      forget.mutate(t);
                    }}
                    className="grid size-6 place-items-center rounded-sm text-ink-4 opacity-0 group-hover:opacity-100 hover:text-ink aria-selected:opacity-100"
                  >
                    <X size={13} />
                  </button>
                </div>
              ))}
            </div>
          ) : flat.length === 0 ? (
            <div className="flex items-center gap-3 px-3 py-4 text-sm text-ink-3">
              <SearchX size={18} className="text-ink-4" />
              {loading
                ? "Searching…"
                : db.isError
                  ? "Search failed. Try again, or rebuild the search index in Settings › Storage."
                  : mode === "empty"
                    ? "Nothing to search yet. Content becomes searchable once a source is added."
                    : `No matches for “${query.trim()}”.${importing ? " A source is still importing; new titles become searchable when it finishes." : ""}`}
            </div>
          ) : (
            groups.map((g) => (
              <div key={g.id} className="mb-1 last:mb-0">
                <div className="flex items-center gap-2 px-2.5 pt-2 pb-1 text-2xs font-semibold text-ink-4">
                  {GROUP_ICON[g.id]}
                  {g.label}
                </div>
                {g.hits.map((hit) => {
                  index++;
                  const i = index;
                  return (
                    <div
                      key={hit.key}
                      role="option"
                      aria-selected={i === active}
                      onMouseMove={() => setActive(i)}
                      onMouseDown={(e) => e.preventDefault()}
                      onClick={() => choose(hit)}
                      className={cn(
                        "relative flex h-10 cursor-default items-center gap-3 rounded-sm px-2.5 transition-colors",
                        i === active ? "text-ink" : "",
                      )}
                    >
                      <span className="grid w-7 shrink-0 place-items-center text-ink-3">{hit.icon}</span>
                      <span className="min-w-0 flex-1 truncate text-sm text-ink">{hit.title}</span>
                      <span className="max-w-[45%] shrink-0 truncate text-xs text-ink-4">{hit.meta}</span>
                    </div>
                  );
                })}
              </div>
            ))
          )}
          {!isDb && typing && results.total > flat.length && (
            <div className="border-t border-line px-3 pt-2 pb-1 text-xs text-ink-4">
              Showing {flat.length} of {results.total} matches
            </div>
          )}
        </div>
        {isDb && (
          <div className="mt-1 border-t border-line px-2.5 pt-1.5 text-2xs text-ink-4">
            ↑↓ move · Enter open · {typing ? "Alt+0–5 filter" : "Del remove"} · Esc {typing ? "clear" : "close"}
          </div>
        )}
      </Popover>
    </div>
  );
}
