import { useMemo, type ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";
import { CircleAlert, Clapperboard, Film, Heart, History, House, Sparkles, Tv } from "lucide-react";

import type { Collection } from "@/bindings/Collection";
import type { DiscoverItem } from "@/bindings/DiscoverItem";
import { homeKey, useCollections } from "@/features/discover/metadata";
import { BecauseRow, CollectionRow, CollectionSets, HeroCarousel } from "@/features/discover/rows";
import { useNowNext, useRecentChannels } from "@/features/live/liveData";
import { call } from "@/lib/ipc";
import { Button } from "@/ui/Button";

import { useNav, type View } from "@/app/navStore";
import { isImporting, useActiveLibrary, useChannelList, useFavorites, useImportProgress, useMovieList, useProviders, useSeriesList } from "@/features/library/catalog";
import { useLibrary } from "@/features/library/libraryStore";
import { NoSourceState } from "@/features/library/NoSourceState";
import { currentProgram, type Channel, type Movie, type Program, type Series } from "@/features/library/types";
import { usePlayingChannelId } from "@/features/live/LiveTvPage";
import { useNow } from "@/features/live/useNow";
import { useSourceDialog } from "@/features/sources/SourceDialog";
import { formatClock, plural } from "@/lib/format";
import { cn } from "@/ui/cn";
import { ChannelLogo, ContinueCard, PosterCard } from "@/ui/media";
import { Badge, EmptyState, LiveDot, Placeholder, ProgressBar } from "@/ui/primitives";
import { Rail, Section, SectionLink } from "@/ui/Section";

function EmptyHome() {
  const setView = useNav((s) => s.setView);
  const areas = [
    { view: "live" as const, icon: <Tv />, title: "Live TV", text: "Channels by category with now-and-next guide data." },
    { view: "movies" as const, icon: <Film />, title: "Movies", text: "A poster library with genres and resume." },
    { view: "series" as const, icon: <Clapperboard />, title: "Series", text: "Seasons and episodes with progress tracking." },
  ];
  return (
    <div className="mx-auto flex max-w-[980px] flex-col gap-8">
      <div className="glass overflow-hidden rounded-2xl px-8">
        <div className="pointer-events-none absolute -top-24 -right-16 size-80 rounded-full bg-[radial-gradient(circle,rgb(var(--rgb-gold)/0.12),transparent_65%)]" />
        <NoSourceState icon={<Sparkles />} title="Your library is empty">
          TUNR plays the M3U playlists, Xtream Codes accounts and portals you are authorised to use. Once a source is
          added, its channels, movies and series appear here.
        </NoSourceState>
      </div>
      <div className="grid grid-cols-3 gap-4">
        {areas.map((a) => (
          <button
            key={a.view}
            type="button"
            onClick={() => setView(a.view)}
            className="panel pressable focus-ring group flex flex-col items-start rounded-xl p-5 text-left hover:-translate-y-0.5 hover:border-line-2"
          >
            <span className="grid size-9 place-items-center rounded-md bg-[rgb(var(--rgb-ink)/0.05)] text-ink-2 transition-colors group-hover:text-gold [&>svg]:size-[18px]">
              {a.icon}
            </span>
            <div className="mt-4 text-base font-semibold">{a.title}</div>
            <p className="mt-1 text-sm text-ink-3">{a.text}</p>
          </button>
        ))}
      </div>
    </div>
  );
}

function LiveTile({ channel, program, now, playing }: { channel: Channel; program: Program | null | undefined; now: number; playing: boolean }) {
  const reveal = useNav((s) => s.reveal);
  return (
    <button
      type="button"
      onClick={() => reveal(channel.ref ? { kind: "channel", id: `c${channel.ref.channelId}`, title: channel.name } : { kind: "channel", id: channel.id })}
      data-card
      className={cn(
        "panel pressable focus-ring group flex items-center gap-3 rounded-lg p-3 text-left hover:-translate-y-0.5 hover:border-line-2",
        playing && "border-gold-line",
      )}
    >
      <ChannelLogo name={channel.name} url={channel.logoUrl} size={44} />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-1.5">
          {playing && <LiveDot />}
          <span className="truncate text-sm font-semibold">{channel.name}</span>
        </div>
        <div className="mt-0.5 truncate text-xs text-ink-3">{program?.title ?? "No guide data"}</div>
        {program && (
          <div className="mt-2 flex items-center gap-2">
            <ProgressBar value={(now - program.start) / (program.end - program.start)} className="flex-1" />
            <span className="text-2xs text-ink-4 tabular-nums">{formatClock(program.end)}</span>
          </div>
        )}
      </div>
    </button>
  );
}

/** Live channels with what they are showing now (from the guide). */
function ChannelGrid({ channels, now, playingId }: { channels: Channel[]; now: number; playingId: string | null }) {
  const nowNext = useNowNext(channels, FIRST_BLOCK, now);
  return (
    <div className="relative grid grid-cols-[repeat(auto-fill,minmax(260px,1fr))] gap-3">
      {channels.map((c) => (
        <LiveTile key={c.id} channel={c} program={nowNext(c).now} now={now} playing={c.id === playingId} />
      ))}
    </div>
  );
}
const FIRST_BLOCK = [0];

export function HomePage() {
  const { mode } = useActiveLibrary();
  if (mode === "db") return <ImportedHome />;
  return <PreviewHome />;
}

function useHome() {
  return useQuery({ queryKey: homeKey, queryFn: () => call("home_view"), staleTime: 30_000 });
}

/** Shortcuts to every area, with what each holds. */
function QuickNav() {
  const setView = useNav((s) => s.setView);
  const { totals } = useActiveLibrary();
  const areas: { view: View; icon: ReactNode; label: string; meta: string | null }[] = [
    { view: "live", icon: <Tv />, label: "Live TV", meta: totals ? plural(totals.channels, "channel") : null },
    { view: "movies", icon: <Film />, label: "Movies", meta: totals ? plural(totals.movies, "movie") : null },
    { view: "series", icon: <Clapperboard />, label: "Series", meta: totals ? plural(totals.series, "series", "series") : null },
    { view: "favorites", icon: <Heart />, label: "Favorites", meta: "Saved and folders" },
    { view: "history", icon: <History />, label: "History", meta: "Recently played" },
  ];
  return (
    <nav aria-label="Quick navigation" className="grid grid-cols-[repeat(auto-fill,minmax(170px,1fr))] gap-2.5">
      {areas.map((a) => (
        <button
          key={a.view}
          type="button"
          onClick={() => setView(a.view)}
          className="panel pressable focus-ring group flex items-center gap-3 rounded-lg px-3.5 py-3 text-left hover:-translate-y-0.5 hover:border-line-2"
        >
          <span className="grid size-8 shrink-0 place-items-center rounded-md bg-[rgb(var(--rgb-ink)/0.05)] text-ink-3 transition-colors group-hover:text-gold [&>svg]:size-4">
            {a.icon}
          </span>
          <span className="min-w-0">
            <span className="block truncate text-sm font-semibold">{a.label}</span>
            {a.meta && <span className="block truncate text-2xs text-ink-4">{a.meta}</span>}
          </span>
        </button>
      ))}
    </nav>
  );
}

/** A Home row of resume cards, shown like any other collection. */
function resumeRow(id: string, title: string, subtitle: string, items: DiscoverItem[]): Collection {
  return { id, title, subtitle, layout: "wide", items, attribution: null };
}

function posterRow(id: string, title: string, subtitle: string, items: DiscoverItem[]): Collection {
  return { id, title, subtitle, layout: "poster", items, attribution: null };
}

function HomeSkeleton() {
  return (
    <div className="flex flex-col gap-9" aria-busy="true" aria-label="Loading">
      <Placeholder className="h-[clamp(300px,40vh,460px)] w-full rounded-2xl" />
      <div className="grid grid-cols-[repeat(auto-fill,minmax(170px,1fr))] gap-2.5">
        {Array.from({ length: 6 }, (_, i) => (
          <Placeholder key={i} className="h-[58px] rounded-lg" />
        ))}
      </div>
      <div className="flex gap-[18px] overflow-hidden">
        {Array.from({ length: 6 }, (_, i) => (
          <Placeholder key={i} className="aspect-video w-[272px] shrink-0 rounded-lg" />
        ))}
      </div>
    </div>
  );
}

/**
 * Home for imported sources: the user's own viewing first, then what is new,
 * then their library as collections. Everything comes from their own data:
 * an empty row is left out, and nothing is ranked by invented popularity.
 */
/** Why the playlist shown has nothing in it, when loading it failed; null otherwise. */
function useLoadFailure(): string | null {
  const { playlist, totals } = useActiveLibrary();
  const importing = useImportProgress((s) => isImporting(playlist ? s.byPlaylist[playlist.id] : undefined));
  if (!playlist || importing || playlist.syncStatus !== "error" || !totals) return null;
  if (totals.channels + totals.movies + totals.series > 0) return null;
  // "Incomplete" is for a library that has at least a part.
  return (playlist.syncError ?? "").replace(/^Incomplete: /, "");
}

function LoadFailed({ reason }: { reason: string }) {
  const { playlistId } = useActiveLibrary();
  const provider = useProviders().data?.find((v) => v.playlists.some((p) => p.id === playlistId));
  const edit = useSourceDialog((s) => s.show);
  return (
    <div className="panel rounded-xl">
      <EmptyState
        icon={<CircleAlert />}
        title={`${provider?.name ?? "This playlist"} could not be loaded`}
        compact
        actions={
          <Button variant="primary" disabled={!provider} onClick={() => provider && edit(provider)}>
            Edit details
          </Button>
        }
      >
        <span className="inline-block first-letter:uppercase">{reason}</span>
      </EmptyState>
    </div>
  );
}

function ImportedHome() {
  const { setView } = useNav();
  const { totals } = useActiveLibrary();
  const fav = useFavorites();
  const now = useNow();
  const playingId = usePlayingChannelId();
  const home = useHome();
  const failure = useLoadFailure();
  // Below the fold and slower to build: Home does not wait for them.
  const collections = useCollections().data ?? [];
  const recent = useRecentChannels(true);
  const favChannels = useChannelList({ category: "favorites", search: "", sort: "position" }, fav.isFavorite);
  const favMovies = useMovieList({ category: "all", search: "", sort: "title", favoritesOnly: true }, 16);
  const favSeries = useSeriesList({ category: "all", search: "", sort: "title", favoritesOnly: true }, 16);

  if (home.isPending) return <HomeSkeleton />;
  if (home.error) {
    return (
      <EmptyState icon={<House />} title="Home could not load" actions={<Button onClick={() => void home.refetch()}>Try again</Button>}>
        {String(home.error)}
      </EmptyState>
    );
  }
  const h = home.data;
  const because = collections.filter((c) => c.id.startsWith("because-"));
  const becauseRows = because.length > 0 ? because : h.recommended ? [h.recommended] : [];
  const sets = collections.filter((c) => c.layout === "set");
  const recentChannels = recent.items.slice(0, 6);
  const favoriteChannels = favChannels.items.slice(0, 6);
  const savedMedia = [...favMovies.items, ...favSeries.items].filter(fav.isFavorite);
  const watching = h.continueMovies.length + h.continueSeries.length + recentChannels.length > 0;

  // Live TV leads with what was watched last; favourites fill in when there is no history yet.
  const liveNow = recentChannels.length > 0 ? recentChannels : favoriteChannels;
  const moreFavorites = recentChannels.length > 0 ? favoriteChannels.filter((c) => !recentChannels.some((r) => r.id === c.id)) : [];

  return (
    <div className="flex flex-col gap-10">
      <HeroCarousel items={h.featured} />
      <QuickNav />
      {liveNow.length > 0 && (
        <Section
          title={recentChannels.length > 0 ? "Live TV · recently watched" : "Live TV · your favorites"}
          subtitle="What is on now"
          action={<SectionLink onClick={() => setView("live")}>Open Live TV</SectionLink>}
        >
          <ChannelGrid channels={liveNow} now={now} playingId={playingId} />
        </Section>
      )}
      {h.continueMovies.length > 0 && <CollectionRow c={resumeRow("continue-movies", "Continue watching movies", "Pick up where you stopped", h.continueMovies)} />}
      {h.continueSeries.length > 0 && <CollectionRow c={resumeRow("continue-series", "Continue watching series", "The episode you are on", h.continueSeries)} />}
      {h.top && <CollectionRow c={h.top} />}
      {moreFavorites.length > 0 && (
        <Section title="Favorite channels" subtitle="Your saved live channels" action={<SectionLink onClick={() => setView("favorites")}>All favorites</SectionLink>}>
          <ChannelGrid channels={moreFavorites} now={now} playingId={playingId} />
        </Section>
      )}
      {becauseRows.length > 0 && <BecauseRow rows={becauseRows} />}
      {h.recentMovies.length > 0 && (
        <CollectionRow
          c={posterRow("recent-movies", "New movies", plural(totals?.movies ?? h.recentMovies.length, "movie") + " in your library", h.recentMovies)}
          action={<SectionLink onClick={() => setView("movies")}>See all</SectionLink>}
        />
      )}
      {h.recentSeries.length > 0 && (
        <CollectionRow
          c={posterRow("recent-series", "New series", plural(totals?.series ?? h.recentSeries.length, "series", "series") + " in your library", h.recentSeries)}
          action={<SectionLink onClick={() => setView("series")}>See all</SectionLink>}
        />
      )}
      <MediaRail title="Favorites" subtitle="Movies and series you saved" items={savedMedia} kind="mixed" onAll={() => setView("favorites")} />
      <CollectionSets sets={sets} />
      {failure !== null && <LoadFailed reason={failure} />}
      {!watching && failure === null && (
        <div className="panel rounded-xl p-6 text-sm text-ink-3">
          What you watch shows up here: channels you play, and movies and episodes you can resume. Open{" "}
          <button type="button" className="text-gold hover:underline" onClick={() => setView("live")}>Live TV</button> or{" "}
          <button type="button" className="text-gold hover:underline" onClick={() => setView("movies")}>Movies</button> to start.
        </div>
      )}
      {h.top && (
        <footer className="flex flex-wrap items-center gap-2 border-t border-line pt-4 text-2xs text-ink-4">
          <Badge tone="outline">From your library</Badge>
          The Top 10 is ranked by licensed ratings, not by popularity: TUNR has no viewing data beyond yours.
        </footer>
      )}
    </div>
  );
}

function PreviewHome() {
  const { library, favorites, playingChannelId } = useLibrary();
  const { setView, reveal } = useNav();
  const now = useNow();

  const data = useMemo(() => {
    const byAdded = <T extends { addedAt: number }>(xs: T[]) => [...xs].sort((a, b) => b.addedAt - a.addedAt);
    const continueMovies = library.movies.filter((m) => m.progress !== undefined);
    const continueEpisodes = library.series.flatMap((s) =>
      s.seasons.flatMap((season) =>
        season.episodes
          .filter((e) => e.progress !== undefined && e.progress < 1)
          .map((e) => ({ series: s, season: season.number, episode: e })),
      ),
    );
    const liveChannels = [
      ...library.channels.filter((c) => c.id === playingChannelId),
      ...library.channels.filter((c) => favorites.has(c.id) && c.id !== playingChannelId),
    ].slice(0, 6);
    return {
      continueMovies,
      continueEpisodes,
      liveChannels,
      recentMovies: byAdded(library.movies).slice(0, 16),
      recentSeries: byAdded(library.series).slice(0, 16),
      favoriteMedia: [...library.movies, ...library.series].filter((m) => favorites.has(m.id)).slice(0, 16),
    };
  }, [library, favorites, playingChannelId]);

  if (library.origin === "empty") return <EmptyHome />;

  return (
    <div className="flex flex-col gap-9">
      {(data.continueMovies.length > 0 || data.continueEpisodes.length > 0) && (
        <Section title="Continue watching" subtitle="Pick up where you stopped">
          <Rail label="Continue watching" itemWidth={272}>
            {data.continueEpisodes.map(({ series, season, episode }) => (
              <ContinueCard
                key={episode.id}
                id={episode.id}
                title={series.title}
                subtitle={`S${season} · E${episode.number} — ${episode.title}`}
                progress={episode.progress ?? 0}
                onOpen={() => reveal({ kind: "series", id: series.id })}
              />
            ))}
            {data.continueMovies.map((m) => (
              <ContinueCard
                key={m.id}
                id={m.id}
                title={m.title}
                subtitle={`Movie · ${Math.round((m.progress ?? 0) * 100)}% watched`}
                progress={m.progress ?? 0}
                onOpen={() => reveal({ kind: "movie", id: m.id })}
              />
            ))}
          </Rail>
        </Section>
      )}

      {data.liveChannels.length > 0 && (
        <Section title="Live TV" subtitle="Playing now on your channels" action={<SectionLink onClick={() => setView("live")}>Open guide</SectionLink>}>
          <div className="relative grid grid-cols-[repeat(auto-fill,minmax(260px,1fr))] gap-3">
            {data.liveChannels.map((c) => (
              <LiveTile key={c.id} channel={c} program={currentProgram(c, now)} now={now} playing={c.id === playingChannelId} />
            ))}
          </div>
        </Section>
      )}

      <MediaRail title="Recently added movies" subtitle={plural(library.movies.length, "movie") + " in your library"} items={data.recentMovies} kind="movie" onAll={() => setView("movies")} />
      <MediaRail title="Recently added series" subtitle={plural(library.series.length, "series", "series") + " in your library"} items={data.recentSeries} kind="series" onAll={() => setView("series")} />
      {data.favoriteMedia.length > 0 && (
        <MediaRail title="Favorites" subtitle="Movies and series you saved" items={data.favoriteMedia} kind="mixed" onAll={() => setView("favorites")} />
      )}
    </div>
  );
}

function MediaRail({
  title,
  subtitle,
  items,
  kind,
  onAll,
}: {
  title: string;
  subtitle: string;
  items: (Movie | Series)[];
  kind: "movie" | "series" | "mixed";
  onAll: () => void;
}) {
  const reveal = useNav((s) => s.reveal);
  const fav = useFavorites();
  if (items.length === 0) return null;
  return (
    <Section title={title} subtitle={subtitle} action={<SectionLink onClick={onAll}>See all</SectionLink>}>
      <Rail label={title}>
        {items.map((m) => {
          const k = kind === "mixed" ? ("seasons" in m ? "series" : "movie") : kind;
          return (
            <PosterCard
              key={m.id}
              id={m.id}
              width={152}
              title={m.title}
              imageUrl={m.posterUrl}
              meta={[m.year, m.genres[0]].filter(Boolean).join(" · ")}
              rating={m.rating}
              progress={"progress" in m ? m.progress : undefined}
              favorite={fav.isFavorite(m)}
              onOpen={() => reveal({ kind: k, id: m.id })}
            />
          );
        })}
      </Rail>
    </Section>
  );
}
