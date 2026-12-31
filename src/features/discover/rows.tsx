// The pieces Home is built from: the rotating banner, collection rows
// (posters, wide resume cards, a numbered top ten), the "Because you watched"
// row with its title switcher, and themed sets shown as cards. All of them
// only ever show items the backend built from the user's own library.
import { memo, useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { useInfiniteQuery } from "@tanstack/react-query";
import { Check, ChevronDown, Info, ListVideo, Play, Plus, Star } from "lucide-react";

import type { Collection } from "@/bindings/Collection";
import type { DiscoverItem } from "@/bindings/DiscoverItem";
import { useNav } from "@/app/navStore";
import { useFavorites } from "@/features/library/catalog";
import { formatRating } from "@/features/library/Identification";
import { playItem } from "@/features/player/play";
import { formatDuration } from "@/lib/format";
import { call } from "@/lib/ipc";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Dialog } from "@/ui/Dialog";
import { imageSrc } from "@/ui/imageSrc";
import { Artwork, ContinueCard, PosterCard, PosterRay } from "@/ui/media";
import { MenuButton, MenuItem } from "@/ui/Popover";
import { ProgressBar } from "@/ui/primitives";
import { Rail, Section } from "@/ui/Section";
import { prioritize } from "./metadata";

export const cardId = (i: DiscoverItem) => `${i.kind === "movie" ? "m" : "s"}${i.id}`;
export const metaLine = (i: DiscoverItem) => [i.year, i.kind === "series" ? "Series" : null].filter(Boolean).join(" · ");

export function useOpen() {
  const reveal = useNav((s) => s.reveal);
  return (i: DiscoverItem) => reveal({ kind: i.kind, id: cardId(i), title: i.title });
}

export function resume(i: DiscoverItem) {
  if (i.play) void playItem(i.play, i.subtitle ? `${i.title} · ${i.subtitle}` : i.title, false);
}

/** Favourite target of a card, for the shared favourites API. */
const favable = (i: DiscoverItem) => ({ id: cardId(i), favorite: i.favorite, ref: i.kind === "movie" ? { movieId: i.id } : { seriesId: i.id } });

/** Asks for the items' metadata once the element scrolls near. */
function usePrioritize(items: DiscoverItem[]) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const el = ref.current;
    if (!el || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting)) {
          prioritize(items.map((i) => ({ kind: i.kind, id: i.id })));
          io.disconnect();
        }
      },
      { rootMargin: "200px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [items]);
  return ref;
}

/* ------------------------------------------------------------------ banner */

/** Why a title is in the banner, from what the backend sent. */
function reason(i: DiscoverItem): string {
  if (i.play) return "Continue watching";
  if (i.rating) return `Top rated in your library`;
  return i.kind === "series" ? "New series in your library" : "New movie in your library";
}

const ROTATE_MS = 9000;

function Slide({ item, active, eager }: { item: DiscoverItem; active: boolean; eager: boolean }) {
  const open = useOpen();
  const fav = useFavorites();
  const saved = fav.isFavorite(favable(item));
  const art = item.backdrop ?? item.poster;
  const facts = [item.year, ...item.genres.slice(0, 2), formatDuration(item.runtimeMin ?? undefined)].filter(Boolean);
  const primary = item.play ? (
    <Button variant="primary" icon={<Play size={15} fill="currentColor" />} onClick={() => resume(item)}>
      Resume
    </Button>
  ) : item.kind === "movie" ? (
    <Button
      variant="primary"
      icon={<Play size={15} fill="currentColor" />}
      onClick={() => void playItem({ kind: "movie", id: item.id }, item.title, false)}
    >
      Play
    </Button>
  ) : (
    <Button variant="primary" icon={<ListVideo size={15} />} onClick={() => open(item)}>
      Episodes
    </Button>
  );

  return (
    <div
      aria-hidden={!active}
      inert={!active}
      className={cn(
        "absolute inset-0 transition-opacity duration-[700ms] ease-[var(--ease-out)]",
        active ? "z-10 opacity-100" : "pointer-events-none opacity-0",
      )}
    >
      {/* Artwork: the backdrop, else the poster blown up into an ambient wash. */}
      <div aria-hidden className="absolute inset-0 overflow-hidden">
        {art && (eager || active) && (
          <img
            src={imageSrc(art)}
            alt=""
            decoding="async"
            className={
              item.backdrop
                ? "absolute inset-0 size-full object-cover object-[center_22%]"
                : "absolute inset-y-0 right-0 h-full w-[75%] scale-110 object-cover opacity-70 blur-[48px] saturate-[1.35]"
            }
            onError={(e) => (e.currentTarget.style.display = "none")}
          />
        )}
        <div className="absolute inset-0 bg-[linear-gradient(90deg,rgb(var(--rgb-bg)/0.97)_0%,rgb(var(--rgb-bg)/0.82)_34%,rgb(var(--rgb-bg)/0.25)_68%,rgb(var(--rgb-bg)/0.1)_100%)]" />
        <div className="absolute inset-x-0 bottom-0 h-[45%] bg-gradient-to-t from-bg via-[rgb(var(--rgb-bg)/0.7)] to-transparent" />
        <div className="absolute inset-x-0 top-0 h-28 bg-gradient-to-b from-[rgb(var(--rgb-bg)/0.6)] to-transparent" />
      </div>

      <div className="relative flex h-full items-center gap-10 px-[var(--page-x)] pt-[var(--page-top)] pb-16">
        <div className="flex max-w-[min(620px,58%)] min-w-0 flex-col max-[900px]:max-w-full">
          <span className="inline-flex items-center gap-2 text-2xs font-semibold tracking-[0.16em] text-gold uppercase">
            <span className="h-px w-6 bg-gold/70" />
            {reason(item)}
          </span>
          {/* The padding is room for g, p and y, which this tight line height would clip. */}
          <h2 className="mt-3 -mb-[0.13em] line-clamp-2 pb-[0.13em] text-[clamp(2rem,4.2vw,3.6rem)] leading-[1.02] font-bold tracking-[-0.03em] text-balance">{item.title}</h2>
          <div className="mt-3 flex flex-wrap items-center gap-x-2 gap-y-1 text-sm text-ink-2">
            {item.rating && (
              <span className="inline-flex items-center gap-1 font-semibold text-gold">
                <Star size={13} fill="currentColor" aria-hidden /> {formatRating(item.rating)}
              </span>
            )}
            {facts.map((f, i) => (
              <span key={i} className="inline-flex items-center gap-2">
                {(i > 0 || item.rating) && <span className="text-ink-4">·</span>}
                {f}
              </span>
            ))}
          </div>
          {item.play && item.subtitle && <div className="mt-1.5 text-sm text-ink-3">{item.subtitle}</div>}
          {item.overview && <p className="mt-4 line-clamp-3 max-w-[60ch] text-[15px] leading-relaxed text-ink-2">{item.overview}</p>}
          {item.cast.length > 0 && <p className="mt-2 truncate text-xs text-ink-3">Starring {item.cast.join(", ")}</p>}
          {item.source && (
            <p className="mt-1 text-xs text-ink-3">
              Ready to stream from <span className="font-semibold text-ink-2">{item.source}</span>
            </p>
          )}
          {item.progress != null && item.play && <ProgressBar value={item.progress} className="mt-4 max-w-72" />}
          <div className="mt-6 flex items-center gap-2.5">
            {primary}
            <Button icon={<Info size={15} />} onClick={() => open(item)} className="glass glass-bar">
              More info
            </Button>
            <IconButton
              label={saved ? "Remove from favorites" : "Add to favorites"}
              onClick={() => fav.toggle(favable(item))}
              className={cn("glass glass-bar rounded-full", saved && "text-gold")}
            >
              {saved ? <Check size={17} /> : <Plus size={17} />}
            </IconButton>
          </div>
        </div>
        {item.poster && (
          <div className="relative ml-auto hidden aspect-[2/3] w-[clamp(170px,15vw,240px)] shrink-0 overflow-hidden rounded-xl border border-[rgb(var(--rgb-ink)/0.16)] shadow-[0_30px_60px_-20px_rgb(0_0_0/0.8)] min-[1100px]:block mr-[6%]">
            <Artwork src={item.poster} seed={cardId(item)} title={item.title} eager={eager} />
          </div>
        )}
      </div>
    </div>
  );
}

/**
 * The large rotating banner at the top of Home. Full-bleed (it
 * runs under the toolbar), advances every few seconds unless the pointer or
 * focus is on it, and never moves on its own when motion is reduced.
 */
export function HeroCarousel({ items }: { items: DiscoverItem[] }) {
  const [index, setIndex] = useState(0);
  const [paused, setPaused] = useState(false);
  const count = items.length;
  const current = Math.min(index, count - 1);
  const go = useCallback((i: number) => setIndex(((i % count) + count) % count), [count]);

  useEffect(() => {
    if (count < 2 || paused) return;
    if (document.documentElement.dataset["motion"] === "reduced") return;
    const t = setTimeout(() => go(current + 1), ROTATE_MS);
    return () => clearTimeout(t);
  }, [current, count, paused, go]);

  if (count === 0) return null;
  return (
    <section
      aria-label="Featured"
      aria-roledescription="carousel"
      onMouseEnter={() => setPaused(true)}
      onMouseLeave={() => setPaused(false)}
      onFocus={() => setPaused(true)}
      onBlur={() => setPaused(false)}
      onKeyDown={(e) => {
        if (e.target !== e.currentTarget) return;
        if (e.key === "ArrowRight") go(current + 1);
        else if (e.key === "ArrowLeft") go(current - 1);
      }}
      className="relative isolate -mx-[var(--page-x)] -mt-[var(--page-top)] h-[clamp(440px,58vh,620px)] overflow-hidden"
    >
      {items.map((item, i) => (
        <Slide key={`${cardId(item)}-${i}`} item={item} active={i === current} eager={i === 0} />
      ))}
      {count > 1 && (
        <div role="tablist" aria-label="Featured titles" className="absolute bottom-7 left-[var(--page-x)] z-20 flex items-center gap-2">
          {items.map((item, i) => (
            <button
              key={i}
              type="button"
              role="tab"
              aria-selected={i === current}
              aria-label={item.title}
              onClick={() => go(i)}
              className={cn(
                "focus-ring h-2 rounded-full transition-[width,background-color] duration-[var(--duration-slow)] ease-[var(--ease-out)]",
                i === current ? "w-9 bg-gold" : "w-2 bg-[rgb(var(--rgb-ink)/0.3)] hover:bg-[rgb(var(--rgb-ink)/0.55)]",
              )}
            />
          ))}
        </div>
      )}
    </section>
  );
}

/* -------------------------------------------------------------------- rows */

function Cards({ c, wide }: { c: Collection; wide: boolean }) {
  const open = useOpen();
  return (
    <Rail label={c.title} itemWidth={wide ? 272 : 152}>
      {c.items.map((i) =>
        wide ? (
          <ContinueCard
            key={cardId(i)}
            id={cardId(i)}
            title={i.title}
            subtitle={i.subtitle ?? metaLine(i)}
            progress={i.progress ?? 0}
            imageUrl={i.backdrop ?? i.poster ?? undefined}
            onOpen={() => (i.play ? resume(i) : open(i))}
          />
        ) : (
          <PosterCard
            key={cardId(i)}
            id={cardId(i)}
            width={152}
            title={i.title}
            imageUrl={i.poster ?? undefined}
            meta={i.subtitle ?? metaLine(i)}
            rating={i.rating?.value}
            progress={i.progress ?? undefined}
            favorite={i.favorite}
            onOpen={() => open(i)}
          />
        ),
      )}
    </Rail>
  );
}

/** Numbered top ten: large outlined ranks behind the posters. */
function Ranked({ c }: { c: Collection }) {
  const open = useOpen();
  return (
    <Rail label={c.title} itemWidth={226}>
      {c.items.slice(0, 10).map((i, n) => (
        <div key={cardId(i)} role="listitem" className="relative flex w-[226px] shrink-0 items-end">
          <span
            aria-hidden
            className="pointer-events-none relative z-0 -mr-5 w-[96px] shrink-0 text-right text-[128px] leading-[0.78] font-black tracking-[-0.08em] text-transparent select-none [-webkit-text-stroke:2px_rgb(var(--rgb-ink)/0.38)]"
          >
            {n + 1}
          </span>
          <button
            type="button"
            onClick={() => open(i)}
            aria-label={`${n + 1}. ${i.title}`}
            data-card
            className="group focus-ring relative z-10 block w-[150px] shrink-0 rounded-lg outline-none"
          >
            <div className="relative aspect-[2/3] overflow-hidden rounded-lg border border-line shadow-2 transition-[transform,border-color] duration-[var(--duration-slow)] ease-[var(--ease-out)] group-hover:-translate-y-0.5 group-hover:border-gold/80">
              <Artwork src={i.poster} seed={cardId(i)} title={i.title} />
              <PosterRay />
              {i.rating && (
                <span className="glass glass-menu absolute right-1.5 bottom-1.5 inline-flex items-center gap-0.5 rounded-full px-1.5 py-0.5 text-2xs font-semibold text-ink tabular-nums">
                  <Star size={10} className="text-gold" fill="currentColor" aria-hidden />
                  {i.rating.value.toFixed(1)}
                </span>
              )}
            </div>
          </button>
        </div>
      ))}
    </Rail>
  );
}

/** One collection. Asks for its items to be identified first once it scrolls into view. */
export const CollectionRow = memo(function CollectionRow({ c, action }: { c: Collection; action?: ReactNode }) {
  const ref = usePrioritize(c.items);
  return (
    <div ref={ref}>
      <Section title={c.title} subtitle={c.subtitle} action={action}>
        {c.layout === "ranked" ? <Ranked c={c} /> : <Cards c={c} wide={c.layout === "wide"} />}
        {c.attribution && <p className="mt-1.5 text-2xs text-ink-4">{c.attribution}</p>}
      </Section>
    </div>
  );
});

const BECAUSE = "Because you watched ";

/** Every "Because you watched …" row as one, with the title it is based on as a switcher. */
export function BecauseRow({ rows }: { rows: Collection[] }) {
  const [id, setId] = useState(rows[0]?.id);
  const c = rows.find((r) => r.id === id) ?? rows[0];
  const ref = usePrioritize(c?.items ?? []);
  if (!c) return null;
  const seed = (r: Collection) => (r.title.startsWith(BECAUSE) ? r.title.slice(BECAUSE.length) : r.title);
  return (
    <div ref={ref}>
      <section>
        <div className="mb-3 flex items-baseline gap-1.5">
          <h2 className="text-lg font-semibold tracking-[-0.01em]">Because you watched</h2>
          {rows.length > 1 ? (
            <MenuButton
              label="Based on"
              trigger={(p) => (
                <button
                  {...p}
                  type="button"
                  className="focus-ring inline-flex items-center gap-1 rounded-sm text-lg font-semibold text-gold hover:text-gold-2"
                >
                  <span className="underline decoration-gold/40 underline-offset-4">{seed(c)}</span>
                  <ChevronDown size={16} aria-hidden />
                </button>
              )}
            >
              {(close) =>
                rows.map((r) => (
                  <MenuItem key={r.id} checked={r.id === c.id} onSelect={() => (setId(r.id), close())}>
                    {seed(r)}
                  </MenuItem>
                ))
              }
            </MenuButton>
          ) : (
            <span className="text-lg font-semibold text-gold">{seed(c)}</span>
          )}
        </div>
        <p className="-mt-2 mb-3 text-xs text-ink-4">{c.subtitle}</p>
        <Cards key={c.id} c={c} wide={false} />
      </section>
    </div>
  );
}

/* -------------------------------------------------------------------- sets */

function SetCard({ c, onOpen }: { c: Collection; onOpen: () => void }) {
  const fan = c.items.filter((i) => i.poster).slice(0, 3);
  return (
    <button
      type="button"
      onClick={onOpen}
      className="panel pressable focus-ring group relative flex h-[132px] items-end overflow-hidden rounded-xl p-5 text-left hover:-translate-y-0.5 hover:border-line-2"
    >
      <div aria-hidden className="absolute inset-0 bg-[radial-gradient(120%_90%_at_100%_0%,rgb(var(--rgb-gold)/0.10),transparent_60%)]" />
      <div className="relative min-w-0 flex-1 pr-36">
        <span className="text-2xs font-semibold tracking-[0.16em] text-gold uppercase">Collection</span>
        <div className="mt-1 truncate text-lg font-semibold">{c.title}</div>
        <div className="truncate text-xs text-ink-3">{c.subtitle}</div>
      </div>
      <div aria-hidden className="absolute top-1/2 right-5 h-[104px] w-32 -translate-y-1/2">
        {fan.map((i, n) => (
          <div
            key={cardId(i)}
            className="absolute top-0 aspect-[2/3] h-full overflow-hidden rounded-md border border-[rgb(var(--rgb-ink)/0.14)] shadow-2 transition-transform duration-[var(--duration-slow)] ease-[var(--ease-out)]"
            style={{ right: n * 30, zIndex: 3 - n, transform: `rotate(${(n - 1) * -6}deg)` }}
          >
            <Artwork src={i.poster} seed={cardId(i)} title={i.title} />
          </div>
        ))}
      </div>
    </button>
  );
}

/** Titles loaded after the ones a set carries. */
const SET_PAGE = 60;

/**
 * Every title of an open set: the ones it carries, then a genre set's others,
 * a page at a time as the list is scrolled to its end.
 */
export function SetTitles({ set, onOpen }: { set: Collection; onOpen: (i: DiscoverItem) => void }) {
  const genre = set.id.startsWith("genre-");
  const more = useInfiniteQuery({
    queryKey: ["discover", "genre", set.id, set.items.length],
    enabled: genre && set.items.length > 0,
    initialPageParam: set.items.length,
    queryFn: ({ pageParam }) => call("discover_genre", { id: set.id, offset: pageParam, limit: SET_PAGE }),
    getNextPageParam: (page, _all, offset) => (page.more ? offset + SET_PAGE : undefined),
  });
  const seen = new Set<string>();
  const items = [...set.items, ...(more.data?.pages.flatMap((p) => p.items) ?? [])].filter((i) => !seen.has(cardId(i)) && !!seen.add(cardId(i)));
  const end = useRef<HTMLDivElement>(null);
  const { hasNextPage, isFetchingNextPage, fetchNextPage } = more;
  useEffect(() => {
    const el = end.current;
    if (!el || !hasNextPage || typeof IntersectionObserver === "undefined") return;
    const io = new IntersectionObserver(
      (entries) => {
        if (entries.some((e) => e.isIntersecting) && !isFetchingNextPage) void fetchNextPage();
      },
      { rootMargin: "400px" },
    );
    io.observe(el);
    return () => io.disconnect();
  }, [hasNextPage, isFetchingNextPage, fetchNextPage]);
  return (
    <>
      <div role="list" className="grid grid-cols-[repeat(auto-fill,minmax(128px,1fr))] gap-x-4 gap-y-5">
        {items.map((i) => (
          <PosterCard
            key={cardId(i)}
            id={cardId(i)}
            title={i.title}
            imageUrl={i.poster ?? undefined}
            meta={metaLine(i)}
            rating={i.rating?.value}
            favorite={i.favorite}
            onOpen={() => onOpen(i)}
          />
        ))}
      </div>
      <div ref={end} aria-hidden className="h-px" />
      {(more.isFetching || more.isError) && (
        <p className="mt-4 text-center text-sm text-ink-3">{more.isError ? "Could not load more titles." : "Loading more titles…"}</p>
      )}
    </>
  );
}

/** Themed sets (genres) as cards; one opens to its titles. */
export function CollectionSets({ sets }: { sets: Collection[] }) {
  const [openId, setOpenId] = useState<string | null>(null);
  const open = useOpen();
  const current = sets.find((s) => s.id === openId) ?? null;
  if (sets.length === 0) return null;
  return (
    <Section title="Collections" subtitle="Your library, grouped by genre">
      <div className="grid grid-cols-[repeat(auto-fill,minmax(300px,1fr))] gap-3.5">
        {sets.map((s) => (
          <SetCard key={s.id} c={s} onOpen={() => setOpenId(s.id)} />
        ))}
      </div>
      <Dialog
        open={current !== null}
        onClose={() => setOpenId(null)}
        size="lg"
        title={current?.title ?? ""}
        {...(current ? { description: current.subtitle } : {})}
      >
        {current && (
          <SetTitles
            set={current}
            onOpen={(i) => {
              setOpenId(null);
              open(i);
            }}
          />
        )}
      </Dialog>
    </Section>
  );
}
