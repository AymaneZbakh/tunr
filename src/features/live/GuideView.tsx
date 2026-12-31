// Programme guide: a horizontal timeline (one local day) or a Now/Next list.
// Rows are virtualized vertically and programme blocks horizontally: only
// what is on screen (plus a margin) is in the DOM, whatever the guide's size.
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type KeyboardEvent, type MouseEvent } from "react";
import { useVirtualizer } from "@tanstack/react-virtual";
import { Bell, Heart, History } from "lucide-react";

import type { Channel } from "@/features/library/types";
import { formatClock } from "@/lib/format";
import { smoothScroller, useSmoothWheel } from "@/lib/smoothScroll";
import { cn } from "@/ui/cn";
import { ChannelLogo } from "@/ui/media";
import { LiveDot, ProgressBar } from "@/ui/primitives";
import { DAY, HOUR, progressOf, type GuideProgram, type NowNextView } from "./liveData";

export const GUIDE_ROW = 60;
const RULER = 34;
const CHANNEL_COL = 264;
/** Hours the timeline shows across its width (the zoom). */
export const GUIDE_HOURS = [2, 4, 6, 8, 10, 12] as const;
export type GuideHours = (typeof GUIDE_HOURS)[number];
/** Narrowest scale, so short programmes stay clickable on small windows. */
const MIN_PX_PER_MIN = 1.5;
const px = (ms: number, scale: number) => (ms / 60_000) * scale;
/** Rendered beyond each edge of the viewport while scrolling sideways. */
const H_MARGIN = 900;

export type GuideMode = "timeline" | "nownext";

export interface GuideSelection {
  channelId: string;
  /** Programme start (stable across refreshes and preview data). */
  start: number;
}

export interface GuideViewProps {
  mode: GuideMode;
  channels: Channel[];
  day: number;
  now: number;
  programsOf: (c: Channel) => GuideProgram[];
  nowNext: (c: Channel) => NowNextView;
  selection: GuideSelection | null;
  playingId: string | null;
  onSelect: (c: Channel, p: GuideProgram | null) => void;
  /** Enter / double click: watch the channel (now) or open the programme (later). */
  onActivate: (c: Channel, p: GuideProgram | null) => void;
  onToggleReminder: (c: Channel, p: GuideProgram) => void;
  onContextMenu: (c: Channel, e: MouseEvent) => void;
  onEndReached: () => void;
  onRangeChange: (first: number, last: number) => void;
  /** Bumped by "Now": scroll the timeline to the current time. */
  jumpToNow: number;
  /** Hours visible across the timeline. */
  hours: GuideHours;
  isFavorite: (c: Channel) => boolean;
  onToggleFavorite: (c: Channel) => void;
}

function findAt(list: GuideProgram[], t: number): GuideProgram | null {
  return list.find((p) => p.start <= t && p.end > t) ?? list.find((p) => p.start >= t) ?? list[list.length - 1] ?? null;
}

export function GuideView(props: GuideViewProps) {
  const { mode, channels, day, now, programsOf, nowNext, selection, onSelect, onActivate, onToggleReminder, onEndReached, onRangeChange, jumpToNow, hours } = props;
  const scroller = useRef<HTMLDivElement>(null);
  useSmoothWheel(scroller, "y");
  const [view, setView] = useState({ left: 0, width: 1200 });
  const scale = Math.max(MIN_PX_PER_MIN, (view.width - CHANNEL_COL) / (hours * 60));
  const virtual = useVirtualizer({
    count: channels.length,
    getScrollElement: () => scroller.current,
    estimateSize: () => GUIDE_ROW,
    paddingStart: RULER,
    // Rows scrolled into view must clear the sticky time ruler.
    scrollPaddingStart: RULER,
    overscan: 6,
    useFlushSync: false,
    scrollToFn: (offset, { adjustments = 0 }, instance) => {
      const el = instance.scrollElement;
      if (el) smoothScroller(el).to(el.scrollLeft, offset + adjustments);
    },
  });
  const items = virtual.getVirtualItems();
  const first = items[0]?.index ?? 0;
  const last = items[items.length - 1]?.index ?? 0;
  useEffect(() => {
    if (last >= channels.length - 30) onEndReached();
  }, [last, channels.length, onEndReached]);
  useEffect(() => onRangeChange(first, last), [first, last, onRangeChange]);

  // Horizontal window: which programme blocks to render.
  useEffect(() => {
    const el = scroller.current;
    if (!el) return;
    let frame = 0;
    const read = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => setView((v) => (Math.abs(v.left - el.scrollLeft) < 120 && v.width === el.clientWidth ? v : { left: el.scrollLeft, width: el.clientWidth })));
    };
    read();
    el.addEventListener("scroll", read, { passive: true });
    const ro = new ResizeObserver(read);
    ro.observe(el);
    return () => {
      cancelAnimationFrame(frame);
      el.removeEventListener("scroll", read);
      ro.disconnect();
    };
  }, [mode]);
  const fromMs = day + ((view.left - H_MARGIN) / scale) * 60_000;
  const toMs = day + ((view.left + view.width + H_MARGIN) / scale) * 60_000;

  // Open on the current time (today) and keep the time of day when changing day.
  const opened = useRef(false);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || mode !== "timeline") return;
    if (!opened.current || jumpToNow > 0) {
      const target = now >= day && now < day + DAY ? px(now - day, scale) - 30 * scale : px(8 * HOUR, scale);
      if (opened.current) smoothScroller(el).to(Math.max(0, target), el.scrollTop);
      else el.scrollLeft = Math.max(0, target);
      opened.current = true;
    }
    // `now` is read once per jump, not tracked.
  }, [mode, jumpToNow, day]);

  // Zooming keeps the time at the left edge where it was.
  const lastScale = useRef(scale);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (!el || lastScale.current === scale) return;
    el.scrollLeft = (el.scrollLeft / lastScale.current) * scale;
    lastScale.current = scale;
  }, [scale]);

  const selectedIndex = selection ? channels.findIndex((c) => c.id === selection.channelId) : -1;
  useEffect(() => {
    if (selectedIndex >= 0) virtual.scrollToIndex(selectedIndex, { align: "auto", behavior: "smooth" });
  }, [selectedIndex, virtual]);

  const reveal = useCallback(
    (p: GuideProgram) => {
      const el = scroller.current;
      if (!el || mode !== "timeline") return;
      const x0 = px(Math.max(p.start, day) - day, scale);
      const x1 = px(Math.min(p.end, day + DAY) - day, scale);
      const visible = el.clientWidth - CHANNEL_COL;
      if (x0 < el.scrollLeft) smoothScroller(el).to(Math.max(0, x0 - 40), el.scrollTop);
      else if (x1 > el.scrollLeft + visible) smoothScroller(el).to(Math.max(0, Math.min(x0 - 40, x1 - visible + 40)), el.scrollTop);
    },
    [mode, day, scale],
  );

  const onKeyDown = (e: KeyboardEvent) => {
    const row = channels[Math.max(0, selectedIndex)];
    if (!row) return;
    const list = mode === "timeline" ? programsOf(row).filter((p) => p.end > day && p.start < day + DAY) : [nowNext(row).now, nowNext(row).next].filter((p): p is GuideProgram => !!p);
    const current = selection ? list.find((p) => p.start === selection.start) ?? null : null;
    const refTime = current ? Math.max(current.start, day) + 60_000 : now;
    const vertical = { ArrowDown: 1, ArrowUp: -1, PageDown: 10, PageUp: -10 }[e.key];
    if (vertical !== undefined) {
      e.preventDefault();
      const next = channels[Math.min(channels.length - 1, Math.max(0, (selectedIndex < 0 ? 0 : selectedIndex) + vertical))];
      if (!next) return;
      const nextList = mode === "timeline" ? programsOf(next) : [nowNext(next).now, nowNext(next).next].filter((p): p is GuideProgram => !!p);
      const p = mode === "timeline" ? findAt(nextList, refTime) : (nextList.find((x) => x.start === current?.start) ?? nextList[current && list.indexOf(current) === 1 ? 1 : 0] ?? null);
      onSelect(next, p);
      if (p) reveal(p);
      return;
    }
    if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
      e.preventDefault();
      const i = current ? list.indexOf(current) : -1;
      const p = current ? list[i + (e.key === "ArrowRight" ? 1 : -1)] : findAt(list, now);
      if (p) {
        onSelect(row, p);
        reveal(p);
      }
      return;
    }
    if (e.key === "Enter") {
      e.preventDefault();
      onActivate(row, current);
    } else if (e.key.toLowerCase() === "r" && current && !e.ctrlKey) {
      e.preventDefault();
      if (current.start > now) onToggleReminder(row, current);
    } else if (e.key === "Home") {
      e.preventDefault();
      const p = findAt(list, now);
      onSelect(row, p);
      if (p) reveal(p);
    }
  };

  const width = mode === "timeline" ? CHANNEL_COL + px(DAY, scale) : undefined;
  const nowX = now >= day && now < day + DAY ? CHANNEL_COL + px(now - day, scale) : null;

  return (
    <div
      ref={scroller}
      tabIndex={0}
      role="grid"
      aria-label={mode === "timeline" ? "Programme guide" : "On now and next"}
      aria-rowcount={channels.length}
      onKeyDown={onKeyDown}
      className="relative min-h-0 flex-1 overflow-auto outline-none [overflow-anchor:none] focus-visible:shadow-[inset_0_0_0_1px_var(--color-gold-line)]"
    >
      <div className="relative" style={{ height: virtual.getTotalSize(), width }}>
        {mode === "timeline" ? <TimeRuler day={day} view={view} nowX={nowX} scale={scale} /> : <NowNextHeader />}
        {mode === "timeline" && nowX !== null && (
          <div aria-hidden className="pointer-events-none absolute z-[3] w-0.5 -translate-x-1/2 bg-gold shadow-[0_0_10px_rgb(var(--rgb-gold)/0.7)]" style={{ left: nowX, top: RULER - 6, bottom: 0 }} />
        )}
        {items.map((r) => {
          const c = channels[r.index];
          if (!c) return null;
          const selectedStart = selection?.channelId === c.id ? selection.start : null;
          return (
            <div
              key={c.id}
              role="row"
              aria-rowindex={r.index + 1}
              onContextMenu={(e) => props.onContextMenu(c, e)}
              className="absolute inset-x-0 flex border-b border-line"
              style={{ top: r.start, height: GUIDE_ROW }}
            >
              <ChannelCell
                channel={c}
                playing={props.playingId === c.id}
                selected={selection?.channelId === c.id}
                favorite={props.isFavorite(c)}
                onToggleFavorite={props.onToggleFavorite}
                onClick={() => {
                  onSelect(c, null);
                  onActivate(c, null);
                }}
              />
              {mode === "timeline" ? (
                <TimelineRow
                  channel={c}
                  programs={programsOf(c)}
                  day={day}
                  fromMs={fromMs}
                  toMs={toMs}
                  now={now}
                  scale={scale}
                  selectedStart={selectedStart}
                  onSelect={onSelect}
                  onActivate={onActivate}
                />
              ) : (
                <NowNextRow channel={c} guide={nowNext(c)} now={now} selectedStart={selectedStart} onSelect={onSelect} onActivate={onActivate} />
              )}
            </div>
          );
        })}
      </div>
    </div>
  );
}

function TimeRuler({ day, view, nowX, scale }: { day: number; view: { left: number; width: number }; nowX: number | null; scale: number }) {
  // Half-hour ticks; hours labelled (and half hours too when there is room).
  const slot = 30 * scale;
  const firstSlot = Math.max(0, Math.floor((view.left - H_MARGIN) / slot));
  const lastSlot = Math.min(48, Math.ceil((view.left + view.width + H_MARGIN) / slot));
  const marks: number[] = [];
  for (let s = firstSlot; s < lastSlot; s++) marks.push(s);
  const labelHalves = slot >= 70;
  return (
    <div className="sticky top-0 z-[4] flex border-b border-line bg-surface/95 backdrop-blur" style={{ width: CHANNEL_COL + px(DAY, scale), height: RULER }}>
      <div className="sticky left-0 z-[2] flex shrink-0 items-center border-r border-line bg-surface px-4 text-2xs font-semibold text-ink-4" style={{ width: CHANNEL_COL }}>
        Channels
      </div>
      <div className="relative flex-1">
        {marks.map((s) => {
          const hour = s % 2 === 0;
          return (
            <div key={s} className="absolute top-0 bottom-0" style={{ left: s * slot }}>
              <span className={cn("absolute bottom-0 left-0 w-px bg-line-2", hour ? "h-2.5" : "h-1.5")} />
              {(hour || labelHalves) && (
                <span className={cn("absolute top-1/2 left-2 -translate-y-1/2 text-2xs whitespace-nowrap tabular-nums", hour ? "font-semibold text-ink-2" : "text-ink-4")}>
                  {formatClock(day + s * 30 * 60_000)}
                </span>
              )}
            </div>
          );
        })}
        {nowX !== null && (
          <div className="absolute top-1 z-[1] -translate-x-1/2 rounded-sm bg-gold px-1.5 text-2xs leading-4 font-semibold text-bg tabular-nums" style={{ left: nowX - CHANNEL_COL }}>
            {formatClock(Date.now())}
          </div>
        )}
      </div>
    </div>
  );
}

function NowNextHeader() {
  return (
    <div className="sticky top-0 z-[4] flex items-center border-b border-line bg-surface/95 text-2xs font-semibold text-ink-4 backdrop-blur" style={{ height: RULER }}>
      <div className="shrink-0 px-4" style={{ width: CHANNEL_COL }}>
        Channels
      </div>
      <div className="flex-[1.2] px-3">On now</div>
      <div className="flex-1 px-3">Next</div>
    </div>
  );
}

const ChannelCell = memo(function ChannelCell({
  channel: c,
  playing,
  selected,
  favorite,
  onToggleFavorite,
  onClick,
}: {
  channel: Channel;
  playing: boolean;
  selected: boolean;
  favorite: boolean;
  onToggleFavorite: (c: Channel) => void;
  /** Selects the channel and plays it. */
  onClick: () => void;
}) {
  return (
    <div
      role="rowheader"
      onClick={onClick}
      className={cn(
        "group sticky left-0 z-[2] flex shrink-0 cursor-default items-center gap-3 border-r border-line bg-surface pr-2 pl-3 transition-colors",
        selected ? "bg-surface-2" : "hover:bg-[color-mix(in_srgb,var(--color-surface-2)_60%,var(--color-surface))]",
      )}
      style={{ width: CHANNEL_COL }}
    >
      {playing && <span className="absolute top-2 bottom-2 left-0 w-[3px] rounded-r-full bg-gold" />}
      <ChannelLogo name={c.name} url={c.logoUrl} size={32} />
      <div className="min-w-0 flex-1">
        <div className={cn("truncate text-xs font-semibold", playing ? "text-gold" : "text-ink")}>{c.name}</div>
        {c.number ? <div className="text-2xs text-ink-4 tabular-nums">{c.number}</div> : null}
      </div>
      {c.catchup && <History size={14} className="shrink-0 text-gold/80" aria-label="Catch-up available" />}
      <button
        type="button"
        tabIndex={-1}
        aria-label={favorite ? `Remove ${c.name} from favorites` : `Add ${c.name} to favorites`}
        onClick={(e) => {
          e.stopPropagation();
          onToggleFavorite(c);
        }}
        className={cn(
          "grid size-7 shrink-0 place-items-center rounded-full transition-colors",
          favorite ? "text-gold" : "text-ink-4 opacity-0 group-hover:opacity-100 hover:text-ink",
        )}
      >
        <Heart size={14} fill={favorite ? "currentColor" : "none"} />
      </button>
    </div>
  );
});

const TimelineRow = memo(function TimelineRow({
  channel,
  programs,
  day,
  fromMs,
  toMs,
  now,
  scale,
  selectedStart,
  onSelect,
  onActivate,
}: {
  channel: Channel;
  programs: GuideProgram[];
  day: number;
  fromMs: number;
  toMs: number;
  now: number;
  scale: number;
  selectedStart: number | null;
  onSelect: (c: Channel, p: GuideProgram | null) => void;
  onActivate: (c: Channel, p: GuideProgram | null) => void;
}) {
  const shown = useMemo(() => programs.filter((p) => p.end > Math.max(day, fromMs) && p.start < Math.min(day + DAY, toMs)), [programs, day, fromMs, toMs]);
  return (
    <div role="presentation" className="relative flex-1">
      {programs.length === 0 && (
        <div className="sticky flex h-full w-[360px] items-center px-3 text-2xs text-ink-4" style={{ left: CHANNEL_COL }}>
          No guide data for this channel
        </div>
      )}
      {shown.map((p) => {
        const left = px(Math.max(p.start, day) - day, scale);
        const right = px(Math.min(p.end, day + DAY) - day, scale);
        const airing = p.start <= now && p.end > now;
        const past = p.end <= now;
        const selected = selectedStart === p.start;
        return (
          <button
            key={p.start}
            type="button"
            role="gridcell"
            tabIndex={-1}
            aria-selected={selected}
            aria-label={`${p.title}, ${formatClock(p.start)} to ${formatClock(p.end)}`}
            title={`${p.title}\n${formatClock(p.start)} – ${formatClock(p.end)}`}
            onClick={() => onSelect(channel, p)}
            onDoubleClick={() => onActivate(channel, p)}
            className={cn(
              "absolute top-0 bottom-0 flex min-w-0 flex-col justify-center overflow-hidden border-r border-line px-2.5 text-left transition-colors duration-[var(--duration-fast)]",
              airing ? "bg-surface-2 hover:bg-surface-3" : past ? "bg-transparent hover:bg-surface-2/60" : "bg-surface/60 hover:bg-surface-2",
              selected && "z-[1] bg-surface-3 shadow-[inset_0_0_0_1px_var(--color-gold)]",
            )}
            style={{ left, width: Math.max(2, right - left) }}
          >
            <span className="flex min-w-0 items-center gap-1">
              {p.start < day && <span className="shrink-0 text-2xs text-ink-4">◂</span>}
              {p.reminder && <Bell size={10} className="shrink-0 text-gold" aria-label="Reminder set" />}
              {p.catchup && <History size={10} className="shrink-0 text-gold/80" aria-label="Catch-up" />}
              <span className={cn("truncate text-xs font-semibold", past ? "text-ink-3" : "text-ink")}>{p.title}</span>
            </span>
            {right - left > 70 && (
              <span className={cn("truncate text-2xs tabular-nums text-ink-3")}>
                {formatClock(p.start)} – {formatClock(p.end)}
              </span>
            )}
          </button>
        );
      })}
    </div>
  );
});

const NowNextRow = memo(function NowNextRow({
  channel,
  guide,
  now,
  selectedStart,
  onSelect,
  onActivate,
}: {
  channel: Channel;
  guide: NowNextView;
  now: number;
  selectedStart: number | null;
  onSelect: (c: Channel, p: GuideProgram | null) => void;
  onActivate: (c: Channel, p: GuideProgram | null) => void;
}) {
  const cell = (p: GuideProgram | null, isNow: boolean) =>
    p ? (
      <button
        type="button"
        role="gridcell"
        tabIndex={-1}
        aria-selected={selectedStart === p.start}
        onClick={() => onSelect(channel, p)}
        onDoubleClick={() => onActivate(channel, p)}
        className={cn(
          "m-1 flex min-w-0 flex-col justify-center rounded-md border px-2.5 text-left transition-colors",
          isNow ? "flex-[1.2] border-gold-line/50 bg-gold-soft/40 hover:bg-gold-soft/60" : "flex-1 border-line bg-surface-2/60 hover:bg-surface-3",
          selectedStart === p.start && "border-gold shadow-[0_0_0_1px_var(--color-gold)]",
        )}
      >
        <span className="flex min-w-0 items-center gap-1.5">
          {isNow && <LiveDot />}
          {p.reminder && <Bell size={10} className="shrink-0 text-gold" aria-label="Reminder set" />}
          {p.catchup && <History size={10} className="shrink-0 text-ink-3" aria-label="Catch-up" />}
          <span className="truncate text-xs font-medium text-ink">{p.title}</span>
          <span className="ml-auto shrink-0 text-2xs text-ink-4 tabular-nums">
            {formatClock(p.start)} – {formatClock(p.end)}
          </span>
        </span>
        {isNow && <ProgressBar value={progressOf(p, now)} className="mt-1" />}
      </button>
    ) : (
      <div className={cn("m-1 flex items-center px-2.5 text-2xs text-ink-4", isNow ? "flex-[1.2]" : "flex-1")}>{isNow ? "No programme listed now" : ""}</div>
    );
  return (
    <div role="presentation" className="flex min-w-0 flex-1">
      {cell(guide.now, true)}
      {cell(guide.next, false)}
    </div>
  );
});
