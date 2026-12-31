import { memo, useCallback, useEffect, useMemo, useState } from "react";
import { ArrowDownUp, Film, Heart, Info, Play, SearchX } from "lucide-react";

import type { ContinueItem } from "@/bindings/ContinueItem";
import type { SortOrder } from "@/bindings/SortOrder";
import { useBrowse } from "@/app/browseStore";
import { useNav } from "@/app/navStore";
import { prioritize } from "@/features/discover/metadata";
import {
  refNumber,
  useActiveLibrary,
  useCategories,
  useContinueWatching,
  useDebounced,
  useFavorites,
  useMovieList,
  useMoviePage,
} from "@/features/library/catalog";
import {
  ContinueRail,
  Credits,
  DetailLayer,
  GenreBadges,
  Hero,
  OverviewText,
  PlayActions,
  ResumeBar,
  TitleLine,
  VersionList,
} from "@/features/library/MediaDetail";
import { IdentificationPanel, RatingLine } from "@/features/library/Identification";
import { useLibrary } from "@/features/library/libraryStore";
import { NoSourceState, SectionEmptyState } from "@/features/library/NoSourceState";
import type { Movie } from "@/features/library/types";
import { DownloadButton } from "@/features/media/DownloadButton";
import { playItem } from "@/features/player/play";
import { formatDuration, plural } from "@/lib/format";
import { Button } from "@/ui/Button";
import { PosterCard } from "@/ui/media";
import { ContextMenu, MenuItem, MenuSeparator, useContextMenu } from "@/ui/Popover";
import { Badge, EmptyState, Placeholder } from "@/ui/primitives";
import { PosterGrid } from "@/ui/PosterGrid";
import { SearchField } from "@/ui/SearchField";
import { Select } from "@/ui/Select";

const SORTS = [
  { value: "recent", label: "Recently added" },
  { value: "title", label: "Title" },
  { value: "position", label: "Playlist order" },
] as const satisfies readonly { value: SortOrder; label: string }[];

export function genreCounts(items: { genres: string[] }[]): [string, number][] {
  const m = new Map<string, number>();
  for (const i of items) for (const g of i.genres) m.set(g, (m.get(g) ?? 0) + 1);
  return [...m].sort((a, b) => b[1] - a[1]);
}

/** Chips: provider categories for imported content, genres for the preview. */
export function useChipFilters(kind: "movie" | "series"): { id: string; name: string; count: number }[] {
  const { mode } = useActiveLibrary();
  const preview = useLibrary((s) => (kind === "movie" ? s.library.movies : s.library.series));
  const { categories, counts } = useCategories(kind);
  return useMemo(
    () =>
      mode === "preview"
        ? genreCounts(preview).map(([g, n]) => ({ id: g, name: g, count: n }))
        : categories.map((c) => ({
            id: c.id,
            name: c.name,
            count: counts.get(c.id) ?? 0,
          })),
    [mode, preview, categories, counts],
  );
}

export function playMovie(m: Pick<Movie, "title" | "ref">, variant?: number, fromStart = false) {
  if (m.ref) void playItem({ kind: "movie", id: m.ref.movieId }, m.title, false, variant, fromStart);
}

/** Continue Watching cards resume at once. */
function resumeContinue(c: ContinueItem) {
  void playItem({ kind: c.kind, id: c.id }, c.subtitle ? `${c.title} · ${c.subtitle}` : c.title, false);
}

/**
 * Movies: the catalog, and a details page drawn over it. The catalog stays
 * mounted while a movie is open, so it neither reloads nor re-renders, and
 * going back lands on the same row.
 */
export function MoviesPage() {
  const { mode } = useActiveLibrary();
  const { focus, clearFocus } = useNav();
  const [open, setOpen] = useState<{ id: string; initial?: Movie } | null>(null);

  useEffect(() => {
    if (focus?.kind === "movie") {
      setOpen({ id: focus.id });
      clearFocus();
    }
  }, [focus, clearFocus]);

  const onOpen = useCallback((m: Movie) => setOpen({ id: m.id, initial: m }), []);
  const onBack = useCallback(() => setOpen(null), []);

  if (mode === "empty") {
    return (
      <NoSourceState icon={<Film />} title="No movies yet">
        Movies from your provider’s video-on-demand catalogue appear here, with categories and resume points.
      </NoSourceState>
    );
  }
  return (
    <>
      <MoviesBrowse onOpen={onOpen} />
      {open && (
        <DetailLayer onBack={onBack}>
          <MovieDetailPage key={open.id} id={open.id} initial={open.initial} />
        </DetailLayer>
      )}
    </>
  );
}

/** Titles on screen are identified before the rest of the library. */
function prioritizeVisible(items: readonly { ref?: { movieId: number } | undefined }[]) {
  prioritize(items.flatMap((i) => (i.ref ? [{ kind: "movie" as const, id: i.ref.movieId }] : [])));
}

const MoviesBrowse = memo(function MoviesBrowse({ onOpen }: { onOpen: (m: Movie) => void }) {
  const { mode } = useActiveLibrary();
  const fav = useFavorites();
  // Picked in the category panel beside the page.
  const genre = useBrowse((s) => s.movieCategory);
  const [query, setQuery] = useState("");
  const search = useDebounced(query, 200);
  const [sort, setSort] = useState<SortOrder>("recent");
  const menu = useContextMenu();
  const [menuMovie, setMenuMovie] = useState<Movie | null>(null);

  const chips = useChipFilters("movie");
  const list = useMovieList({ category: genre, search, sort });
  const continuing = useContinueWatching("movie", mode === "db").data;
  const visible = list.items;

  if (mode === "db" && !list.loading && visible.length === 0 && genre === "all" && search.trim() === "") {
    return <SectionEmptyState icon={<Film />} kind="movies" />;
  }

  const countLabel = list.total !== null ? plural(list.total, "title") : `${visible.length.toLocaleString()}${list.hasMore ? "+" : ""} titles`;

  return (
    <div className="flex flex-col gap-5">
      {genre === "all" && search.trim() === "" && <ContinueRail items={continuing} onOpen={resumeContinue} />}
      <div className="flex items-center gap-4">
        <h2 className="min-w-0 flex-1 truncate text-lg font-semibold text-ink">
          {genre === "all" ? "All movies" : (chips.find((c) => c.id === genre)?.name ?? genre)}
        </h2>
        <SearchField size="sm" value={query} onValueChange={setQuery} placeholder="Filter movies" aria-label="Filter movies" className="w-52" />
        <Select label="Sort" icon={<ArrowDownUp />} value={sort} options={SORTS} onChange={setSort} menuLabel="Sort movies by" />
      </div>
      <div className="-mt-2 text-xs text-ink-4">{countLabel}</div>

      {visible.length === 0 ? (
        list.loading ? (
          <GridPlaceholder />
        ) : (
          <EmptyState compact icon={<SearchX />} title="No movies match">
            Try another category or clear the filter.
          </EmptyState>
        )
      ) : (
        <PosterGrid
          items={visible}
          label="Movies"
          onEndReached={list.loadMore}
          onVisible={prioritizeVisible}
          renderItem={(m) => (
            <PosterCard
              key={m.id}
              id={m.id}
              title={m.title}
              imageUrl={m.posterUrl}
              meta={[m.year, m.genres[0]].filter(Boolean).join(" · ")}
              rating={m.rating}
              progress={m.progress}
              favorite={fav.isFavorite(m)}
              onOpen={() => onOpen(m)}
              onContextMenu={(e) => {
                setMenuMovie(m);
                menu.onContextMenu(e);
              }}
            />
          )}
        />
      )}

      <ContextMenu at={menu.at} onClose={menu.close} label="Movie actions">
        {menuMovie && (
          <>
            <MenuItem
              icon={<Play />}
              disabled={!menuMovie.ref}
              onSelect={() => {
                playMovie(menuMovie);
                menu.close();
              }}
            >
              Play
            </MenuItem>
            <MenuItem
              icon={<Heart />}
              onSelect={() => {
                fav.toggle(menuMovie);
                menu.close();
              }}
            >
              {fav.isFavorite(menuMovie) ? "Remove from favorites" : "Add to favorites"}
            </MenuItem>
            <MenuSeparator />
            <MenuItem
              icon={<Info />}
              onSelect={() => {
                onOpen(menuMovie);
                menu.close();
              }}
            >
              Details
            </MenuItem>
          </>
        )}
      </ContextMenu>
    </div>
  );
});

/** Poster tiles at their real size while the first page loads. */
export function GridPlaceholder() {
  return (
    <div className="grid grid-cols-[repeat(auto-fill,minmax(150px,1fr))] gap-x-[18px] gap-y-[22px]" aria-busy="true" aria-label="Loading">
      {Array.from({ length: 12 }, (_, i) => (
        <div key={i}>
          <Placeholder className="aspect-[2/3] w-full rounded-lg" />
          <Placeholder className="mt-2.5 h-3.5 w-3/4" />
          <Placeholder className="mt-1.5 h-3 w-1/3" />
        </div>
      ))}
    </div>
  );
}

/**
 * A movie's page. What the grid already knows (`initial`) shows from the
 * first frame; the rest fills in place. Preview items (development only) come
 * from memory and have no stream.
 */
export function MovieDetailPage({ id, initial }: { id: string; initial?: Movie | undefined }) {
  const { mode } = useActiveLibrary();
  const preview = useLibrary((s) => s.library.movies.find((m) => m.id === id) ?? null);
  const movieId = mode === "db" ? refNumber(id) : null;
  const q = useMoviePage(movieId);
  const fav = useFavorites();
  const [version, setVersion] = useState<number | null>(null);
  const page = q.data;
  // Until one is chosen here: the one it was left unfinished in.
  const chosen = version ?? page?.lastVersion ?? null;
  const pending = mode === "db" && q.isPending;
  const missing = mode === "db" && !!q.error;
  const base: Movie | null = mode === "db" ? (initial ?? null) : preview;

  // What the sources list comes first; a verified external record only fills gaps.
  const md = page?.metadata;
  const title = md?.correctedTitle ?? page?.title ?? base?.title ?? "";
  const year = page ? (md?.correctedYear ?? page.year ?? md?.year) : base?.year;
  const runtime = page ? page.runtimeMin : base?.durationMin;
  const rating = md?.rating ?? null;
  const genres = page ? (page.genres.length ? page.genres : (md?.genres ?? [])) : (base?.genres ?? []);
  const poster = page?.poster ?? md?.poster ?? base?.posterUrl;
  const overview = page?.overview ?? md?.overview ?? base?.overview;
  const overviewSource = !page?.overview && md?.overview ? md.overviewSource : null;
  const favItem = page
    ? { id, favorite: page.favorite, ref: { movieId: page.movieId } }
    : (base ?? (movieId !== null ? { id, ref: { movieId } } : { id }));
  const favorite = fav.isFavorite(favItem);
  const playable = mode === "db" && !!page && page.versions.length > 0;
  const play = (fromStart: boolean, variant = chosen ?? undefined) => {
    if (movieId !== null) playMovie({ title, ref: { movieId } }, variant, fromStart);
  };
  const meta = [year, formatDuration(runtime ?? undefined)].filter(Boolean).join(" · ");

  return (
    <div className="flex flex-col gap-8">
      <Hero backdrop={page?.backdrop} poster={poster} posterLarge={!page?.poster && md?.poster ? md.posterLarge : null} seed={id} title={title}>
        <GenreBadges genres={genres} />
        {mode === "preview" && (
          <div className="mb-2">
            <Badge tone="gold">Preview data</Badge>
          </div>
        )}
        <TitleLine title={title} pending={pending} />
        <div className="mt-1.5 flex min-h-5 flex-wrap items-center gap-x-2 text-sm text-ink-3">
          {meta}
          {rating && (
            <>
              {meta && "·"} <RatingLine rating={rating} />
            </>
          )}
          {pending && !meta && rating == null && <Placeholder className="h-3.5 w-28" />}
        </div>
        <OverviewText text={overview} source={overviewSource} pending={pending} />
        {missing && <p className="mt-4 text-sm text-ink-3">This movie is no longer offered by your enabled sources.</p>}
        <Credits director={page?.director} cast={page?.cast ?? []} languages={page?.languages ?? []} />
        <ResumeBar resume={page?.resume} />
        <PlayActions resume={page?.resume} disabled={!playable} onPlay={(fromStart) => play(fromStart)}>
          <Button
            icon={<Heart size={14} fill={favorite ? "currentColor" : "none"} />}
            onClick={() => fav.toggle(favItem)}
            className={favorite ? "!text-gold" : ""}
          >
            {favorite ? "In favorites" : "Add to favorites"}
          </Button>
          {playable && page && <DownloadButton item={{ kind: "movie", id: page.movieId }} title={title} />}
          {page?.completed && <span className="ml-1 text-xs text-ink-3">Watched</span>}
        </PlayActions>
      </Hero>
      {page && page.versions.length > 0 && (
        <VersionList versions={page.versions} selected={chosen} onSelect={setVersion} onPlay={(v) => play(false, v)} />
      )}
      {page && <IdentificationPanel target={{ kind: "movie", id: page.movieId }} metadata={page.metadata} title={title} year={year ?? null} />}
    </div>
  );
}
