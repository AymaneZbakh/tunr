// The categories of Live TV, Movies and Series (provider groups, or genres in
// the preview): in the main menu right below Browse, or in a column of their
// own while the menu is collapsed to icons.
import { memo, useMemo, useRef, useState, type ReactNode } from "react";
import { Clapperboard, Film, Heart, History, Tv } from "lucide-react";

import { useActiveLibrary, useCategories } from "@/features/library/catalog";
import { useChipFilters } from "@/features/movies/MoviesPage";
import { useSmoothWheel } from "@/lib/smoothScroll";
import { cn } from "@/ui/cn";
import { useLinger } from "@/ui/useLinger";
import { SearchField } from "@/ui/SearchField";
import { useBrowse } from "./browseStore";
import type { View } from "./navStore";

export type CategoryView = "live" | "movies" | "series";
export const CATEGORY_VIEWS: ReadonlySet<View> = new Set<View>(["live", "movies", "series"]);

/** Past this many categories the panel offers a filter field. */
const FILTER_FROM = 10;

interface Entry {
  id: string;
  name: string;
  count?: number | undefined;
}

/** The list inside the main menu. */
export function CategorySection({ view, leaving }: { view: CategoryView; leaving: boolean }) {
  return (
    <section
      aria-label="Categories"
      inert={leaving}
      className={cn(
        "-mx-1 my-3 flex min-h-0 flex-1 flex-col overflow-hidden border-t border-line pt-3 transition-opacity short:mt-2 short:mb-0 short:pt-2 starting:opacity-0",
        leaving ? "opacity-0 duration-[var(--duration-fast)]" : "delay-100 duration-[var(--duration-slow)]",
      )}
    >
      {view === "live" ? <LiveCategories /> : <VodCategories kind={view === "movies" ? "movie" : "series"} />}
    </section>
  );
}

/** The column of its own; null slides it away under the collapsed menu. */
export function CategoryPanel({ view: wanted }: { view: CategoryView | null }) {
  const { shown: view, open } = useLinger(wanted, 340);
  if (!view) return null;
  return (
    <div
      inert={!open}
      className={cn(
        // Clipped a little outside its box, so the glass keeps its shadow. The
        // negative margin cancels the row's gap while closed.
        "shrink-0 overflow-clip [overflow-clip-margin:20px] transition-[width,margin,opacity] duration-[var(--duration-panel)] ease-[var(--ease-out)]",
        "starting:-ml-2.5 starting:w-0 starting:opacity-0",
        open ? "w-[232px]" : "-ml-2.5 w-0 opacity-0",
      )}
    >
      <aside
        aria-label="Categories"
        className={cn(
          "glass flex h-full w-[232px] flex-col overflow-hidden rounded-2xl transition-transform duration-[var(--duration-panel)] ease-[var(--ease-out)] starting:-translate-x-12",
          !open && "-translate-x-12",
        )}
      >
        <div className="flex h-12 shrink-0 items-center px-4">
          <span className="truncate text-2xs font-semibold tracking-wide text-ink-4 uppercase">
            {view === "live" ? "Channel groups" : "Categories"}
          </span>
        </div>
        {view === "live" ? <LiveCategories /> : <VodCategories kind={view === "movies" ? "movie" : "series"} />}
      </aside>
    </div>
  );
}

function LiveCategories() {
  const { totals } = useActiveLibrary();
  const scope = useBrowse((s) => s.liveScope);
  const setScope = useBrowse((s) => s.setLiveScope);
  const playlistId = useBrowse((s) => s.livePlaylist);
  const { categories, counts } = useCategories("live", playlistId);
  const entries = useMemo(
    () =>
      categories.map((c) => ({
        id: c.id,
        name: c.name,
        count: counts.get(c.id),
      })),
    [categories, counts],
  );
  const selected = scope.kind === "category" ? scope.name : null;

  return (
    <CategoryList
      entries={entries}
      selected={selected}
      onSelect={(id) => setScope({ kind: "category", name: id })}
      label="Channel groups"
      head={
        <>
          <Row
            icon={<Tv />}
            selected={scope.kind === "all"}
            count={playlistId ? undefined : totals?.channels}
            onClick={() => setScope({ kind: "all" })}
          >
            All channels
          </Row>
          <Row icon={<Heart />} selected={scope.kind === "favorites"} onClick={() => setScope({ kind: "favorites" })}>
            Favorites
          </Row>
          <Row icon={<History />} selected={scope.kind === "recent"} onClick={() => setScope({ kind: "recent" })}>
            Recently watched
          </Row>
        </>
      }
    />
  );
}

function VodCategories({ kind }: { kind: "movie" | "series" }) {
  const { mode, totals } = useActiveLibrary();
  const movie = kind === "movie";
  const category = useBrowse((s) => (movie ? s.movieCategory : s.seriesCategory));
  const setCategory = useBrowse((s) => (movie ? s.setMovieCategory : s.setSeriesCategory));
  const entries = useChipFilters(kind);

  return (
    <CategoryList
      entries={entries}
      selected={category === "all" ? null : category}
      onSelect={setCategory}
      label={mode === "preview" ? "Genres" : "Categories"}
      head={
        <Row
          icon={movie ? <Film /> : <Clapperboard />}
          selected={category === "all"}
          count={movie ? totals?.movies : totals?.series}
          onClick={() => setCategory("all")}
        >
          {movie ? "All movies" : "All series"}
        </Row>
      }
    />
  );
}

function CategoryList({
  entries,
  selected,
  onSelect,
  label,
  head,
}: {
  entries: readonly Entry[];
  selected: string | null;
  onSelect: (id: string) => void;
  label: string;
  head: ReactNode;
}) {
  const scroller = useRef<HTMLElement>(null);
  useSmoothWheel(scroller, "y");
  const [query, setQuery] = useState("");
  const q = query.trim().toLowerCase();
  const shown = useMemo(() => (q ? entries.filter((e) => e.name.toLowerCase().includes(q)) : entries), [entries, q]);

  return (
    <>
      {entries.length > FILTER_FROM && (
        <div className="shrink-0 px-3 pb-2">
          <SearchField
            size="sm"
            value={query}
            onValueChange={setQuery}
            placeholder={`Filter ${label.toLowerCase()}`}
            aria-label={`Filter ${label.toLowerCase()}`}
          />
        </div>
      )}
      <nav ref={scroller} aria-label={label} className="min-h-0 flex-1 overflow-y-auto px-2 pb-3">
        <div className="flex flex-col gap-px">
          {!q && head}
          {entries.length > 0 && !q && <Heading>{label}</Heading>}
          {shown.map((e) => (
            <CategoryRow key={e.id} entry={e} selected={selected === e.id} onSelect={onSelect} />
          ))}
          {q && shown.length === 0 && <div className="px-2.5 py-3 text-xs text-ink-4">No {label.toLowerCase()} match.</div>}
        </div>
      </nav>
    </>
  );
}

/** One category; memoized so picking another re-renders two rows, not hundreds. */
const CategoryRow = memo(function CategoryRow({ entry, selected, onSelect }: { entry: Entry; selected: boolean; onSelect: (id: string) => void }) {
  return (
    <Row selected={selected} count={entry.count} onClick={() => onSelect(entry.id)} title={entry.name}>
      {entry.name}
    </Row>
  );
});

function Heading({ children }: { children: ReactNode }) {
  return <div className="mt-3 mb-1 px-2.5 text-2xs font-semibold tracking-wide text-ink-4 uppercase">{children}</div>;
}

function Row({
  icon,
  selected,
  count,
  onClick,
  title,
  children,
}: {
  icon?: ReactNode;
  selected: boolean;
  count?: number | undefined;
  onClick: () => void;
  title?: string;
  children: ReactNode;
}) {
  return (
    <button
      type="button"
      aria-pressed={selected}
      onClick={onClick}
      title={title}
      className={cn(
        // Long provider lists: rows off screen skip layout and paint.
        "pressable focus-ring relative flex min-h-8 w-full shrink-0 items-center gap-2.5 rounded-md px-2.5 text-left text-sm [contain-intrinsic-size:auto_32px] [content-visibility:auto]",
        "transition-colors duration-[var(--duration-base)]",
        selected ? "bg-surface-3 text-ink" : "text-ink-3 hover:bg-[rgb(var(--rgb-ink)/0.05)] hover:text-ink-2",
      )}
    >
      {selected && (
        <span className="absolute top-1/2 left-0 h-4 w-[3px] -translate-y-1/2 rounded-r-full bg-gold shadow-[0_0_8px_rgb(var(--rgb-gold)/0.55)]" />
      )}
      {icon && (
        <span className={cn("grid shrink-0 place-items-center [&>svg]:size-[15px] [&>svg]:stroke-[1.75]", selected ? "text-gold" : "text-ink-4")}>
          {icon}
        </span>
      )}
      <span className="min-w-0 flex-1 truncate">{children}</span>
      {count !== undefined && <span className="shrink-0 text-2xs text-ink-4 tabular-nums">{count.toLocaleString()}</span>}
    </button>
  );
}
