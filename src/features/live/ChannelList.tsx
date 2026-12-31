// Virtualized channel list: logo, name, favourite, what is on now (with
// progress) and next, and how many versions the channel has. Only rows on
// screen exist in the DOM; their guide data is fetched block by block.
import { memo, useEffect, useRef, type KeyboardEvent, type MouseEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { GripVertical, Heart, History, Layers } from "lucide-react";

import type { Channel } from "@/features/library/types";
import { formatClock } from "@/lib/format";
import { smoothScroller, useSmoothWheel } from "@/lib/smoothScroll";
import { cn } from "@/ui/cn";
import { HoverSlide } from "@/ui/HoverSlide";
import { ChannelLogo } from "@/ui/media";
import { Badge, LiveDot, ProgressBar } from "@/ui/primitives";
import { progressOf, type NowNextView } from "./liveData";

export const ROW_HEIGHT = 64;

export interface ChannelListProps {
  channels: Channel[];
  now: number;
  selectedId: string | null;
  playingId: string | null;
  isFavorite: (c: Channel) => boolean;
  nowNext: (c: Channel) => NowNextView;
  onSelect: (c: Channel) => void;
  onPlay: (c: Channel) => void;
  onToggleFavorite: (c: Channel) => void;
  onEndReached: () => void;
  onRangeChange: (first: number, last: number) => void;
  onContextMenu: (c: Channel, e: MouseEvent) => void;
  /** Favourites in the user's order: rows can be moved (drag, or Alt+↑/↓). */
  onMove?: ((from: number, to: number) => void) | undefined;
}

export function ChannelList({
  channels,
  now,
  selectedId,
  playingId,
  isFavorite,
  nowNext,
  onSelect,
  onPlay,
  onToggleFavorite,
  onEndReached,
  onRangeChange,
  onContextMenu,
  onMove,
}: ChannelListProps) {
  const scroller = useRef<HTMLDivElement>(null);
  const drag = useRef<number | null>(null);
  useSmoothWheel(scroller, "y");
  const virtual = useVirtualizer({
    count: channels.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => ROW_HEIGHT,
    overscan: 6,
    useFlushSync: false,
    scrollToFn: (offset, { adjustments = 0 }, instance) => {
      const el = instance.scrollElement;
      if (el) smoothScroller(el).to(el.scrollLeft, offset + adjustments);
    },
  });
  const selectedIndex = channels.findIndex((c) => c.id === selectedId);
  const items = virtual.getVirtualItems();
  const first = items[0]?.index ?? 0;
  const last = items[items.length - 1]?.index ?? 0;
  useEffect(() => {
    if (last >= channels.length - 30) onEndReached();
  }, [last, channels.length, onEndReached]);
  useEffect(() => onRangeChange(first, last), [first, last, onRangeChange]);
  useEffect(() => {
    if (selectedIndex >= 0) virtual.scrollToIndex(selectedIndex, { align: "auto", behavior: "smooth" });
  }, [selectedIndex, virtual]);

  const onKeyDown = (e: KeyboardEvent) => {
    if (onMove && e.altKey && (e.key === "ArrowUp" || e.key === "ArrowDown") && selectedIndex >= 0) {
      e.preventDefault();
      const to = selectedIndex + (e.key === "ArrowUp" ? -1 : 1);
      if (to >= 0 && to < channels.length) onMove(selectedIndex, to);
      return;
    }
    const step = { ArrowDown: 1, ArrowUp: -1, PageDown: 10, PageUp: -10 }[e.key];
    if (step !== undefined) {
      e.preventDefault();
      const next = channels[Math.min(channels.length - 1, Math.max(0, (selectedIndex < 0 ? 0 : selectedIndex) + step))];
      if (next) onSelect(next);
    } else if (e.key === "Home" || e.key === "End") {
      e.preventDefault();
      const c = e.key === "Home" ? channels[0] : channels[channels.length - 1];
      if (c) onSelect(c);
    } else if (e.key === "Enter") {
      e.preventDefault();
      const c = channels[selectedIndex];
      if (c) onPlay(c);
    } else if (e.key.toLowerCase() === "f" && !e.ctrlKey && !e.metaKey) {
      e.preventDefault();
      const c = channels[selectedIndex];
      if (c) onToggleFavorite(c);
    }
  };

  return (
    <div
      ref={scroller}
      tabIndex={0}
      role="listbox"
      aria-label="Channels"
      aria-activedescendant={selectedId ? `ch-row-${selectedId}` : undefined}
      onKeyDown={onKeyDown}
      className="min-h-0 flex-1 overflow-y-auto outline-none focus-visible:shadow-[inset_0_0_0_1px_var(--color-gold-line)]"
    >
      <div className="relative will-change-transform" style={{ height: virtual.getTotalSize() }}>
        <HoverSlide selector='[role="option"]' className="bg-[rgb(var(--rgb-ink)/0.035)]" />
        {items.map((row) => {
          const c = channels[row.index];
          if (!c) return null;
          const selected = c.id === selectedId;
          return (
            <div
              key={c.id}
              id={`ch-row-${c.id}`}
              role="option"
              aria-selected={selected}
              draggable={!!onMove}
              onDragStart={() => (drag.current = row.index)}
              onDragOver={(e) => onMove && drag.current !== null && e.preventDefault()}
              onDrop={() => {
                if (onMove && drag.current !== null && drag.current !== row.index) onMove(drag.current, row.index);
                drag.current = null;
              }}
              onClick={() => {
                onSelect(c);
                onPlay(c);
              }}
              onContextMenu={(e) => onContextMenu(c, e)}
              className={cn(
                // Fixed-size rows: contain them so a row mounting while scrolling
                // lays out and paints only itself.
                "group absolute inset-x-0 flex cursor-default items-center gap-3 px-4 [contain:strict]",
                "transition-colors duration-[var(--duration-fast)]",
                selected && "bg-[rgb(var(--rgb-ink)/0.065)]",
              )}
              style={{ top: row.start, height: ROW_HEIGHT }}
            >
              <ChannelRowContent
                channel={c}
                now={now}
                selected={selected}
                playing={c.id === playingId}
                favorite={isFavorite(c)}
                guide={nowNext(c)}
                movable={!!onMove}
                onToggleFavorite={onToggleFavorite}
              />
            </div>
          );
        })}
      </div>
    </div>
  );
}

/** Row body, memoized so scrolling only repositions rows instead of re-rendering them. */
const ChannelRowContent = memo(
  function ChannelRowContent({
    channel: c,
    now,
    selected,
    playing,
    favorite,
    guide,
    movable,
    onToggleFavorite,
  }: {
    channel: Channel;
    now: number;
    selected: boolean;
    playing: boolean;
    favorite: boolean;
    guide: NowNextView;
    movable: boolean;
    onToggleFavorite: (c: Channel) => void;
  }) {
    const { now: on, next } = guide;
    const versions = c.ref?.variants ?? 1;
    return (
      <>
        {(selected || playing) && <span className={cn("absolute top-2 bottom-2 left-0 w-[3px] rounded-r-full", playing ? "bg-gold" : "bg-ink-4")} />}
        {movable && <GripVertical size={14} className="-ml-2 shrink-0 cursor-grab text-ink-4 opacity-0 group-hover:opacity-100" aria-hidden />}
        <span className={cn("w-8 shrink-0 text-right text-xs tabular-nums", playing ? "text-gold" : "text-ink-4")}>{c.number || ""}</span>
        <ChannelLogo name={c.name} url={c.logoUrl} size={38} />
        <div className="w-[168px] min-w-0 shrink-0 max-[1280px]:w-[132px]">
          <div className="flex items-center gap-1.5">
            {playing && <LiveDot />}
            <span className={cn("truncate text-sm font-semibold", playing ? "text-gold" : "text-ink")}>{c.name}</span>
          </div>
          <div className="mt-1 flex items-center gap-1">
            {c.quality && <Badge tone="outline">{c.quality}</Badge>}
            {versions > 1 && (
              <span title={`${versions} versions of this channel`} className="inline-flex items-center gap-0.5 text-2xs text-ink-4">
                <Layers size={11} /> {versions}
              </span>
            )}
            {c.catchup && (
              <span title="Catch-up available on this channel" className="text-ink-4">
                <History size={11} />
              </span>
            )}
          </div>
        </div>
        <div className="min-w-0 flex-[1.3]">
          {on ? (
            <>
              <div className="flex items-baseline justify-between gap-3">
                <span className="truncate text-sm text-ink-2">{on.title}</span>
                <span className="shrink-0 text-2xs text-ink-4 tabular-nums">
                  {formatClock(on.start)} – {formatClock(on.end)}
                </span>
              </div>
              <ProgressBar value={progressOf(on, now)} className="mt-1.5" />
            </>
          ) : (
            <span className="text-xs text-ink-4">{c.ref?.epgId || c.programs.length ? "No programme listed now" : "No guide for this channel"}</span>
          )}
        </div>
        <div className="min-w-0 flex-1 max-[1180px]:hidden">
          {next && (
            <>
              <div className="text-2xs font-semibold text-ink-4 tabular-nums">Next · {formatClock(next.start)}</div>
              <div className="truncate text-xs text-ink-3">{next.title}</div>
            </>
          )}
        </div>
        <button
          type="button"
          tabIndex={-1}
          aria-label={favorite ? `Remove ${c.name} from favorites` : `Add ${c.name} to favorites`}
          onClick={(e) => {
            e.stopPropagation();
            onToggleFavorite(c);
          }}
          className={cn(
            "pressable grid size-7 shrink-0 place-items-center rounded-full",
            favorite ? "text-gold" : "text-ink-4 opacity-0 group-hover:opacity-100 hover:text-ink-2",
          )}
        >
          <Heart size={14} fill={favorite ? "currentColor" : "none"} />
        </button>
      </>
    );
  },
  (a, b) =>
    a.channel === b.channel &&
    a.now === b.now &&
    a.selected === b.selected &&
    a.playing === b.playing &&
    a.favorite === b.favorite &&
    a.movable === b.movable &&
    a.onToggleFavorite === b.onToggleFavorite &&
    a.guide.now === b.guide.now &&
    a.guide.next === b.guide.next,
);
