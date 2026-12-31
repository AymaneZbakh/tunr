// Building blocks shared by the movie and series pages: the full-window layer
// over the catalog, the restrained backdrop hero, credits,
// resume actions, the provider version list and the Continue Watching rail.
// Every field shown is one a source gave; nothing is filled in or guessed.
import { useCallback, useEffect, useLayoutEffect, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { ArrowLeft, Check, Film, Play, RotateCcw } from "lucide-react";

import type { Resume } from "@/bindings/Resume";
import type { VariantView } from "@/bindings/VariantView";
import type { ContinueItem } from "@/bindings/ContinueItem";
import { useNav } from "@/app/navStore";
import { ScrollContext } from "@/app/scroll";
import { WindowControls } from "@/app/WindowControls";
import { playerCover, usePlayerStore } from "@/features/player/playerStore";
import { languageName } from "@/lib/languages";
import { useSmoothWheel } from "@/lib/smoothScroll";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { imageSrc } from "@/ui/imageSrc";
import { Artwork, ContinueCard } from "@/ui/media";
import { Badge, Placeholder, ProgressBar } from "@/ui/primitives";
import { Rail, Section } from "@/ui/Section";

/** "1:04:09" / "12:30" from milliseconds. */
export function formatPosition(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const sec = String(s % 60).padStart(2, "0");
  return h ? `${h}:${String(m).padStart(2, "0")}:${sec}` : `${m}:${sec}`;
}

/**
 * A movie's or series' own page, over the whole window: the menu, categories
 * and top bar are covered, and the only way on is the back button (or Esc).
 * The catalog stays mounted underneath, at the same rows, filters and scroll
 * position.
 */
export function DetailLayer({ onBack, children }: { onBack: () => void; children: ReactNode }) {
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  useSmoothWheel(scroller, "y");
  const setDetailOpen = useNav((s) => s.setDetailOpen);
  useLayoutEffect(() => {
    setDetailOpen(true);
    return () => setDetailOpen(false);
  }, [setDetailOpen]);

  // One step back: from the player to this page (it goes on in the corner), then to the catalog.
  const back = useCallback(() => {
    const player = usePlayerStore.getState();
    if (playerCover(player)) player.setMini(true);
    else onBack();
  }, [onBack]);
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      // Menus and dialogs close first.
      if (document.querySelector("[role=dialog],[role=menu],[role=listbox]")) return;
      // So does a player filling the window (it handles its own Esc).
      if (playerCover(usePlayerStore.getState()) === "theater") return;
      back();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [back]);

  return createPortal(
    <div className="fixed inset-0 z-40 animate-fade-in bg-bg">
      <ScrollContext.Provider value={scroller}>
        <div ref={setScroller} data-under-player className="page-scrollbar absolute inset-0 overflow-x-hidden overflow-y-auto">
          <div className="animate-view-in px-[var(--page-x)] pt-[var(--page-top)] pb-12 [--page-top:calc(var(--spacing-toolbar)+12px)] [--page-x:max(2.5rem,calc((100vw-1440px)/2))]">
            {children}
          </div>
        </div>
      </ScrollContext.Provider>
      {/* Doubles as the window's title bar. */}
      <header
        data-tauri-drag-region
        className="absolute inset-x-0 top-0 flex h-toolbar items-center justify-between bg-gradient-to-b from-bg/90 to-transparent px-4"
      >
        <IconButton label="Back (Esc)" onClick={back} className="rounded-full">
          <ArrowLeft size={19} strokeWidth={1.75} />
        </IconButton>
        <WindowControls />
      </header>
    </div>,
    document.body,
  );
}

/**
 * Hero with the source's backdrop across the window, kept quiet: low opacity,
 * faded into the page. Without a backdrop only the house glow shows (no artwork is invented).
 */
export function Hero({
  backdrop,
  poster,
  posterLarge,
  seed,
  title,
  children,
}: {
  backdrop?: string | null | undefined;
  poster?: string | null | undefined;
  /** A larger version of the same poster, for high-density screens. */
  posterLarge?: string | null | undefined;
  seed: string;
  title: string;
  children: ReactNode;
}) {
  return (
    <div className="relative isolate -mx-[var(--page-x)] -mt-[var(--page-top)] overflow-hidden px-[var(--page-x)] pt-[calc(var(--page-top)+1.5rem)] pb-8">
      {backdrop ? (
        <img
          src={imageSrc(backdrop)}
          alt=""
          decoding="async"
          className="absolute inset-0 -z-10 size-full animate-fade-in object-cover object-[center_25%] opacity-40 [mask-image:linear-gradient(to_bottom,black_30%,transparent_100%)]"
        />
      ) : (
        <div className="pointer-events-none absolute -top-40 -left-24 -z-10 size-[34rem] rounded-full bg-[radial-gradient(circle,rgb(var(--rgb-gold)/0.09),transparent_65%)]" />
      )}
      {backdrop && (
        <div className="absolute inset-0 -z-10 bg-[linear-gradient(90deg,rgb(var(--rgb-bg)/0.92)_0%,rgb(var(--rgb-bg)/0.55)_55%,rgb(var(--rgb-bg)/0.2)_100%)]" />
      )}
      <div className="flex gap-10">
        <div className="relative aspect-[2/3] w-[clamp(170px,20vw,300px)] shrink-0 self-start overflow-hidden rounded-lg border border-line shadow-2">
          <Artwork src={poster} srcSet={poster && posterLarge ? `${imageSrc(poster)} 1x, ${imageSrc(posterLarge)} 2x` : undefined} seed={seed} title={title} eager />
        </div>
        <div className="flex min-w-0 flex-1 flex-col">{children}</div>
      </div>
    </div>
  );
}

export function TitleLine({ title, pending }: { title: string; pending: boolean }) {
  return title ? (
    <h1 className="text-[clamp(1.6rem,2.6vw,2.4rem)] leading-tight font-bold tracking-[-0.02em] text-balance">{title}</h1>
  ) : pending ? (
    <Placeholder className="mt-2 mb-1 h-8 w-1/2" />
  ) : null;
}

export function OverviewText({ text, pending, source }: { text?: string | null | undefined; pending: boolean; source?: string | null | undefined }) {
  if (text)
    return (
      <div className="mt-4 max-w-[62ch] animate-fade-in">
        <p className="text-sm leading-relaxed text-ink-2">{text}</p>
        {source && <p className="mt-1 text-2xs text-ink-4">Synopsis from {source}</p>}
      </div>
    );
  if (!pending) return null;
  return (
    <div className="mt-4 flex max-w-[62ch] flex-col gap-2 py-0.5" aria-hidden>
      <Placeholder className="h-3 w-full" />
      <Placeholder className="h-3 w-11/12" />
      <Placeholder className="h-3 w-3/5" />
    </div>
  );
}

/** Director, cast, languages: rows only for what the sources stated. */
export function Credits({ director, cast, languages }: { director?: string | null | undefined; cast: string[]; languages: string[] }) {
  const rows: [string, string][] = [];
  if (director) rows.push(["Director", director]);
  if (cast.length) rows.push(["Cast", cast.join(", ")]);
  if (languages.length) rows.push([languages.length > 1 ? "Languages" : "Language", languages.map((l) => l.toUpperCase()).join(" · ")]);
  if (!rows.length) return null;
  return (
    <dl className="mt-5 grid max-w-[62ch] grid-cols-[auto_1fr] gap-x-5 gap-y-1.5 text-sm">
      {rows.map(([k, v]) => (
        <div key={k} className="contents">
          <dt className="text-ink-4">{k}</dt>
          <dd className="line-clamp-2 text-ink-2">{v}</dd>
        </div>
      ))}
    </dl>
  );
}

export function GenreBadges({ genres }: { genres: string[] }) {
  if (!genres.length) return null;
  return (
    <div className="mb-2 flex flex-wrap gap-1.5">
      {genres.map((g) => (
        <Badge key={g} tone="outline">
          {g}
        </Badge>
      ))}
    </div>
  );
}

/** Main play actions: "Resume from 12:30" + "Play from beginning", or "Play". */
export function PlayActions({
  resume,
  label = "Play",
  disabled,
  onPlay,
  children,
}: {
  resume?: Resume | null | undefined;
  label?: string;
  disabled?: boolean;
  onPlay: (fromStart: boolean) => void;
  children?: ReactNode;
}) {
  return (
    <div className="mt-6 flex flex-wrap items-center gap-2">
      {resume ? (
        <>
          <Button variant="primary" icon={<Play size={14} fill="currentColor" />} disabled={disabled} onClick={() => onPlay(false)}>
            Resume from {formatPosition(resume.positionMs)}
          </Button>
          <Button icon={<RotateCcw size={14} />} disabled={disabled} onClick={() => onPlay(true)}>
            Play from beginning
          </Button>
        </>
      ) : (
        <Button variant="primary" icon={<Play size={14} fill="currentColor" />} disabled={disabled} onClick={() => onPlay(false)}>
          {label}
        </Button>
      )}
      {children}
    </div>
  );
}

export function ResumeBar({ resume }: { resume?: Resume | null | undefined }) {
  if (!resume?.durationMs) return null;
  const value = Math.min(1, resume.positionMs / resume.durationMs);
  return (
    <div className="mt-4 flex max-w-[360px] items-center gap-3">
      <ProgressBar value={value} className="flex-1" />
      <span className="text-xs text-ink-3 tabular-nums">{formatPosition(resume.durationMs - resume.positionMs)} left</span>
    </div>
  );
}

/** A version's picture quality: the short mark on its tile, and in words. */
function quality(q: string | null | undefined): { mark: string; words: string } | null {
  switch (q?.toLowerCase()) {
    case undefined:
    case "":
      return null;
    case "8k":
      return { mark: "8K", words: "Ultra HD 8K" };
    case "4k":
    case "uhd":
    case "2160p":
      return { mark: "4K", words: "Ultra HD" };
    case "fhd":
    case "1080p":
      return { mark: "FHD", words: "Full HD" };
    case "hd":
    case "720p":
      return { mark: "HD", words: "HD" };
    case "sd":
      return { mark: "SD", words: "Standard" };
    default:
      return { mark: q?.toUpperCase() ?? "", words: q?.toUpperCase() ?? "" };
  }
}

/**
 * Every provider version, each a card that can be chosen or played. What a
 * card says is what the source's listing states (its naming and file
 * extension); what it does not state is left out, never guessed.
 */
export function VersionList({
  versions,
  selected,
  onSelect,
  onPlay,
}: {
  versions: VariantView[];
  /** The version the play buttons use; null = the best one (first). */
  selected: number | null;
  onSelect: (id: number | null) => void;
  onPlay: (id: number) => void;
}) {
  if (versions.length === 0) return null;
  const chosen = selected ?? versions[0]?.id;
  return (
    <Section title="Versions" subtitle={versions.length > 1 ? `${versions.length} versions · choose the one to play` : "As listed by the source"}>
      <div role="radiogroup" aria-label="Versions" className="grid gap-3 sm:grid-cols-2">
        {versions.map((v, i) => {
          const active = v.id === chosen;
          const q = quality(v.quality);
          const language = v.language ? languageName(v.language) : null;
          // Without a stated quality, the tile shows the file format instead.
          const format = v.container?.toUpperCase() ?? null;
          const mark = q?.mark ?? format;
          return (
            <div
              key={v.id}
              role="radio"
              aria-checked={active}
              tabIndex={0}
              onClick={() => onSelect(i === 0 && selected === null ? null : v.id)}
              onKeyDown={(e) => {
                if (e.key === "Enter" || e.key === " ") {
                  e.preventDefault();
                  onSelect(v.id);
                }
              }}
              className={cn(
                "focus-ring group/version panel relative flex cursor-pointer items-center gap-3.5 rounded-xl p-3 pr-3.5 transition-[border-color,background-color,box-shadow] duration-[var(--duration-base)]",
                // Over the panel's own edge and fill, which would otherwise win.
                active ? "!border-gold-line !bg-[rgb(var(--rgb-gold)/0.08)]" : "hover:!border-line-2 hover:!bg-[rgb(var(--rgb-ink)/0.04)]",
              )}
            >
              {/* The picture quality, readable at a glance. */}
              <span
                className={cn(
                  "grid h-12 w-14 shrink-0 place-items-center rounded-lg border text-sm font-bold tracking-wide",
                  "border-line-2 bg-[rgb(var(--rgb-ink)/0.05)]",
                  mark ? "text-ink" : "text-ink-3",
                  active && "!border-gold-line !bg-[rgb(var(--rgb-gold)/0.1)] !text-gold",
                )}
                title={q?.words ?? (format ? `${format} file` : undefined)}
              >
                {mark ?? <Film size={18} strokeWidth={1.75} />}
              </span>
              <span className="min-w-0 flex-1">
                <span className="flex min-w-0 items-center gap-2">
                  <span className="truncate text-sm font-semibold text-ink">{language ?? q?.words ?? v.source}</span>
                  {v.container && q && (
                    <span className="shrink-0 rounded-sm border border-line px-1.5 py-px text-2xs font-medium tracking-wide text-ink-3 uppercase">{v.container}</span>
                  )}
                  {i === 0 && <Badge tone="gold">Best match</Badge>}
                </span>
                <span className="mt-0.5 block truncate text-xs text-ink-3">
                  {(language || q) && v.source}
                  {(language || q) && v.name && <span className="text-ink-4"> · </span>}
                  <span className="text-ink-4" title={v.name}>
                    {v.name}
                  </span>
                </span>
              </span>
              <span className="flex shrink-0 items-center gap-2">
                <span
                  aria-hidden
                  className={cn(
                    "grid size-5 place-items-center rounded-full border transition-colors",
                    active ? "border-gold bg-gold text-bg" : "border-line-2 text-transparent group-hover/version:border-ink-4",
                  )}
                >
                  <Check size={12} strokeWidth={3} />
                </span>
                <Button
                  size="sm"
                  variant={active ? "primary" : "secondary"}
                  icon={<Play size={12} fill="currentColor" />}
                  aria-label={`Play the ${v.source} version`}
                  onClick={(e) => {
                    e.stopPropagation();
                    onPlay(v.id);
                  }}
                >
                  Play
                </Button>
              </span>
            </div>
          );
        })}
      </div>
    </Section>
  );
}

/** Continue Watching for one section; hidden when there is nothing to resume. */
export function ContinueRail({ items, onOpen }: { items: ContinueItem[] | undefined; onOpen: (item: ContinueItem) => void }) {
  if (!items?.length) return null;
  return (
    <Section title="Continue watching" subtitle="Pick up where you stopped">
      <Rail label="Continue watching" itemWidth={272}>
        {items.map((c) => (
          <ContinueCard
            key={`${c.kind}${c.id}`}
            id={`${c.kind}${c.id}`}
            title={c.title}
            subtitle={c.subtitle ?? (c.durationMs ? `${formatPosition(c.durationMs - c.positionMs)} left` : `Stopped at ${formatPosition(c.positionMs)}`)}
            progress={c.progress ?? 0}
            imageUrl={c.still ?? c.backdrop ?? undefined}
            onOpen={() => onOpen(c)}
          />
        ))}
      </Rail>
    </Section>
  );
}
