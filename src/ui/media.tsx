// Media presentation components shared by Home, Movies, Series and Favorites.
import { memo, useState, type MouseEvent, type ReactNode } from "react";
import { Heart, Star } from "lucide-react";

import { cn } from "./cn";
import { imageSrc } from "./imageSrc";
import { ProgressBar } from "./primitives";

function hash(s: string): number {
  let h = 2166136261;
  for (let i = 0; i < s.length; i++) h = Math.imul(h ^ s.charCodeAt(i), 16777619);
  return h >>> 0;
}

/**
 * Typographic artwork used when an item has no poster image. Built only from
 * the brand palette: graphite gradient, one soft light (ivory or gold), title.
 */
export const PosterArt = memo(function PosterArt({ seed, title, subtitle }: { seed: string; title: string; subtitle?: string }) {
  const h = hash(seed);
  const x = 15 + (h % 70);
  const y = 8 + ((h >> 8) % 40);
  const angle = 140 + ((h >> 16) % 80);
  const gold = (h >> 4) % 3 === 0;
  const light = gold ? "201 165 106" : "237 234 227";
  const strength = gold ? 0.3 : 0.15;
  const letter = title
    .replace(/^the\s+/i, "")
    .trim()
    .charAt(0)
    .toUpperCase();
  return (
    <div
      aria-hidden
      className="on-picture absolute inset-0 flex flex-col justify-end overflow-hidden p-3"
      style={{
        background: `radial-gradient(90% 55% at ${x}% ${y}%, rgb(${light} / ${strength}), transparent 70%),
          radial-gradient(70% 45% at ${100 - x}% 92%, rgb(var(--rgb-surface) / 0.9), transparent 70%),
          linear-gradient(${angle}deg, #262830, #0b0c10 80%)`,
      }}
    >
      {letter && (
        <span
          className="pointer-events-none absolute -top-[6%] right-[-4%] text-[150px] leading-none font-extrabold text-transparent select-none"
          style={{
            WebkitTextStroke: `1px rgb(${light} / ${gold ? 0.22 : 0.12})`,
          }}
        >
          {letter}
        </span>
      )}
      <span className="absolute inset-x-0 bottom-0 h-1/2 bg-gradient-to-t from-[rgb(var(--rgb-bg)/0.85)] to-transparent" />
      <span className="absolute inset-x-3 top-3 h-px bg-gradient-to-r from-[rgb(var(--rgb-gold)/0.55)] to-transparent" />
      <span className="relative line-clamp-3 pb-px text-[15px] leading-[1.15] font-bold tracking-[-0.01em] text-ink">{title}</span>
      {subtitle && <span className="relative mt-1 text-2xs font-medium text-ink-3">{subtitle}</span>}
    </div>
  );
});

/**
 * Remote artwork: loaded lazily and replaced by the typographic placeholder
 * when it is missing or fails to load (a dead link, an offline CDN). The
 * webview’s HTTP cache keeps images between visits.
 */
export const Artwork = memo(function Artwork({
  src,
  seed,
  title,
  eager = false,
  className,
  sizes,
  srcSet,
}: {
  src?: string | null | undefined;
  seed: string;
  title: string;
  /** Load at once (hero artwork) instead of when scrolled near. */
  eager?: boolean;
  className?: string;
  sizes?: string | undefined;
  srcSet?: string | undefined;
}) {
  // Only a failure is tracked. Posters draw the moment they are decoded, with no
  // per-card load state, animation or re-render: grids mount and unmount cards
  // continuously while scrolling, and any of those would cost frames.
  const [failed, setFailed] = useState<string | null>(null);
  if (!src || failed === src) return <PosterArt seed={seed} title={title} />;
  return (
    <img
      src={imageSrc(src)}
      srcSet={srcSet}
      sizes={sizes}
      alt=""
      loading={eager ? "eager" : "lazy"}
      decoding="async"
      draggable={false}
      onError={() => setFailed(src)}
      className={cn("absolute inset-0 size-full object-cover", className)}
    />
  );
});

/** A ray of light that sweeps across the artwork while its card (`data-card`) is hovered. */
export function PosterRay() {
  return (
    <span aria-hidden className="poster-ray">
      <span />
    </span>
  );
}

/** Poster tile: 2:3 artwork, hover lift + subtle zoom, gold focus ring. */
/**
 * Cards re-render only when what they show changes. Handlers are excluded
 * from the comparison: callers' handlers only close over the item and stable
 * setters, and recreating them every scroll frame would defeat the memo.
 */
function sameCard<P extends object>(a: P, b: P): boolean {
  for (const k of Object.keys({ ...a, ...b }) as (keyof P)[]) {
    if (typeof a[k] === "function" && typeof b[k] === "function") continue;
    if (!Object.is(a[k], b[k])) return false;
  }
  return true;
}

export const PosterCard = memo(PosterCardImpl, sameCard);

function PosterCardImpl({
  id,
  title,
  imageUrl,
  meta,
  rating,
  progress,
  favorite = false,
  badge,
  onOpen,
  onContextMenu,
  width,
}: {
  id: string;
  title: string;
  imageUrl?: string | undefined;
  meta?: string;
  /** Only a rating from a verified match with a licensed source (see `SourcedRating`). */
  rating?: number | undefined;
  progress?: number | undefined;
  favorite?: boolean;
  badge?: ReactNode;
  onOpen: () => void;
  onContextMenu?: (e: MouseEvent) => void;
  width?: number;
}) {
  return (
    <div role="listitem" className="shrink-0" style={width ? { width } : undefined}>
      <button
        type="button"
        onClick={onOpen}
        onContextMenu={onContextMenu}
        data-card
        className="group focus-ring block w-full rounded-lg text-left outline-none"
      >
        {/* The lift and the gold glow animate only transform and opacity: the
            glow is its own layer that fades in, rather than a box-shadow that
            would be repainted (artwork included) on every frame of the hover.
            The hover layers stay `invisible` until hovered: hidden, they add no paint
            chunks, which cut layerization while scrolling a grid by about a fifth. */}
        <div className="relative transition-transform duration-[var(--duration-slow)] ease-[var(--ease-out)] group-hover:-translate-y-0.5">
          <div
            aria-hidden
            className={cn(
              "pointer-events-none invisible absolute inset-0 rounded-lg opacity-0 group-hover:visible",
              "shadow-[0_0_0_1px_rgb(var(--rgb-gold)/0.55),0_10px_28px_-10px_rgb(var(--rgb-gold)/0.35),var(--shadow-2)]",
              "transition-[opacity,visibility] duration-[var(--duration-slow)] ease-[var(--ease-out)] group-hover:opacity-100",
            )}
          />
          <div
            data-art
            className={cn(
              "on-picture relative aspect-[2/3] overflow-hidden rounded-lg border border-line bg-surface shadow-1",
              "transition-[border-color] duration-[var(--duration-slow)] ease-[var(--ease-out)]",
              "group-hover:border-gold/80 group-focus-visible:border-gold/80",
            )}
          >
            <div className="absolute inset-0 transition-transform duration-[600ms] ease-[var(--ease-out)] group-hover:scale-[1.04]">
              <Artwork src={imageUrl} seed={id} title={title} />
            </div>
            <div className="pointer-events-none absolute inset-0 rounded-lg shadow-[inset_0_1px_0_rgb(var(--rgb-ink)/0.08)]" />
            {/* Glass: a sheen over the top of the poster. */}
            <div
              aria-hidden
              className={cn(
                "pointer-events-none invisible absolute inset-0 rounded-lg opacity-0 group-hover:visible",
                "bg-[linear-gradient(160deg,rgb(255_255_255/0.14)_0%,rgb(255_255_255/0.04)_28%,transparent_45%)]",
                "shadow-[inset_0_1px_0_rgb(255_255_255/0.22),inset_0_0_0_1px_rgb(var(--rgb-gold)/0.18)]",
                "transition-[opacity,visibility] duration-[var(--duration-slow)] ease-[var(--ease-out)] group-hover:opacity-100",
              )}
            />
            <PosterRay />
            <div className="absolute top-2 right-2 left-2 flex items-start justify-between gap-1">
              <span>{badge}</span>
              {favorite && (
                <span className="grid size-6 place-items-center rounded-full bg-[rgb(var(--rgb-glass)/0.78)] text-gold shadow-[inset_0_1px_0_rgb(var(--rgb-ink)/0.12),0_2px_6px_rgb(0_0_0/0.35)]">
                  <Heart size={12} fill="currentColor" />
                </span>
              )}
            </div>
            {progress !== undefined && (
              <div className="absolute inset-x-2 bottom-2">
                <ProgressBar value={progress} />
              </div>
            )}
          </div>
        </div>
        <div className="mt-2 px-0.5">
          <div className="truncate text-sm font-semibold text-ink group-hover:text-ink">{title}</div>
          <div className="mt-0.5 flex items-center gap-1.5 text-xs text-ink-3">
            {meta && <span className="truncate">{meta}</span>}
            {rating !== undefined && (
              <span className="ml-auto inline-flex shrink-0 items-center gap-0.5 text-ink-2 tabular-nums">
                <Star size={11} className="text-gold" fill="currentColor" />
                {rating.toFixed(1)}
              </span>
            )}
          </div>
        </div>
      </button>
    </div>
  );
}

/** Channel logo tile, or a monogram when the channel has no logo. */
export function ChannelLogo({ name, url, size = 36 }: { name: string; url?: string | undefined; size?: number }) {
  const initials = name
    .replace(/[^\p{L}\p{N} ]/gu, "")
    .split(" ")
    .filter(Boolean)
    .slice(0, 2)
    .map((w) => w[0])
    .join("")
    .toUpperCase();
  return (
    <span
      className="on-picture grid shrink-0 place-items-center overflow-hidden rounded-sm border border-line bg-[linear-gradient(160deg,#25272e,#14161a)] font-bold text-ink-2 shadow-[inset_0_1px_0_rgb(var(--rgb-ink)/0.06)]"
      style={{ width: size, height: size * 0.72, fontSize: size * 0.3 }}
      aria-hidden
    >
      {url ? <img src={imageSrc(url)} alt="" className="size-full object-contain p-1" loading="lazy" /> : initials}
    </span>
  );
}

/** Wide continue-watching tile (16:9) with progress. */
export const ContinueCard = memo(ContinueCardImpl, sameCard);

function ContinueCardImpl({
  id,
  title,
  subtitle,
  progress,
  imageUrl,
  onOpen,
}: {
  id: string;
  title: string;
  subtitle: string;
  progress: number;
  /** Wide artwork (backdrop or episode still), lazy-loaded. */
  imageUrl?: string | undefined;
  onOpen: () => void;
}) {
  return (
    <div role="listitem" className="w-[272px] shrink-0">
      <button type="button" onClick={onOpen} data-card className="group focus-ring block w-full rounded-lg text-left outline-none">
        <div
          data-art
          className="on-picture relative aspect-video overflow-hidden rounded-lg border border-line shadow-1 transition-[transform,box-shadow] duration-[var(--duration-slow)] ease-[var(--ease-out)] group-hover:-translate-y-0.5 group-hover:shadow-2"
        >
          <div className="absolute inset-0 transition-transform duration-[400ms] group-hover:scale-[1.03]">
            <Artwork src={imageUrl} seed={id + "w"} title="" />
          </div>
          <div className="pointer-events-none absolute inset-0 bg-[linear-gradient(to_top,rgb(var(--rgb-bg)/0.85),transparent_60%)]" />
          <PosterRay />
          <div className="absolute inset-x-3 bottom-3">
            <div className="mb-2 truncate text-base font-bold text-ink drop-shadow">{title}</div>
            <ProgressBar value={progress} />
          </div>
        </div>
        <div className="mt-1.5 truncate px-0.5 text-xs text-ink-3">{subtitle}</div>
      </button>
    </div>
  );
}
