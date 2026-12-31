import { memo, useCallback, useEffect, useMemo, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowDownUp, Check, ChevronDown, Clapperboard, Heart, Languages, Play, RotateCcw, SearchX } from "lucide-react";

import type { ContinueItem } from "@/bindings/ContinueItem";
import type { SeriesPage as SeriesPageData } from "@/bindings/SeriesPage";
import type { SortOrder } from "@/bindings/SortOrder";
import type { UpNext } from "@/bindings/UpNext";
import { useBrowse } from "@/app/browseStore";
import { useNav } from "@/app/navStore";
import { prioritize } from "@/features/discover/metadata";
import { IdentificationPanel, RatingLine } from "@/features/library/Identification";
import {
  refNumber,
  useActiveLibrary,
  useContinueWatching,
  useDebounced,
  useFavorites,
  useSeriesList,
  useSeriesPage,
} from "@/features/library/catalog";
import {
  ContinueRail,
  Credits,
  DetailLayer,
  GenreBadges,
  Hero,
  OverviewText,
  PlayActions,
  TitleLine,
} from "@/features/library/MediaDetail";
import { useLibrary } from "@/features/library/libraryStore";
import { NoSourceState, SectionEmptyState } from "@/features/library/NoSourceState";
import type { Series } from "@/features/library/types";
import { GridPlaceholder, useChipFilters } from "@/features/movies/MoviesPage";
import { playItem } from "@/features/player/play";
import { DownloadButton } from "@/features/media/DownloadButton";
import { episodeTitle } from "@/features/player/progress";
import { formatDuration, plural } from "@/lib/format";
import { isTauri } from "@/lib/ipc";
import { languageName } from "@/lib/languages";
import { queryKeys } from "@/lib/queryClient";
import { loadSettings } from "@/lib/settings";
import { Button } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { imageSrc } from "@/ui/imageSrc";
import { PosterArt, PosterCard } from "@/ui/media";
import { Badge, EmptyState, Placeholder, ProgressBar } from "@/ui/primitives";
import { PosterGrid } from "@/ui/PosterGrid";
import { SearchField } from "@/ui/SearchField";
import { Select } from "@/ui/Select";
import { SegmentedTabs } from "@/ui/Tabs";

const SORTS = [
  { value: "recent", label: "Recently added" },
  { value: "title", label: "Title" },
  { value: "position", label: "Playlist order" },
] as const satisfies readonly { value: SortOrder; label: string }[];

function resumeContinue(c: ContinueItem) {
  void playItem({ kind: c.kind, id: c.id }, c.subtitle ? `${c.title} · ${c.subtitle}` : c.title, false);
}

/** Series: the catalog, and a series page drawn over it (the catalog stays mounted). */
export function SeriesPage() {
  const { mode } = useActiveLibrary();
  const { focus, clearFocus } = useNav();
  const [open, setOpen] = useState<{ id: string; initial?: Series } | null>(null);

  useEffect(() => {
    if (focus?.kind === "series") {
      setOpen({ id: focus.id });
      clearFocus();
    }
  }, [focus, clearFocus]);

  const onOpen = useCallback((s: Series) => setOpen({ id: s.id, initial: s }), []);
  const onBack = useCallback(() => setOpen(null), []);

  if (mode === "empty") {
    return (
      <NoSourceState icon={<Clapperboard />} title="No series yet">
        Series from your provider appear here, organised by season and episode with your watch progress.
      </NoSourceState>
    );
  }
  return (
    <>
      <SeriesBrowse onOpen={onOpen} />
      {open && (
        <DetailLayer onBack={onBack}>
          <SeriesDetailView key={open.id} id={open.id} initial={open.initial} />
        </DetailLayer>
      )}
    </>
  );
}

/** Titles on screen are identified before the rest of the library. */
function prioritizeVisible(items: readonly { ref?: { seriesId: number } | undefined }[]) {
  prioritize(items.flatMap((i) => (i.ref ? [{ kind: "series" as const, id: i.ref.seriesId }] : [])));
}

const SeriesBrowse = memo(function SeriesBrowse({ onOpen }: { onOpen: (s: Series) => void }) {
  const { mode } = useActiveLibrary();
  const fav = useFavorites();
  // Picked in the category panel beside the page.
  const genre = useBrowse((s) => s.seriesCategory);
  const [query, setQuery] = useState("");
  const search = useDebounced(query, 200);
  const [sort, setSort] = useState<SortOrder>("recent");

  const chips = useChipFilters("series");
  const list = useSeriesList({ category: genre, search, sort });
  const continuing = useContinueWatching("episode", mode === "db").data;
  const visible = list.items;

  if (mode === "db" && !list.loading && visible.length === 0 && genre === "all" && search.trim() === "") {
    return <SectionEmptyState icon={<Clapperboard />} kind="series" />;
  }
  const countLabel =
    list.total !== null ? plural(list.total, "series", "series") : `${visible.length.toLocaleString()}${list.hasMore ? "+" : ""} series`;

  return (
    <div className="flex flex-col gap-5">
      {genre === "all" && search.trim() === "" && <ContinueRail items={continuing} onOpen={resumeContinue} />}
      <div className="flex items-center gap-4">
        <h2 className="min-w-0 flex-1 truncate text-lg font-semibold text-ink">
          {genre === "all" ? "All series" : (chips.find((c) => c.id === genre)?.name ?? genre)}
        </h2>
        <SearchField size="sm" value={query} onValueChange={setQuery} placeholder="Filter series" aria-label="Filter series" className="w-52" />
        <Select label="Sort" icon={<ArrowDownUp />} value={sort} options={SORTS} onChange={setSort} menuLabel="Sort series by" />
      </div>
      <div className="-mt-2 text-xs text-ink-4">{countLabel}</div>
      {visible.length === 0 ? (
        list.loading ? (
          <GridPlaceholder />
        ) : (
          <EmptyState compact icon={<SearchX />} title="No series match">
            Try another category or clear the filter.
          </EmptyState>
        )
      ) : (
        <PosterGrid
          items={visible}
          label="Series"
          onEndReached={list.loadMore}
          onVisible={prioritizeVisible}
          renderItem={(s) => (
            <PosterCard
              key={s.id}
              id={s.id}
              title={s.title}
              imageUrl={s.posterUrl}
              meta={s.ref ? String(s.year ?? "") : `${s.year ?? ""} · ${plural(s.seasons.length, "season")}`}
              rating={s.rating}
              favorite={fav.isFavorite(s)}
              onOpen={() => onOpen(s)}
            />
          )}
        />
      )}
    </div>
  );
});

/* -------------------------------------------------------------- details */

interface EpisodeView {
  id: string;
  episodeId: number | null;
  number: number;
  title: string;
  overview?: string | null;
  airDate?: string | null;
  runtimeMin?: number | null;
  still?: string | null;
  /** 0–1; 1 = watched. */
  progress?: number | null;
  /** Some enabled source offers it. */
  available: boolean;
  /** Its copies at the sources, with their language. */
  versions?: { variantId: number; language: string | null; title?: string | null }[];
}

/** A series in one language (or none stated): the episode list isn't narrowed. */
const ALL_LANGUAGES = "all";

/** The languages a series' episodes come in, the most offered first. */
export function episodeLanguages(seasons: { episodes: EpisodeView[] }[]): string[] {
  const counts = new Map<string, number>();
  for (const s of seasons)
    for (const e of s.episodes) for (const l of new Set((e.versions ?? []).flatMap((v) => (v.language ? [v.language] : [])))) counts.set(l, (counts.get(l) ?? 0) + 1);
  return [...counts.entries()].sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0])).map(([l]) => l);
}

/** The seasons with only the episodes offered in `language`, named as it names them. */
export function inLanguage<S extends { episodes: EpisodeView[] }>(seasons: S[], language: string): S[] {
  if (language === ALL_LANGUAGES) return seasons;
  return seasons
    .map((s) => ({
      ...s,
      // Each episode under the name this language gives it.
      episodes: s.episodes.flatMap((e) => {
        const v = e.versions?.find((v) => v.language === language);
        return v ? [{ ...e, title: v.title ?? e.title }] : [];
      }),
    }))
    .filter((s) => s.episodes.length > 0);
}

/** The copy of an episode to play in `language` (none: the best one). */
function versionIn(e: EpisodeView | undefined, language: string): number | undefined {
  if (!e || language === ALL_LANGUAGES) return undefined;
  return e.versions?.find((v) => v.language === language)?.variantId;
}

const langKey = (series: string) => `tunr.series-language.${series}`;

/**
 * The language a series in several shows its episodes in: the one chosen for
 * it last time, else the preferred one when offered, else the one with the
 * most episodes. Always one: a list mixing languages means nothing.
 */
function useSeriesLanguage(series: string, offered: string[], preferred: string | null | undefined) {
  const [chosen, setChosen] = useState<string | null>(() => {
    try {
      return localStorage.getItem(langKey(series));
    } catch {
      return null;
    }
  });
  const language =
    chosen && offered.includes(chosen)
      ? chosen
      : preferred && offered.includes(preferred.toLowerCase())
        ? preferred.toLowerCase()
        : (offered[0] ?? ALL_LANGUAGES);
  const choose = (l: string) => {
    setChosen(l);
    try {
      localStorage.setItem(langKey(series), l);
    } catch {
      // Remembering is a nicety.
    }
  };
  return [offered.length > 1 ? language : ALL_LANGUAGES, choose] as const;
}

interface SeasonView {
  number: number;
  name?: string | null;
  episodes: EpisodeView[];
}

export function seasonLabel(s: Pick<SeasonView, "number" | "name">): string {
  if (s.number === 0) return s.name?.trim() || "Specials";
  return `Season ${s.number}`;
}

function seasonsFromPage(p: SeriesPageData): SeasonView[] {
  return p.seasons.map((s) => ({
    number: s.number,
    name: s.name,
    episodes: s.episodes.map((e) => ({
      id: `e${e.episodeId}`,
      episodeId: e.episodeId,
      number: e.number,
      title: e.title,
      overview: e.overview,
      airDate: e.airDate,
      runtimeMin: e.runtimeMin,
      still: e.still,
      progress: e.progress,
      available: e.variants > 0,
      versions: e.versions,
    })),
  }));
}

function seasonsFromPreview(s: Series): SeasonView[] {
  return s.seasons.map((x) => ({
    number: x.number,
    episodes: x.episodes.map((e) => ({
      ...e,
      episodeId: null,
      available: false,
    })),
  }));
}

/** Viewing order: seasons ascending, specials last (as the backend's "next episode"). */
function ordered(seasons: SeasonView[]): SeasonView[] {
  return [...seasons].sort((a, b) => (a.number === 0 ? 1 : 0) - (b.number === 0 ? 1 : 0) || a.number - b.number);
}

/**
 * A series' page. Preview series come from memory; imported ones load, with
 * Xtream episodes fetched on demand, the first time they open.
 */
export function SeriesDetailView({ id, initial }: { id: string; initial?: Series | undefined }) {
  const { mode } = useActiveLibrary();
  const preview = useLibrary((s) => s.library.series.find((x) => x.id === id) ?? null);
  const seriesId = mode === "db" ? refNumber(id) : null;
  const q = useSeriesPage(seriesId);
  const fav = useFavorites();
  const page = q.data;
  const pending = mode === "db" && q.isPending;
  const failed = mode === "db" && !!q.error;
  const base = mode === "db" ? (initial ?? null) : preview;

  const allSeasons = useMemo(() => ordered(page ? seasonsFromPage(page) : base && mode !== "db" ? seasonsFromPreview(base) : []), [page, base, mode]);
  const offered = useMemo(() => episodeLanguages(allSeasons), [allSeasons]);
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings, enabled: isTauri() });
  const [language, setLanguage] = useSeriesLanguage(id, offered, settings.data?.preferredLanguage);
  const seasons = useMemo(() => inLanguage(allSeasons, language), [allSeasons, language]);
  const episodeById = (episodeId: number) => allSeasons.flatMap((s) => s.episodes).find((e) => e.episodeId === episodeId);
  const upNext = page?.upNext ?? null;
  const [season, setSeason] = useState<string | null>(null);
  const current = seasons.find((s) => String(s.number) === season) ?? seasons.find((s) => s.number === upNext?.season) ?? seasons[0];

  // What the sources list comes first; a verified external record only fills gaps.
  const md = page?.metadata;
  const title = md?.correctedTitle ?? page?.title ?? base?.title ?? "";
  const year = page ? (md?.correctedYear ?? page.year ?? md?.year) : base?.year;
  const rating = md?.rating ?? null;
  const genres = page ? (page.genres.length ? page.genres : (md?.genres ?? [])) : (base?.genres ?? []);
  const poster = page?.poster ?? md?.poster ?? base?.posterUrl;
  const overview = page?.overview ?? md?.overview ?? base?.overview;
  const overviewSource = !page?.overview && md?.overview ? md.overviewSource : null;
  const episodes = allSeasons.reduce((n, s) => n + s.episodes.length, 0);
  const counts = pending ? null : [plural(allSeasons.length, "season"), plural(episodes, "episode")];
  const meta = [year, ...(counts ?? [])].filter(Boolean).join(" · ");
  const favItem = page ? { id, favorite: page.favorite, ref: { seriesId: page.seriesId } } : (base ?? { id });
  const favorite = fav.isFavorite(favItem);

  const playEpisode = (e: EpisodeView, seasonNumber: number, fromStart = false) => {
    if (e.episodeId === null || !e.available) return;
    void playItem(
      { kind: "episode", id: e.episodeId },
      episodeTitle({
        seriesTitle: title,
        season: seasonNumber,
        number: e.number,
      }),
      false,
      versionIn(e, language),
      fromStart,
    );
  };
  const firstAvailable = seasons.flatMap((s) => s.episodes.filter((e) => e.available).map((e) => ({ e, season: s.number })))[0] ?? null;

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
          {pending && <Placeholder className={cn("h-3.5 w-32", meta && "ml-1")} />}
        </div>
        <OverviewText text={overview} source={overviewSource} pending={pending} />
        <Credits director={page?.director} cast={page?.cast ?? []} languages={page?.languages ?? []} />
        {page && page.sources.length > 1 && <p className="mt-2 text-xs text-ink-4">Listed by {page.sources.join(", ")}</p>}
        <UpNextActions
          upNext={upNext}
          pending={pending}
          rewatch={!upNext && firstAvailable ? () => playEpisode(firstAvailable.e, firstAvailable.season, true) : null}
          onPlay={(n, fromStart) =>
            void playItem({ kind: "episode", id: n.episodeId }, episodeTitle(n), false, versionIn(episodeById(n.episodeId), language), fromStart)
          }
        >
          <Button
            icon={<Heart size={14} fill={favorite ? "currentColor" : "none"} />}
            onClick={() => fav.toggle(favItem)}
            className={favorite ? "!text-gold" : ""}
          >
            {favorite ? "In favorites" : "Add to favorites"}
          </Button>
        </UpNextActions>
      </Hero>

      {pending ? (
        <SeasonsPlaceholder />
      ) : failed ? (
        <EmptyState compact icon={<Clapperboard />} title="Could not load this series">
          It may no longer be offered by your enabled sources.
        </EmptyState>
      ) : allSeasons.length === 0 || !current ? (
        <EmptyState compact icon={<Clapperboard />} title="No episodes listed">
          The source did not provide episodes for this series.
        </EmptyState>
      ) : (
        <div className="flex animate-fade-in flex-col gap-5">
          <div className="flex items-center justify-between gap-4">
            {seasons.length > 7 ? (
              <Select
                label="Season"
                value={String(current.number)}
                options={seasons.map((s) => ({
                  value: String(s.number),
                  label: seasonLabel(s),
                }))}
                onChange={setSeason}
                menuLabel="Seasons"
              />
            ) : (
              <SegmentedTabs
                label="Seasons"
                value={String(current.number)}
                onChange={setSeason}
                items={seasons.map((s) => ({
                  value: String(s.number),
                  label: seasonLabel(s),
                }))}
              />
            )}
            <div className="flex items-center gap-3">
              <span className="text-xs text-ink-4">
                {plural(current.episodes.length, "episode")}
                {current.episodes.some((e) => e.progress === 1) && ` · ${current.episodes.filter((e) => e.progress === 1).length} watched`}
              </span>
              {offered.length > 1 && (
                <Select
                  label="Language"
                  icon={<Languages />}
                  menuLabel="Episodes in"
                  value={language}
                  options={offered.map((l) => ({ value: l, label: languageName(l) }))}
                  onChange={setLanguage}
                />
              )}
            </div>
          </div>
          <EpisodeList
            key={`${current.number}-${language}`}
            season={current}
            seed={id}
            imported={mode === "db"}
            upNextId={upNext?.episodeId ?? null}
            onPlay={(e, fromStart) => playEpisode(e, current.number, fromStart)}
          />
        </div>
      )}
      {page && <IdentificationPanel target={{ kind: "series", id: page.seriesId }} metadata={page.metadata} title={title} year={year ?? null} />}
    </div>
  );
}

function UpNextActions({
  upNext,
  pending,
  rewatch,
  onPlay,
  children,
}: {
  upNext: UpNext | null;
  pending: boolean;
  rewatch: (() => void) | null;
  onPlay: (n: UpNext, fromStart: boolean) => void;
  children: React.ReactNode;
}) {
  const where = upNext ? `S${upNext.season} · E${upNext.number}` : "";
  const label = !upNext ? (rewatch ? "Watch again" : "Play") : upNext.reason === "next" ? `Play next · ${where}` : `Play ${where}`;
  return (
    <>
      {upNext?.resume && (
        <div className="mt-5 max-w-[420px] text-xs text-ink-3">
          <span className="text-ink-2">{where}</span> · {upNext.title}
          {upNext.resume.durationMs ? <ProgressBar value={upNext.resume.positionMs / upNext.resume.durationMs} className="mt-2" /> : null}
        </div>
      )}
      <PlayActions
        resume={upNext?.resume}
        label={label}
        disabled={pending || (!upNext && !rewatch)}
        onPlay={(fromStart) => (upNext ? onPlay(upNext, fromStart) : rewatch?.())}
      >
        {children}
      </PlayActions>
    </>
  );
}

function EpisodeList({
  season,
  seed,
  imported,
  upNextId,
  onPlay,
}: {
  season: SeasonView;
  seed: string;
  imported: boolean;
  upNextId: number | null;
  onPlay: (e: EpisodeView, fromStart: boolean) => void;
}) {
  const [openId, setOpenId] = useState<string | null>(null);
  return (
    <ol className="panel relative animate-fade-in overflow-hidden rounded-xl" aria-label={seasonLabel(season)}>
      {season.episodes.map((e) => {
        const watched = e.progress === 1;
        const started = e.progress != null && e.progress > 0 && !watched;
        const open = openId === e.id;
        const playable = e.available && e.episodeId !== null;
        return (
          <li key={e.id} className={cn("not-last:border-b not-last:border-line", open && "bg-[rgb(var(--rgb-ink)/0.025)]")}>
            <div className={cn("flex items-center gap-4 px-4 py-3", imported && !e.available && "opacity-50")}>
              <span className="w-6 text-right text-sm text-ink-4 tabular-nums">{e.number}</span>
              <button
                type="button"
                disabled={!playable}
                onClick={() => onPlay(e, false)}
                aria-label={`${started ? "Resume" : "Play"} episode ${e.number}`}
                className="group focus-ring relative aspect-video w-[132px] shrink-0 overflow-hidden rounded-md border border-line disabled:cursor-default"
              >
                {e.still ? (
                  <img src={imageSrc(e.still)} alt="" loading="lazy" decoding="async" className="size-full object-cover" />
                ) : (
                  <PosterArt seed={seed + e.id} title="" />
                )}
                {playable && (
                  <span className="on-picture absolute inset-0 grid place-items-center bg-[rgb(var(--rgb-bg)/0.45)] opacity-0 transition-opacity group-hover:opacity-100">
                    <span className="glass glass-menu grid size-8 place-items-center rounded-full text-ink">
                      <Play size={13} fill="currentColor" />
                    </span>
                  </span>
                )}
                {started && <ProgressBar value={e.progress ?? 0} className="absolute inset-x-1.5 bottom-1.5" />}
              </button>
              <button
                type="button"
                aria-expanded={open}
                onClick={() => setOpenId(open ? null : e.id)}
                className="focus-ring flex min-w-0 flex-1 items-center gap-4 rounded-md text-left"
              >
                <div className="min-w-0 flex-1">
                  <div className="flex items-center gap-2">
                    <span className={cn("truncate text-sm font-semibold", watched ? "text-ink-3" : "text-ink")}>{e.title}</span>
                    {watched && (
                      <span className="inline-flex shrink-0 items-center gap-1 text-2xs font-semibold text-gold">
                        <Check size={12} /> Watched
                      </span>
                    )}
                    {e.episodeId !== null && e.episodeId === upNextId && !watched && <Badge tone="gold">Up next</Badge>}
                  </div>
                  {e.overview && !open && <p className="mt-0.5 truncate text-xs text-ink-3">{e.overview}</p>}
                  {imported && !e.available && <p className="mt-0.5 text-xs text-ink-4">Not offered by your enabled sources</p>}
                </div>
                <div className="shrink-0 text-right text-xs text-ink-4 tabular-nums">
                  <div>{formatDuration(e.runtimeMin ?? undefined)}</div>
                  <div>{e.airDate}</div>
                </div>
                <ChevronDown size={15} className={cn("shrink-0 text-ink-4 transition-transform", open && "rotate-180")} />
              </button>
            </div>
            {open && (
              <div className="animate-fade-in px-4 pb-4 pl-[200px]">
                {e.overview ? (
                  <p className="max-w-[70ch] text-sm leading-relaxed text-ink-2">{e.overview}</p>
                ) : (
                  <p className="text-sm text-ink-4">The source gives no description for this episode.</p>
                )}
                <div className="mt-2 flex flex-wrap gap-x-3 text-xs text-ink-3">
                  {e.airDate && <span>Aired {e.airDate}</span>}
                  {e.runtimeMin != null && <span>{formatDuration(e.runtimeMin)}</span>}
                  {started && <span>{Math.round((e.progress ?? 0) * 100)}% watched</span>}
                </div>
                {playable && (
                  <div className="mt-3 flex gap-2">
                    <Button size="sm" variant="primary" icon={<Play size={12} fill="currentColor" />} onClick={() => onPlay(e, false)}>
                      {started ? "Resume" : "Play"}
                    </Button>
                    {(started || watched) && (
                      <Button size="sm" icon={<RotateCcw size={12} />} onClick={() => onPlay(e, true)}>
                        Play from beginning
                      </Button>
                    )}
                    {e.episodeId !== null && <DownloadButton small item={{ kind: "episode", id: e.episodeId }} title={e.title} />}
                  </div>
                )}
              </div>
            )}
          </li>
        );
      })}
    </ol>
  );
}

/** Season tabs and episode rows at their real sizes, so nothing shifts when they arrive. */
function SeasonsPlaceholder() {
  return (
    <div className="flex flex-col gap-5" aria-busy="true" aria-label="Loading seasons and episodes">
      <div className="flex items-center gap-2">
        <Placeholder className="h-8 w-24 rounded-lg" />
        <Placeholder className="h-8 w-24 rounded-lg" />
      </div>
      <div className="panel overflow-hidden rounded-xl">
        {[0, 1, 2, 3].map((i) => (
          <div key={i} className="flex items-center gap-4 px-4 py-3 not-last:border-b not-last:border-line">
            <span className="w-6" />
            <Placeholder className="aspect-video w-[132px] shrink-0 rounded-md" />
            <div className="flex flex-1 flex-col gap-2">
              <Placeholder className="h-3.5 w-1/3" />
              <Placeholder className="h-3 w-2/3" />
            </div>
          </div>
        ))}
      </div>
    </div>
  );
}
