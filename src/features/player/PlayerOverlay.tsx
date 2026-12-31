// Runs in the transparent "player-overlay" window that the backend keeps
// aligned over the native video surface. The tools (quality, favorite, TV,
// settings, sizes) are at the top right; what plays and its controls are in
// one dock at the bottom. Over the app's page the window's title bar lies on
// the picture too, above the tools. Nothing else is drawn over the picture but a bare
// spinner while it waits.
//
// It is a separate OS window, so CSS backdrop blur cannot sample the video:
// the backend puts a native blur exactly under the dock and the tools
// (useBackdrops), which only add one flat tint (`player-dock`).
//
// Every control reflects engine state from `player://state`; controls the
// current stream does not support (capabilities) are not rendered at all.
import { useCallback, useEffect, useRef, useState, type ButtonHTMLAttributes, type ReactNode } from "react";
import { emit, listen } from "@tauri-apps/api/event";
import {
  AlertTriangle,
  ArrowLeft,
  Captions,
  Check,
  Cast,
  ChevronLeft,
  ChevronRight,
  Heart,
  LoaderCircle,
  Maximize,
  Expand,
  Minimize,
  MonitorUp,
  Pause,
  PictureInPicture2,
  Play,
  RefreshCw,
  RotateCcw,
  RotateCw,
  Settings,
  Shrink,
  Tv,
  Undo2,
  Volume1,
  Volume2,
  VolumeX,
  X,
} from "lucide-react";

import type { CastDevice } from "@/bindings/CastDevice";
import type { FavoriteTarget } from "@/bindings/FavoriteTarget";
import type { NowNext } from "@/bindings/NowNext";
import type { PlaybackIssue } from "@/bindings/PlaybackIssue";
import type { PlayerState } from "@/bindings/PlayerState";
import type { AppSettings } from "@/bindings/AppSettings";
import type { SubtitleStyle } from "@/bindings/SubtitleStyle";
import { mainWindow, WindowControls } from "@/app/WindowControls";
import { call } from "@/lib/ipc";
import { loadSettings } from "@/lib/settings";
import { cn } from "@/ui/cn";
import { ChannelLogo } from "@/ui/media";
import { LiveDot } from "@/ui/primitives";
import {
  ASPECTS,
  BUFFER_PROFILES,
  DEINTERLACE,
  formatTime,
  isWaiting,
  PHASE_LABEL,
  qualityBadge,
  sendCommand,
  SPEEDS,
  SUB_BACKGROUNDS,
  SUB_COLORS,
  SUB_SIZES,
  technicalRows,
  timeLeft,
  TONE_MAPPING,
  trackLabel,
} from "./labels";
import { PLAYER_FAVORITE_EVENT, PLAYER_LAYOUT_STATE_EVENT, PLAYER_PIP_EVENT, requestLayout, type PlayerLayout } from "./layout";
import { usePlayerStore } from "./playerStore";
import { boundsSeq } from "./useVideoSurface";

export const PLAYER_STATE_EVENT = "player://state";
export const PLAYER_ISSUE_EVENT = "player://issue";
/** The overlay asks the main window to start the current item again. */
export const PLAYER_RETRY_EVENT = "player://retry";
export { formatTime };

const HIDE_AFTER_MS = 2800;

/**
 * Keyboard shortcuts shared by the overlay and the main window.
 * Returns true when the key was handled.
 */
export function handlePlayerKey(e: KeyboardEvent, s: PlayerState | null): boolean {
  if (e.ctrlKey || e.altKey || e.metaKey) return false;
  const t = e.target as HTMLElement | null;
  if (t && (t.tagName === "INPUT" || t.tagName === "TEXTAREA" || t.isContentEditable) && (t as HTMLInputElement).type !== "range") return false;
  const caps = s?.capabilities;
  switch (e.key) {
    case " ":
    case "k":
      if (!s || s.phase === "idle" || s.phase === "failed") return false;
      void sendCommand({ type: "setPaused", paused: !s.paused });
      return true;
    case "ArrowLeft":
    case "j":
      if (!caps?.seek) return false;
      void sendCommand({ type: "seekRelative", seconds: -10 });
      return true;
    case "ArrowRight":
    case "l":
      if (!caps?.seek) return false;
      void sendCommand({ type: "seekRelative", seconds: 10 });
      return true;
    case "ArrowUp":
    case "ArrowDown": {
      const v = Math.round(s?.volume ?? 0) + (e.key === "ArrowUp" ? 5 : -5);
      void sendCommand({ type: "setVolume", volume: Math.min(100, Math.max(0, v)) });
      return true;
    }
    case "m":
      void sendCommand({ type: "setMute", muted: !(s?.mute ?? false) });
      return true;
    case "f":
      requestLayout("fullscreen");
      return true;
    case "PageUp":
    case "PageDown":
      if (!s?.live) return false;
      requestLayout(e.key === "PageUp" ? "previous" : "next");
      return true;
    default:
      return false;
  }
}

/* ------------------------------------------------------------ building blocks */

/** A flat icon: the panel beneath is the only surface. */
function ControlButton({
  label,
  onClick,
  children,
  large = false,
  active = false,
  expanded,
}: {
  label: string;
  onClick: () => void;
  children: ReactNode;
  large?: boolean;
  active?: boolean;
  expanded?: boolean;
}) {
  return (
    <button
      type="button"
      aria-label={label}
      aria-expanded={expanded}
      title={label}
      onClick={onClick}
      className={cn(
        "pressable focus-ring grid shrink-0 place-items-center rounded-full hover:bg-[rgb(237_234_227/0.12)]",
        large ? "size-11" : "size-9",
        active ? "text-gold" : "text-ink",
      )}
    >
      {children}
    </button>
  );
}

/* ------------------------------------------------------------------ timeline */

const TRACK = "relative w-full overflow-hidden rounded-full bg-[rgb(237_234_227/0.2)] shadow-[inset_0_0_0_1px_rgb(237_234_227/0.14)]";

const clock = (ms: number) => new Date(ms).toLocaleTimeString([], { hour: "2-digit", minute: "2-digit" });

/** What is on a live channel, and next, kept up to date (null: no guide for it). */
function useProgrammes(channelId: number | null): NowNext | null {
  const [found, setFound] = useState<NowNext | null>(null);
  useEffect(() => {
    setFound(null);
    if (channelId === null) return;
    let gone = false;
    const load = () =>
      void call("guide_now_next", { channelIds: [channelId] })
        .then((r) => !gone && setFound(r[0] ?? null))
        .catch(() => undefined);
    load();
    const timer = window.setInterval(load, 30_000);
    return () => {
      gone = true;
      window.clearInterval(timer);
    };
  }, [channelId]);
  return found;
}

/** The time, every ten seconds. */
function useClock(): number {
  const [now, setNow] = useState(Date.now);
  useEffect(() => {
    const timer = window.setInterval(() => setNow(Date.now()), 10_000);
    return () => window.clearInterval(timer);
  }, []);
  return now;
}

/** What the heart stands for (null: not something that can be a favorite). */
function favoriteOf(layout: PlayerLayout): FavoriteTarget | null {
  const item = layout.item;
  return item?.kind === "channel" ? { kind: "channel", id: item.id } : item?.kind === "movie" ? { kind: "movie", id: item.id } : null;
}

/** Whether what plays is a favorite, and how to change it. Read again when the controls come up: the app's lists change it too. */
function useFavorite(target: FavoriteTarget | null, visible: boolean): { on: boolean; toggle: () => void } | null {
  const key = target ? `${target.kind}${target.id}` : null;
  const [state, setState] = useState<{ key: string; on: boolean } | null>(null);
  const kind = target?.kind;
  const id = target?.id;
  useEffect(() => {
    if (!visible || key === null) return;
    let gone = false;
    void call("favorites_list")
      .then((all) => !gone && setState({ key, on: all.some((f) => f.kind === kind && f.id === id) }))
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [visible, key, kind, id]);
  if (!target || key === null) return null;
  const on = state?.key === key && state.on;
  return {
    on,
    toggle: () => {
      setState({ key, on: !on });
      void call("favorite_toggle", { target })
        .then((now) => {
          setState({ key, on: now });
          void emit(PLAYER_FAVORITE_EVENT, { target, on: now });
        })
        .catch(() => setState({ key, on }));
    },
  };
}

/** The playing channel's logo, when it has one. */
function useLogo(channelId: number | null): string | null {
  const [logo, setLogo] = useState<string | null>(null);
  useEffect(() => {
    setLogo(null);
    if (channelId === null) return;
    let gone = false;
    void call("library_channels_by_id", { ids: [channelId] })
      .then((r) => !gone && setLogo(r[0]?.logo ?? null))
      .catch(() => undefined);
    return () => {
      gone = true;
    };
  }, [channelId]);
  return logo;
}

/** Live TV can't be wound: the bar shows how far the programme is, from the guide. */
function LiveTimeline({ programme, slim = false }: { programme: { startMs: number; endMs: number }; slim?: boolean }) {
  const now = useClock();
  const done = Math.min(1, Math.max(0, (now - programme.startMs) / Math.max(1, programme.endMs - programme.startMs)));
  return (
    <div
      role="progressbar"
      aria-label="Programme"
      aria-valuemin={0}
      aria-valuemax={100}
      aria-valuenow={Math.round(done * 100)}
      className="flex h-5 flex-1 items-center"
    >
      <div className={cn(TRACK, slim ? "h-1" : "h-2")}>
        <div className="absolute inset-y-0 left-0 rounded-full bg-gold" style={{ width: `${done * 100}%` }} />
      </div>
    </div>
  );
}

function Scrubber({
  position,
  duration,
  cached,
  onScrub,
  onHover,
  onSeek,
  slim = false,
}: {
  position: number;
  duration: number;
  cached: number;
  onScrub: (t: number | null) => void;
  /** The time under the pointer, for the panel's clock. */
  onHover: (t: number | null) => void;
  onSeek: (t: number) => void;
  /** The small players' thinner bar. */
  slim?: boolean;
}) {
  const ref = useRef<HTMLDivElement>(null);
  const [hover, setHover] = useState<number | null>(null);
  const [drag, setDrag] = useState<number | null>(null);
  const at = (clientX: number) => {
    const r = ref.current?.getBoundingClientRect();
    if (!r || r.width === 0) return 0;
    return Math.min(1, Math.max(0, (clientX - r.left) / r.width)) * duration;
  };
  const shown = drag ?? position;
  const pct = (t: number) => `${duration > 0 ? Math.min(100, (t / duration) * 100) : 0}%`;
  const thick = !slim;
  return (
    <div
      ref={ref}
      role="slider"
      aria-label="Seek"
      aria-valuemin={0}
      aria-valuemax={Math.round(duration)}
      aria-valuenow={Math.round(shown)}
      aria-valuetext={`${formatTime(shown)} of ${formatTime(duration)}`}
      tabIndex={0}
      className="group/scrub relative flex h-5 flex-1 cursor-pointer items-center outline-none"
      onPointerMove={(e) => {
        const t = at(e.clientX);
        setHover(t);
        onHover(t);
        if (drag !== null) {
          setDrag(t);
          onScrub(t);
        }
      }}
      onPointerLeave={() => {
        setHover(null);
        onHover(null);
      }}
      onPointerDown={(e) => {
        e.currentTarget.setPointerCapture(e.pointerId);
        const t = at(e.clientX);
        setDrag(t);
        onScrub(t);
      }}
      onPointerUp={(e) => {
        if (drag === null) return;
        const t = at(e.clientX);
        // Seek first, so the bar moves straight from the drag to the target.
        onSeek(t);
        setDrag(null);
        onScrub(null);
      }}
      onKeyDown={(e) => {
        if (e.key === "ArrowLeft" || e.key === "ArrowRight") {
          e.stopPropagation();
          e.preventDefault();
          void sendCommand({ type: "seekRelative", seconds: e.key === "ArrowLeft" ? -10 : 10 });
        }
      }}
    >
      <div className={cn(TRACK, thick ? "h-2" : "h-1 transition-[height] duration-[var(--duration-base)] group-hover/scrub:h-1.5")}>
        <div className="absolute inset-y-0 left-0 rounded-full bg-[rgb(237_234_227/0.2)]" style={{ width: pct(position + cached) }} />
        <div className="absolute inset-y-0 left-0 rounded-full bg-gold" style={{ width: pct(shown) }} />
      </div>
      <div
        className={cn(
          "pointer-events-none absolute top-1/2 size-3.5 -translate-x-1/2 -translate-y-1/2 rounded-full bg-[#f3efe7] transition-opacity",
          drag !== null || hover !== null ? "opacity-100" : "opacity-0",
        )}
        style={{ left: pct(shown) }}
      />
    </div>
  );
}

/* -------------------------------------------------------------------- volume */

/** `open`: the slider always shows (there is room), rather than on hover. */
function VolumeControl({ s, open }: { s: PlayerState; open: boolean }) {
  const [local, setLocal] = useState<number | null>(null);
  const volume = local ?? Math.round(s.volume ?? 0);
  const muted = s.mute || volume === 0;
  const Icon = muted ? VolumeX : volume < 50 ? Volume1 : Volume2;
  return (
    <div className="group/vol flex items-center">
      <ControlButton label={s.mute ? "Unmute" : "Mute"} onClick={() => void sendCommand({ type: "setMute", muted: !s.mute })}>
        <Icon size={18} />
      </ControlButton>
      <div
        className={cn(
          "overflow-hidden",
          open
            ? "w-24"
            : "w-0 opacity-0 transition-[width,opacity] duration-[var(--duration-slow)] ease-[var(--ease-out)] group-focus-within/vol:w-24 group-focus-within/vol:opacity-100 group-hover/vol:w-24 group-hover/vol:opacity-100",
        )}
      >
        <input
          type="range"
          min={0}
          max={100}
          value={s.mute ? 0 : volume}
          aria-label="Volume"
          onChange={(e) => {
            const v = Number(e.target.value);
            setLocal(v);
            if (s.mute && v > 0) void sendCommand({ type: "setMute", muted: false });
            void sendCommand({ type: "setVolume", volume: v });
          }}
          onPointerUp={() => setLocal(null)}
          onBlur={() => setLocal(null)}
          style={{ "--fill": `${s.mute ? 0 : volume}%` } as React.CSSProperties}
          className="volume mx-1.5 my-1 w-[84px]"
        />
      </div>
    </div>
  );
}

/** On now and how long it lasts, how far it is, and what is next. */
function ProgrammeLine({ programmes, wide }: { programmes: NowNext; wide: boolean }) {
  const { now, next } = programmes;
  const time = useClock();
  if (!now) return null;
  return (
    <div className="flex items-center gap-3 text-xs">
      <span className="min-w-0 truncate" title={now.title}>
        {now.title}
      </span>
      <span className="shrink-0 text-ink/85 tabular-nums">{timeLeft(now.endMs, time)}</span>
      <div className={cn("flex", wide && next ? "w-[26%] shrink-0" : "min-w-12 flex-1")}>
        <LiveTimeline slim programme={now} />
      </div>
      {wide && next && (
        <span className="ml-auto flex min-w-0 shrink items-center gap-2" title={next.title}>
          <span className="shrink-0 text-ink/85 tabular-nums">Next {clock(next.startMs)}</span>
          <span className="truncate">{next.title}</span>
        </span>
      )}
    </div>
  );
}

/* ------------------------------------------------------------------ options */

/** The options: subtitles open above the dock, the rest under the tools. */
type Panel = "cast" | "subtitles" | "settings";

function Chip({ selected, children, ...rest }: { selected: boolean } & ButtonHTMLAttributes<HTMLButtonElement>) {
  return (
    <button
      type="button"
      {...rest}
      className={cn(
        "focus-ring inline-flex h-7 max-w-full shrink-0 items-center gap-1.5 rounded-full px-3 text-xs transition-colors",
        selected ? "bg-[rgb(237_234_227/0.2)] font-semibold text-ink" : "text-ink/85 hover:bg-[rgb(237_234_227/0.1)] hover:text-ink",
      )}
    >
      {children}
    </button>
  );
}

const NO_TRACK = -1;

/** The TVs on the home network, and Windows' wireless displays. */
function CastPanel({ onStarted }: { onStarted: () => void }) {
  const [devices, setDevices] = useState<CastDevice[] | null>(null);
  const [connecting, setConnecting] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const search = useCallback(() => {
    setDevices(null);
    setError(null);
    void call("cast_discover")
      .then(setDevices)
      .catch((e: unknown) => {
        setDevices([]);
        setError(e instanceof Error ? e.message : String(e));
      });
  }, []);
  useEffect(search, [search]);
  const start = (d: CastDevice) => {
    setConnecting(d.name);
    // Once it goes, the controls are the app's (CastBar): these leave with the picture.
    void call("cast_start", { device: d.id })
      .then(onStarted)
      .catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)))
      .finally(() => setConnecting(null));
  };
  return (
    <div className="flex flex-wrap items-center gap-1.5">
      <span role="status" className="mr-2 text-xs text-ink/85">
        {connecting
          ? `Connecting to ${connecting}…`
          : devices === null
            ? "Looking for TVs…"
            : (error ?? (devices.length === 0 ? "No TVs found on your network." : "Play on"))}
      </span>
      {devices?.map((d) => (
        <Chip key={d.id} selected={connecting === d.name} disabled={connecting !== null} title={d.model} onClick={() => start(d)}>
          <Tv size={14} className="shrink-0" /> <span className="truncate">{d.name}</span>
        </Chip>
      ))}
      {devices !== null && connecting === null && (
        <Chip selected={false} onClick={search}>
          <RotateCw size={13} /> Search again
        </Chip>
      )}
      <Chip
        selected={false}
        title="Show this screen on a wireless display (Miracast)"
        onClick={() => void call("cast_wireless_display").catch((e: unknown) => setError(e instanceof Error ? e.message : String(e)))}
      >
        <MonitorUp size={14} /> Wireless display…
      </Chip>
    </div>
  );
}

type Choice<T> = { value: T; label: string; hint?: string; dot?: string };

const MENU_ROW =
  "flex min-h-9 w-full items-center gap-3 rounded-sm px-3 py-1.5 text-left text-sm text-ink outline-none transition-colors hover:bg-[rgb(237_234_227/0.1)] focus-visible:bg-[rgb(237_234_227/0.16)]";

/** A line of the menu that opens a page: its name, and what it is set to. */
function MenuLink({ id, label, value, onOpen }: { id: string; label: string; value?: string | undefined; onOpen: (id: string) => void }) {
  return (
    <button type="button" data-page={id} className={MENU_ROW} onClick={() => onOpen(id)}>
      <span className="shrink-0">{label}</span>
      <span className="ml-auto min-w-0 truncate text-ink/75">{value}</span>
      <ChevronRight size={16} className="-mr-1 shrink-0 text-ink/75" />
    </button>
  );
}

/** One choice per line; the one in use is ticked. */
function Choices<T extends string | number>({
  label,
  options,
  value,
  onChange,
}: {
  label: string;
  options: readonly Choice<T>[];
  value: T;
  onChange: (v: T) => void;
}) {
  return (
    <div role="radiogroup" aria-label={label}>
      {options.map((o) => (
        <button
          key={o.value}
          type="button"
          role="radio"
          aria-checked={o.value === value}
          className={cn(MENU_ROW, o.value === value && "font-semibold")}
          onClick={() => onChange(o.value)}
        >
          {o.dot && <span className="size-3 shrink-0 rounded-full" style={{ background: o.dot }} />}
          <span className="min-w-0 flex-1">
            <span className="block [overflow-wrap:anywhere]">{o.label}</span>
            {o.hint && <span className="block text-xs font-normal text-ink/75">{o.hint}</span>}
          </span>
          {o.value === value && <Check size={16} className="shrink-0 text-gold" />}
        </button>
      ))}
    </div>
  );
}

const MenuLine = () => <div className="mx-3 my-1.5 border-t border-[rgb(237_234_227/0.1)]" />;
const MenuHeading = ({ children }: { children: ReactNode }) => <p className="px-3 pt-1.5 pb-1 text-xs text-ink/75">{children}</p>;
const MenuNote = ({ children }: { children: ReactNode }) => <p className="px-3 pt-1 pb-2 text-xs text-ink/75">{children}</p>;

type Page = { title: string; parent: string; body: ReactNode };

/** A list that fits at a glance; each line opens its own page, with a way back. Escape steps back too. */
function Menu({ main, pages }: { main: (open: (id: string) => void) => ReactNode; pages: (open: (id: string) => void) => Record<string, Page> }) {
  const [id, setId] = useState("main");
  const ref = useRef<HTMLDivElement>(null);
  const from = useRef<string | null>(null);
  // A page can go while it is open (the stream changed): back to the list.
  const page = id === "main" ? undefined : pages(setId)[id];
  const parent = page?.parent;
  const back = useCallback(() => {
    from.current = id;
    setId(parent ?? "main");
  }, [id, parent]);
  useEffect(() => {
    if (id === "main" && !from.current) return;
    const line = from.current && ref.current?.querySelector<HTMLElement>(`[data-page="${from.current}"]`);
    (line || ref.current?.querySelector<HTMLElement>("button"))?.focus({ preventScroll: true });
    from.current = null;
  }, [id]);
  useEffect(() => {
    if (!parent) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape") return;
      e.stopImmediatePropagation();
      back();
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [parent, back]);
  return (
    <div ref={ref} role="group" aria-label={page?.title ?? "Player options"}>
      {page ? (
        <>
          <button type="button" aria-label={`Back from ${page.title}`} className={cn(MENU_ROW, "px-2 font-semibold")} onClick={back}>
            <ChevronLeft size={18} className="shrink-0" /> {page.title}
          </button>
          <MenuLine />
          {page.body}
        </>
      ) : (
        main(setId)
      )}
    </div>
  );
}

const nameOf = <T,>(options: readonly Choice<T>[], value: T) => options.find((o) => o.value === value)?.label;

const SPEED_CHOICES: Choice<number>[] = SPEEDS.map((v) => ({ value: v, label: v === 1 ? "Normal" : `${v}×` }));
const DECODING: Choice<string>[] = [
  { value: "hardware", label: "Hardware", hint: "Uses the graphics card" },
  { value: "software", label: "Software", hint: "Most compatible" },
];
const DYNAMIC_PEAK: Choice<string>[] = [
  { value: "scene", label: "Scene by scene" },
  { value: "fixed", label: "Fixed" },
];
const SUB_POSITIONS: Choice<string>[] = [
  { value: "bottom", label: "Bottom" },
  { value: "raised", label: "Raised" },
];

function SettingsMenu({ s }: { s: PlayerState }) {
  const p = s.picture;
  const caps = s.capabilities;
  const audio = s.tracks.filter((t) => t.kind === "audio").map((t) => ({ value: t.id, label: trackLabel(t) }));
  const playing = s.tracks.find((t) => t.kind === "audio" && t.selected)?.id ?? NO_TRACK;
  const speed = s.speed || 1;
  const decoding = p.hardwareDecoding ? "hardware" : "software";
  const pages = (open: (id: string) => void): Record<string, Page> => ({
    ...(caps.speed && {
      speed: {
        title: "Speed",
        parent: "main",
        body: <Choices label="Speed" options={SPEED_CHOICES} value={speed} onChange={(v) => void sendCommand({ type: "setSpeed", speed: v })} />,
      },
    }),
    ...(caps.audioTracks && {
      audio: {
        title: "Audio",
        parent: "main",
        body: <Choices label="Audio" options={audio} value={playing} onChange={(id) => void sendCommand({ type: "selectAudio", id })} />,
      },
    }),
    ...(caps.video && {
      aspect: {
        title: "Picture size",
        parent: "main",
        body: (
          <Choices label="Picture size" options={ASPECTS} value={p.aspect} onChange={(aspect) => void sendCommand({ type: "setAspect", aspect })} />
        ),
      },
      deinterlace: {
        title: "Deinterlacing",
        parent: "advanced",
        body: (
          <Choices
            label="Deinterlacing"
            options={DEINTERLACE}
            value={p.deinterlace}
            onChange={(mode) => void sendCommand({ type: "setDeinterlace", mode })}
          />
        ),
      },
    }),
    ...(caps.toneMapping && {
      hdr: {
        title: "HDR",
        parent: "main",
        body: (
          <>
            <Choices
              label="HDR"
              options={TONE_MAPPING.map(({ value, label }) => ({ value, label }))}
              value={p.toneMapping}
              onChange={(mode) => void sendCommand({ type: "setToneMapping", mode, dynamicPeak: p.dynamicPeak })}
            />
            <MenuLine />
            <MenuHeading>Brightness</MenuHeading>
            <Choices
              label="HDR brightness"
              options={DYNAMIC_PEAK}
              value={p.dynamicPeak ? "scene" : "fixed"}
              onChange={(v) => void sendCommand({ type: "setToneMapping", mode: p.toneMapping, dynamicPeak: v === "scene" })}
            />
          </>
        ),
      },
    }),
    advanced: {
      title: "Advanced",
      parent: "main",
      body: (
        <>
          {caps.video && <MenuLink id="deinterlace" label="Deinterlacing" value={nameOf(DEINTERLACE, p.deinterlace)} onOpen={open} />}
          <MenuLink id="decoding" label="Decoding" value={nameOf(DECODING, decoding)} onOpen={open} />
          <MenuLink id="buffering" label="Buffering" value={nameOf(BUFFER_PROFILES, p.bufferProfile)} onOpen={open} />
        </>
      ),
    },
    decoding: {
      title: "Decoding",
      parent: "advanced",
      body: (
        <Choices
          label="Decoding"
          options={DECODING}
          value={decoding}
          onChange={(v) => void sendCommand({ type: "setHardwareDecoding", enabled: v === "hardware" })}
        />
      ),
    },
    buffering: {
      title: "Buffering",
      parent: "advanced",
      body: (
        <>
          <Choices
            label="Buffering"
            options={BUFFER_PROFILES}
            value={p.bufferProfile}
            onChange={(profile) => void sendCommand({ type: "setBufferProfile", profile })}
          />
          <MenuNote>Applies from the next channel or title you open.</MenuNote>
        </>
      ),
    },
    details: {
      title: "Stream details",
      parent: "main",
      body: (
        <dl className="px-3 pb-2 text-xs select-text">
          {technicalRows(s).map(([k, v]) => (
            <div key={k} className="grid grid-cols-[88px_1fr] gap-3 py-1">
              <dt className="text-ink/75">{k}</dt>
              <dd className="text-ink tabular-nums [overflow-wrap:anywhere]">{v}</dd>
            </div>
          ))}
        </dl>
      ),
    },
  });
  return (
    <Menu
      pages={pages}
      main={(open) => (
        <>
          {caps.speed && <MenuLink id="speed" label="Speed" value={nameOf(SPEED_CHOICES, speed) ?? `${speed}×`} onOpen={open} />}
          {caps.audioTracks && <MenuLink id="audio" label="Audio" value={nameOf(audio, playing)} onOpen={open} />}
          {caps.video && <MenuLink id="aspect" label="Picture size" value={nameOf(ASPECTS, p.aspect)} onOpen={open} />}
          {caps.toneMapping && <MenuLink id="hdr" label="HDR" value={nameOf(TONE_MAPPING, p.toneMapping)} onOpen={open} />}
          {(caps.speed || caps.audioTracks || caps.video || caps.toneMapping) && <MenuLine />}
          <MenuLink id="advanced" label="Advanced" onOpen={open} />
          <MenuLink id="details" label="Stream details" value={qualityBadge(s) ?? undefined} onOpen={open} />
        </>
      )}
    />
  );
}

/** Subtitle languages to prefer; "auto" follows the preferred language of the settings. */
const SUB_LANGUAGES: Choice<string>[] = [
  { value: "auto", label: "Auto", hint: "Your preferred language" },
  { value: "en", label: "English" },
  { value: "fr", label: "French" },
  { value: "ar", label: "Arabic" },
  { value: "es", label: "Spanish" },
  { value: "de", label: "German" },
  { value: "it", label: "Italian" },
  { value: "pt", label: "Portuguese" },
  { value: "nl", label: "Dutch" },
  { value: "tr", label: "Turkish" },
  { value: "pl", label: "Polish" },
];
/** Subtitle files the player reads. */
const SUB_FILES = ".srt,.ass,.ssa,.vtt,.sub,.smi,.txt";

const message = (e: unknown) => (e instanceof Error ? e.message : String(e)).replace(/^(invalid input|playback error): /, "");

/** Subtitle preferences, kept with the app's settings. */
function useSubtitlePrefs() {
  const [settings, setSettings] = useState<AppSettings | null>(null);
  useEffect(() => {
    let live = true;
    void loadSettings()
      .then((s) => live && setSettings(s))
      .catch(() => undefined);
    return () => {
      live = false;
    };
  }, []);
  const save = (patch: Partial<AppSettings>) => {
    if (!settings) return;
    setSettings({ ...settings, ...patch });
    void call("settings_update", { changes: patch })
      .then(setSettings)
      .catch(() => setSettings(settings));
  };
  return [settings, save] as const;
}

/** A line of the menu that turns something on or off. */
function MenuSwitch({ label, checked, onChange }: { label: string; checked: boolean; onChange: (on: boolean) => void }) {
  return (
    <button type="button" role="switch" aria-checked={checked} className={MENU_ROW} onClick={() => onChange(!checked)}>
      <span className="min-w-0 flex-1">{label}</span>
      <span
        className={cn(
          "grid size-4 shrink-0 place-items-center rounded-[4px] border transition-colors",
          checked ? "border-gold bg-gold text-[#14120e]" : "border-[rgb(237_234_227/0.45)]",
        )}
      >
        {checked && <Check size={12} strokeWidth={3} />}
      </span>
    </button>
  );
}

/** Asks for a web address and loads the subtitles there. */
function SubtitleUrl({ onDone }: { onDone: () => void }) {
  const [url, setUrl] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const load = () => {
    if (!url.trim() || busy) return;
    setBusy(true);
    setError(null);
    call("player_add_subtitle_url", { url: url.trim() })
      .then(onDone)
      .catch((e: unknown) => setError(message(e)))
      .finally(() => setBusy(false));
  };
  return (
    <form
      className="flex flex-col gap-2 px-3 pt-1 pb-2"
      onSubmit={(e) => {
        e.preventDefault();
        load();
      }}
    >
      <input
        autoFocus
        type="url"
        inputMode="url"
        spellCheck={false}
        placeholder="https://…/subtitles.srt"
        aria-label="Subtitle address"
        value={url}
        onChange={(e) => setUrl(e.target.value)}
        className="h-9 w-full rounded-sm border border-[rgb(237_234_227/0.2)] bg-[rgb(0_0_0/0.25)] px-2.5 text-sm text-ink outline-none placeholder:text-ink/50 focus:border-gold"
      />
      {error && (
        <p role="alert" className="text-xs text-[#ffb4a8]">
          {error}
        </p>
      )}
      <button
        type="submit"
        disabled={!url.trim() || busy}
        className="flex h-8 items-center justify-center gap-2 rounded-sm bg-gold text-sm font-semibold text-[#14120e] disabled:opacity-50"
      >
        {busy && <LoaderCircle size={14} className="animate-spin" />} Load
      </button>
    </form>
  );
}

/** The tracks at once, adding subtitles, how they look and when they show one page in. */
function SubtitlesMenu({ s }: { s: PlayerState }) {
  const style = s.picture.subtitleStyle;
  const set = (next: Partial<SubtitleStyle>) => void sendCommand({ type: "setSubtitleStyle", style: { ...style, ...next } });
  const tracks = s.tracks.filter((t) => t.kind === "sub").map((t) => ({ value: t.id, label: trackLabel(t) }));
  const chosen = s.tracks.find((t) => t.kind === "sub" && t.selected)?.id ?? NO_TRACK;
  const [prefs, savePrefs] = useSubtitlePrefs();
  const [status, setStatus] = useState<{ busy: boolean; error: string | null }>({ busy: false, error: null });
  const file = useRef<HTMLInputElement>(null);
  const addFile = (f: File | undefined) => {
    if (!f) return;
    setStatus({ busy: true, error: null });
    f.arrayBuffer()
      .then((buf) => call("player_add_subtitle", { name: f.name, bytes: Array.from(new Uint8Array(buf)) }))
      .then(() => setStatus({ busy: false, error: null }))
      .catch((e: unknown) => setStatus({ busy: false, error: message(e) }));
  };
  const language = prefs?.subtitleLanguage ?? "auto";
  const always = (on: boolean) => {
    savePrefs({ subtitlesAlways: on });
    // On now, for this title too: in the preferred language when it has it.
    if (on && chosen === NO_TRACK && tracks.length) {
      const want = language === "auto" ? prefs?.preferredLanguage : language;
      const subs = s.tracks.filter((t) => t.kind === "sub");
      const pick = (want && subs.find((t) => t.lang?.toLowerCase().startsWith(want))) || subs[0];
      if (pick) void sendCommand({ type: "selectSubtitle", id: pick.id });
    }
  };
  const raised = style.raised ? "raised" : "bottom";
  const colors = SUB_COLORS.map((c) => ({ ...c, dot: c.swatch }));
  const pages = (open: (id: string) => void): Record<string, Page> => ({
    style: {
      title: "Appearance",
      parent: "main",
      body: (
        <>
          <MenuLink id="size" label="Size" value={nameOf(SUB_SIZES, style.size)} onOpen={open} />
          <MenuLink id="color" label="Color" value={nameOf(SUB_COLORS, style.color)} onOpen={open} />
          <MenuLink id="background" label="Background" value={nameOf(SUB_BACKGROUNDS, style.background)} onOpen={open} />
          <MenuLink id="position" label="Position" value={nameOf(SUB_POSITIONS, raised)} onOpen={open} />
        </>
      ),
    },
    size: {
      title: "Size",
      parent: "style",
      body: <Choices label="Size" options={SUB_SIZES} value={style.size} onChange={(size) => set({ size })} />,
    },
    color: {
      title: "Color",
      parent: "style",
      body: <Choices label="Color" options={colors} value={style.color} onChange={(color) => set({ color })} />,
    },
    background: {
      title: "Background",
      parent: "style",
      body: <Choices label="Background" options={SUB_BACKGROUNDS} value={style.background} onChange={(background) => set({ background })} />,
    },
    position: {
      title: "Position",
      parent: "style",
      body: <Choices label="Position" options={SUB_POSITIONS} value={raised} onChange={(v) => set({ raised: v === "raised" })} />,
    },
    url: {
      title: "Load subtitle URL",
      parent: "main",
      body: <SubtitleUrl onDone={() => open("main")} />,
    },
    language: {
      title: "Preferred language",
      parent: "main",
      body: (
        <>
          <Choices
            label="Preferred subtitle language"
            options={SUB_LANGUAGES}
            value={language}
            onChange={(v) => savePrefs({ subtitleLanguage: v === "auto" ? null : v })}
          />
          <MenuNote>Used when subtitles turn on by themselves.</MenuNote>
        </>
      ),
    },
  });
  return (
    <Menu
      pages={pages}
      main={(open) => (
        <>
          {tracks.length ? (
            <Choices
              label="Subtitles"
              options={[{ value: NO_TRACK, label: "Off" }, ...tracks]}
              value={chosen}
              onChange={(id) => void sendCommand({ type: "selectSubtitle", id: id === NO_TRACK ? null : id })}
            />
          ) : (
            // A film may come without any: say so, and offer to add some.
            <MenuNote>This version has no subtitles. Add a file of yours, or another version may have some.</MenuNote>
          )}
          <MenuLine />
          <input
            ref={file}
            type="file"
            accept={SUB_FILES}
            hidden
            onChange={(e) => {
              addFile(e.target.files?.[0]);
              e.target.value = "";
            }}
          />
          <button type="button" className={MENU_ROW} disabled={status.busy} onClick={() => file.current?.click()}>
            <span className="min-w-0 flex-1">Load subtitle file…</span>
            {status.busy && <LoaderCircle size={14} className="shrink-0 animate-spin" />}
          </button>
          {status.error && (
            <p role="alert" className="px-3 pb-1.5 text-xs text-[#ffb4a8]">
              {status.error}
            </p>
          )}
          <MenuLink id="url" label="Load subtitle URL…" onOpen={open} />
          <MenuLine />
          <MenuLink id="style" label="Appearance" onOpen={open} />
          <MenuSwitch label="Always show subtitles when available" checked={!!prefs?.subtitlesAlways} onChange={always} />
          <MenuLink id="language" label="Preferred language" value={nameOf(SUB_LANGUAGES, language)} onOpen={open} />
        </>
      )}
    />
  );
}

/* --------------------------------------------------------------- the overlay */

/**
 * Tells the backend where the bars of controls are, so the native blur sits
 * exactly beneath them (it follows as they change size). Hidden at once when
 * the controls hide. `coming`: they show, or are about to (subtitles leave the
 * dock's place). `extra` names the bars that come and go: the open menu, the
 * title bar. Returns whether the system can blur at all.
 */
function useBackdrops(bars: React.RefObject<HTMLDivElement | null>[], visible: boolean, coming: boolean, extra: string): boolean {
  const [blur, setBlur] = useState(true);
  const refs = useRef(bars);
  useEffect(() => {
    const els = refs.current.flatMap((r) => r.current ?? []);
    if (!coming || !els.length) {
      void call("player_set_dock", { docks: [], covered: 0, seq: boundsSeq() }).catch(() => undefined);
      return;
    }
    let last = "";
    const report = () => {
      const dpr = window.devicePixelRatio;
      const top = els[0]?.getBoundingClientRect().top ?? window.innerHeight;
      const covered = Math.min(1, Math.max(0, 1 - top / window.innerHeight));
      const docks = (visible ? els : []).map((el) => {
        const r = el.getBoundingClientRect();
        return {
          left: Math.max(0, r.left) * dpr,
          right: Math.max(0, window.innerWidth - r.right) * dpr,
          bottom: Math.max(0, window.innerHeight - r.bottom) * dpr,
          height: r.height * dpr,
          radius: (parseFloat(getComputedStyle(el).borderTopLeftRadius) || 0) * dpr,
          viewportWidth: window.innerWidth * dpr,
          viewportHeight: window.innerHeight * dpr,
        };
      });
      const key = JSON.stringify([docks, covered]);
      if (key === last) return;
      last = key;
      void call("player_set_dock", { docks, covered, seq: boundsSeq() })
        .then(setBlur)
        .catch(() => undefined);
    };
    report();
    const ro = new ResizeObserver(report);
    for (const el of els) ro.observe(el);
    window.addEventListener("resize", report);
    return () => {
      ro.disconnect();
      window.removeEventListener("resize", report);
    };
  }, [visible, coming, extra]);
  useEffect(() => () => void call("player_set_dock", { docks: [], covered: 0, seq: boundsSeq() }).catch(() => undefined), []);
  return blur;
}

function useAutoHide(pinned: boolean): boolean {
  const [visible, setVisible] = useState(true);
  const timer = useRef(0);
  const poke = useCallback(() => {
    setVisible(true);
    window.clearTimeout(timer.current);
    timer.current = window.setTimeout(() => setVisible(false), HIDE_AFTER_MS);
  }, []);
  useEffect(() => {
    if (pinned) {
      window.clearTimeout(timer.current);
      setVisible(true);
      return;
    }
    poke();
    const leave = () => {
      window.clearTimeout(timer.current);
      timer.current = window.setTimeout(() => setVisible(false), 500);
    };
    window.addEventListener("pointermove", poke);
    window.addEventListener("pointerdown", poke);
    window.addEventListener("keydown", poke);
    document.documentElement.addEventListener("pointerleave", leave);
    return () => {
      window.clearTimeout(timer.current);
      window.removeEventListener("pointermove", poke);
      window.removeEventListener("pointerdown", poke);
      window.removeEventListener("keydown", poke);
      document.documentElement.removeEventListener("pointerleave", leave);
    };
  }, [pinned, poke]);
  return visible || pinned;
}

/**
 * Just after `size` changed. Learning it (`null` until then) is not a change:
 * the controls of a session's first stream showed, hid and showed again.
 */
function useMoving(size: string | null): boolean {
  const [settled, setSettled] = useState(size);
  if (settled === null && size !== null) setSettled(size);
  useEffect(() => {
    const t = window.setTimeout(() => setSettled(size), 320);
    return () => window.clearTimeout(t);
  }, [size]);
  return settled !== null && settled !== size;
}

/** `flag`, but only once it has stayed true for `ms` (false at once). */
function useSettled(flag: boolean, ms: number): boolean {
  const [settled, setSettled] = useState(false);
  useEffect(() => {
    if (!flag) {
      setSettled(false);
      return;
    }
    const t = window.setTimeout(() => setSettled(true), ms);
    return () => window.clearTimeout(t);
  }, [flag, ms]);
  return flag && settled;
}

/** A short seek or buffering pause shows nothing; only a wait you would notice gets the spinner. */
const WAIT_DELAY_MS = 450;
/** Subtitles leave the place of the controls before these show, or they would blink as they get covered. */
const SUBTITLES_FIRST_MS = 170;
/** Give up holding the bar at a seek target the engine never reports. */
const SEEK_HOLD_MS = 10_000;
/** The controls wait this long at most to be told their layout (they would show in another shape first). */
const LAYOUT_WAIT_MS = 600;

/** How far the title bar pushes the tools down, px. */
const TITLE_ROOM = 64;

/** How much room the controls have: the corner player, a small player in a page, or plenty. */
type Room = "tiny" | "compact" | "wide";
const roomNow = (): Room => (window.innerWidth < 440 ? "tiny" : window.innerWidth < 760 ? "compact" : "wide");

/** Where the picture-in-picture window can be resized from. */
const EDGES: readonly [string, string][] = [
  ["n", "inset-x-3 top-0 h-1.5 cursor-ns-resize"],
  ["s", "inset-x-3 bottom-0 h-1.5 cursor-ns-resize"],
  ["w", "inset-y-3 left-0 w-1.5 cursor-ew-resize"],
  ["e", "inset-y-3 right-0 w-1.5 cursor-ew-resize"],
  ["nw", "top-0 left-0 size-3 cursor-nwse-resize"],
  ["se", "right-0 bottom-0 size-3 cursor-nwse-resize"],
  ["ne", "top-0 right-0 size-3 cursor-nesw-resize"],
  ["sw", "bottom-0 left-0 size-3 cursor-nesw-resize"],
];

export function PlayerOverlay() {
  const { state: s, setState } = usePlayerStore();
  const [issue, setIssue] = useState<PlaybackIssue | null>(null);
  const [layout, setLayout] = useState<PlayerLayout>({ fill: false, fullscreen: false });
  const [scrub, setScrub] = useState<number | null>(null);
  const [preview, setPreview] = useState<number | null>(null);
  /** Where the last seek is going: shown until the engine gets there. */
  const [target, setTarget] = useState<{ t: number; at: number } | null>(null);
  const [panel, setPanel] = useState<Panel | null>(null);
  const panelRef = useRef(panel);
  panelRef.current = panel;
  const dock = useRef<HTMLDivElement>(null);
  const tools = useRef<HTMLDivElement>(null);
  const menu = useRef<HTMLDivElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  /** When the window was last dragged (its release): that is not a click. */
  const dragged = useRef(0);
  const pip = useRef(false);
  pip.current = !!layout.pip;
  const [room, setRoom] = useState<Room>(roomNow);
  useEffect(() => {
    const onResize = () => setRoom(roomNow());
    window.addEventListener("resize", onResize);
    return () => window.removeEventListener("resize", onResize);
  }, []);

  useEffect(() => {
    document.documentElement.dataset["surface"] = "overlay";
    const offPip = listen<boolean>(PLAYER_PIP_EVENT, (e) => setLayout((l) => ({ ...l, pip: e.payload })));
    void call("player_state")
      .then(setState)
      .catch(() => undefined);
    const offState = listen<PlayerState>(PLAYER_STATE_EVENT, (e) => {
      setState(e.payload);
      if (e.payload.phase === "playing" || e.payload.phase === "resolving") setIssue((i) => (i?.status === "failed" ? i : null));
      if (e.payload.phase === "resolving") setIssue(null);
    });
    const offIssue = listen<PlaybackIssue>(PLAYER_ISSUE_EVENT, (e) => setIssue(e.payload));
    // The main window owns the layout (filled / full screen) and reports it.
    const offLayout = listen<PlayerLayout>(PLAYER_LAYOUT_STATE_EVENT, (e) => setLayout(e.payload));
    // Asked only once the answer can be heard.
    void offLayout.then(() => requestLayout("query"));
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        if (panelRef.current) setPanel(null);
        else requestLayout("back");
        return;
      }
      if (handlePlayerKey(e, usePlayerStore.getState().state)) e.preventDefault();
    };
    window.addEventListener("keydown", onKey);
    return () => {
      void offState.then((off) => off());
      void offIssue.then((off) => off());
      void offLayout.then((off) => off());
      void offPip.then((off) => off());
      window.removeEventListener("keydown", onKey);
    };
  }, [setState]);

  const phase = s?.phase ?? "idle";
  const filled = layout.fill || layout.fullscreen;
  const error = issue?.status === "failed" ? issue.message : (layout.error ?? null);
  const failed = phase === "failed" || error !== null;
  // The small players (in the corner, or in a window of their own) are only picture.
  const small = !!layout.mini && !filled ? true : !!layout.pip;
  const tiny = room === "tiny" || small;
  const wide = room === "wide" && !small;
  /** The window's title bar lies on the picture. */
  const titled = !!layout.page && !small;
  const channelId = layout.item?.kind === "channel" ? layout.item.id : null;
  /** Filling the window makes the picture bigger: not a film's, which has all of it. */
  const canFill = channelId !== null && !layout.page;
  /** A channel as it is broadcast: there is one before and one after it. */
  const live = channelId !== null && (s?.live || !!layout.live);
  const programmes = useProgrammes(live ? channelId : null);
  const programme = programmes?.now ?? null;
  const logo = useLogo(channelId);
  const open = tiny ? null : panel;
  const menuHeight = { maxHeight: `max(120px, calc(100vh - ${(wide ? 212 : 172) + (titled ? TITLE_ROOM : 0)}px))` };
  const pinned = !s || open !== null || scrub !== null || failed || phase !== "playing";
  const shown = useAutoHide(pinned);
  // While the picture moves to another size, the controls stay out of the way.
  const told = layout.docked !== undefined;
  const moving = useMoving(told ? `${layout.fill}:${layout.fullscreen}:${!!layout.mini}:${!!layout.pip}:${!!layout.changing}` : null);
  const waited = useSettled(true, LAYOUT_WAIT_MS);
  const coming = shown && (told || waited) && !moving && !layout.changing;
  const subtitled = s?.tracks.some((t) => t.kind === "sub" && t.selected) ?? false;
  const lifted = useSettled(coming, SUBTITLES_FIRST_MS);
  const visible = coming && (lifted || !subtitled);
  const favorite = useFavorite(favoriteOf(layout), visible && !small);
  // Until a stream shows its picture there is only black to blur, and glass
  // could keep showing the stream before it: the bars are plainly tinted then.
  const picture = !!s?.restarted && phase !== "resolving" && phase !== "opening";
  const canBlur = useBackdrops(
    [dock, tools, menu, bar],
    visible && picture && !small,
    coming && !small,
    `${open === "subtitles" && failed ? null : open} ${titled}`,
  );
  const blur = canBlur && picture;
  const caps = s?.capabilities;
  const dur = s?.duration ?? 0;
  const seekTo = useCallback((t: number) => {
    setTarget({ t, at: Date.now() });
    void sendCommand({ type: "seek", seconds: t });
  }, []);
  // Release the target once the engine has arrived (or a new stream started).
  useEffect(() => {
    if (!target) return;
    const arrived = s != null && phase !== "seeking" && phase !== "buffering" && s.position != null && Math.abs(s.position - target.t) < 1.5;
    const gone = !caps?.seek || phase === "resolving" || phase === "opening" || phase === "idle" || phase === "failed";
    if (arrived || gone) {
      setTarget(null);
      return;
    }
    const left = SEEK_HOLD_MS - (Date.now() - target.at);
    const timer = window.setTimeout(() => setTarget(null), Math.max(0, left));
    return () => window.clearTimeout(timer);
  }, [target, s, phase, caps?.seek]);
  const shownPosition = target?.t ?? s?.position ?? 0;
  // Initial opening and reconnecting show at once; seeks and short buffering only if they last.
  const quickWait = (phase === "seeking" || phase === "buffering") && !!s?.restarted;
  const waiting = useSettled(isWaiting(phase) && quickWait, WAIT_DELAY_MS) || (isWaiting(phase) && !quickWait);

  const ended = phase === "ended";
  const togglePause = () => {
    if (!s || phase === "idle" || failed) return;
    if (ended && caps?.seek) {
      void sendCommand({ type: "seek", seconds: 0 }).then(() => sendCommand({ type: "setPaused", paused: false }));
      return;
    }
    void sendCommand({ type: "setPaused", paused: !s.paused });
  };
  /** Back into the app: straight to the backend, so it works whatever the app's page is doing. */
  const backToApp = () =>
    void call("player_set_pip", { on: false, focus: true })
      .then(() => emit(PLAYER_PIP_EVENT, false))
      .catch(() => undefined);
  /** Out of the corner: a channel to the Live TV page, a film to the player. */
  const expand = () => requestLayout(channelId !== null ? "live" : "mini");
  const close = () => {
    requestLayout("close");
    if (!layout.pip) return;
    window.setTimeout(() => {
      if (!pip.current) return;
      void sendCommand({ type: "stop" });
      void call("player_set_pip", { on: false }).catch(() => undefined);
    }, 700);
  };
  const toggle = (p: Panel) => setPanel((now) => (now === p ? null : p));

  const title = s?.title || layout.title || "";
  const status = failed ? (
    PHASE_LABEL.failed
  ) : waiting ? (
    <>
      {phase === "recovering" && issue?.message ? issue.message : `${PHASE_LABEL[phase]}…`}
      {phase === "buffering" && s?.bufferingPercent != null && s.restarted && ` ${s.bufferingPercent}%`}
    </>
  ) : s?.live ? (
    <span className="inline-flex items-center gap-1.5">
      <LiveDot /> {phase === "paused" ? "Paused" : "Live"}
    </span>
  ) : !caps?.seek && s?.position != null ? (
    <span className="tabular-nums">{formatTime(s.position)}</span>
  ) : phase === "paused" || ended ? (
    PHASE_LABEL[phase]
  ) : null;

  const heading = (
    <div className="flex min-w-0 flex-col justify-center leading-tight">
      <span className="truncate text-sm font-semibold">{title}</span>
      {status && (
        <span role="status" className="truncate text-xs text-ink/85">
          {status}
        </span>
      )}
    </div>
  );

  // Nothing to pause when it failed: "Try again" is the one thing to do.
  const transport = failed ? null : (
    <div className="flex shrink-0 items-center gap-1">
      {caps?.seek && (
        <ControlButton label="Back 10 seconds" onClick={() => void sendCommand({ type: "seekRelative", seconds: -10 })}>
          <RotateCcw size={18} />
        </ControlButton>
      )}
      <ControlButton large label={ended ? "Watch again" : s?.paused ? "Play" : "Pause"} onClick={togglePause}>
        {ended ? <RotateCcw size={22} /> : s?.paused ? <Play size={24} fill="currentColor" /> : <Pause size={24} fill="currentColor" />}
      </ControlButton>
      {caps?.seek && (
        <ControlButton label="Forward 10 seconds" onClick={() => void sendCommand({ type: "seekRelative", seconds: 10 })}>
          <RotateCw size={18} />
        </ControlButton>
      )}
    </div>
  );

  const tool = (p: Panel, label: string, icon: ReactNode, on = false) => (
    <ControlButton label={label} active={on || open === p} expanded={open === p} onClick={() => toggle(p)}>
      {icon}
    </ControlButton>
  );
  const subtitleOn = !!s?.tracks.some((t) => t.kind === "sub" && t.selected);
  const badge = s && !failed ? qualityBadge(s) : null;
  const topBar = (
    <div ref={tools} data-blur={blur} className="player-dock flex h-11 items-center px-1.5">
      {s && !tiny && (
        <>
          {badge && <span className="px-2.5 text-xs font-semibold whitespace-nowrap tabular-nums">{badge}</span>}
          {favorite && (
            <ControlButton label={favorite.on ? "Remove from favorites" : "Add to favorites"} active={favorite.on} onClick={favorite.toggle}>
              <Heart size={18} fill={favorite.on ? "currentColor" : "none"} />
            </ControlButton>
          )}
          {tool("cast", "Play on a TV", <Cast size={18} />)}
          {tool("settings", "Player settings", <Settings size={18} />)}
          <ControlButton label="Picture-in-picture (over other apps)" onClick={() => requestLayout("pip")}>
            <PictureInPicture2 size={18} />
          </ControlButton>
          {canFill && (
            <ControlButton
              label={layout.fullscreen ? "Show in window" : layout.fill ? "Restore player size" : "Fill window"}
              onClick={() => requestLayout("fill")}
            >
              {filled ? <Shrink size={17} /> : <Expand size={17} />}
            </ControlButton>
          )}
        </>
      )}
      <ControlButton label={layout.fullscreen ? "Exit full screen" : "Full screen"} onClick={() => requestLayout("fullscreen")}>
        {layout.fullscreen ? <Minimize size={18} /> : <Maximize size={18} />}
      </ControlButton>
      <ControlButton label="Close player" onClick={() => requestLayout("close")}>
        <X size={19} />
      </ControlButton>
    </div>
  );
  const channelTools = live && (
    <div className="flex shrink-0 items-center">
      {!tiny && !failed && (
        <ControlButton label="Reload the channel" onClick={() => void emit(PLAYER_RETRY_EVENT)}>
          <RefreshCw size={16} />
        </ControlButton>
      )}
      <ControlButton label="Previous channel (Page Up)" onClick={() => requestLayout("previous")}>
        <ChevronLeft size={20} />
      </ControlButton>
      <ControlButton label="Next channel (Page Down)" onClick={() => requestLayout("next")}>
        <ChevronRight size={20} />
      </ControlButton>
    </div>
  );
  const sound = (
    <div className="flex shrink-0 items-center">
      {!tiny && !failed && s && (caps?.subtitles || (caps?.video && !s.live)) && tool("subtitles", "Subtitles", <Captions size={18} />, subtitleOn)}
      {s && <VolumeControl s={s} open={wide} />}
    </div>
  );

  if (small) {
    return (
      <div
        className={cn("group relative h-full overflow-hidden text-ink select-none", layout.pip ? "" : "rounded-xl", !shown && "cursor-none")}
        onPointerDown={(e) => {
          if (!layout.pip || e.button !== 0 || (e.target as Element).closest("button,[role=slider]")) return;
          // A press that moves drags the window; one that doesn't is a click.
          const from = { x: e.clientX, y: e.clientY };
          const el = e.currentTarget;
          const onMove = (m: PointerEvent) => {
            if (Math.hypot(m.clientX - from.x, m.clientY - from.y) < 5) return;
            done();
            window.addEventListener("pointerup", () => (dragged.current = Date.now()), { once: true });
            void call("player_pip_drag", {}).catch(() => undefined);
          };
          const done = () => {
            el.removeEventListener("pointermove", onMove);
            window.removeEventListener("pointerup", done);
          };
          el.addEventListener("pointermove", onMove);
          window.addEventListener("pointerup", done);
        }}
        onDoubleClick={(e) => {
          if (!(e.target as Element).closest("button,[role=slider]")) layout.pip ? backToApp() : expand();
        }}
        onClick={(e) => {
          if ((e.target as Element).closest("button,[role=slider]") || e.detail !== 1 || Date.now() - dragged.current < 400) return;
          togglePause();
        }}
      >
        {waiting && !failed && (
          <div aria-hidden className="pointer-events-none absolute inset-0 grid place-items-center">
            <LoaderCircle size={30} strokeWidth={1.5} className="animate-spin drop-shadow-[0_1px_6px_rgb(0_0_0/0.6)]" />
          </div>
        )}
        <div
          className={cn(
            "absolute inset-0 transition-opacity duration-[var(--duration-base)]",
            visible ? "opacity-100" : "pointer-events-none opacity-0",
          )}
        >
          {failed ? (
            <div role="alert" className="absolute inset-0 flex flex-col items-center justify-center gap-2 bg-black/60 px-6 text-center text-xs">
              <span className="line-clamp-3 first-letter:uppercase">{error ?? s?.lastError ?? "The stream could not be played."}</span>
              <Chip selected onClick={() => void emit(PLAYER_RETRY_EVENT)}>
                <RotateCcw size={13} /> Try again
              </Chip>
            </div>
          ) : (
            (s?.paused || ended) && (
              <span className="pointer-events-none absolute inset-0 grid place-items-center">
                <span className="grid size-12 place-items-center rounded-full bg-[rgb(24_24_27/0.72)]">
                  {ended ? <RotateCcw size={20} /> : <Play size={22} fill="currentColor" className="translate-x-px" />}
                </span>
              </span>
            )
          )}
          <div className="absolute top-2.5 right-2.5 flex h-11 items-center gap-1.5 rounded-full bg-[rgb(28_29_31/0.86)] px-1.5">
            <ControlButton
              label={layout.pip ? "Back to TUNR" : channelId !== null ? "Back to Live TV" : "Back to the player"}
              onClick={() => (layout.pip ? backToApp() : expand())}
            >
              {layout.pip ? <Maximize size={18} /> : <Undo2 size={18} />}
            </ControlButton>
            <ControlButton label="Close player" onClick={close}>
              <X size={19} />
            </ControlButton>
          </div>
          {!failed && (caps?.seek || programme || s?.live) && (
            <div className="absolute inset-x-0 bottom-0 flex items-center gap-2.5 bg-gradient-to-t from-black/75 to-transparent px-3.5 pt-8 pb-2 text-xs tabular-nums">
              {caps?.seek ? (
                <>
                  <span>{formatTime(preview ?? scrub ?? shownPosition)}</span>
                  <Scrubber
                    slim
                    position={shownPosition}
                    duration={dur}
                    cached={target ? 0 : (s?.cacheSeconds ?? 0)}
                    onScrub={setScrub}
                    onHover={setPreview}
                    onSeek={seekTo}
                  />
                  <span>{formatTime(dur)}</span>
                </>
              ) : (
                <>
                  <span className="inline-flex items-center gap-1.5">
                    <LiveDot /> Live
                  </span>
                  {programme ? (
                    <>
                      <LiveTimeline slim programme={programme} />
                      <span>{clock(programme.endMs)}</span>
                    </>
                  ) : (
                    <div className={cn(TRACK, "h-1 flex-1")}>
                      <div className="absolute inset-0 bg-gold" />
                    </div>
                  )}
                </>
              )}
            </div>
          )}
        </div>
        {layout.pip &&
          EDGES.map(([edge, className]) => (
            <div
              key={edge}
              className={cn("absolute", className)}
              onPointerDown={(e) => {
                e.stopPropagation();
                void call("player_pip_drag", { edge }).catch(() => undefined);
              }}
              onClick={(e) => e.stopPropagation()}
            />
          ))}
      </div>
    );
  }

  return (
    <div
      className={cn("relative h-full overflow-hidden text-ink select-none", !shown && "cursor-none")}
      onDoubleClick={(e) => {
        if (e.target === e.currentTarget) requestLayout(filled ? "back" : canFill ? "fill" : "fullscreen");
      }}
      onClick={(e) => {
        if (e.target !== e.currentTarget || e.detail !== 1) return;
        if (panel) setPanel(null);
        else togglePause();
      }}
    >
      {waiting && !failed && (
        <div aria-hidden className="pointer-events-none absolute inset-0 grid place-items-center">
          <LoaderCircle size={tiny ? 28 : 44} strokeWidth={1.5} className="animate-spin text-ink drop-shadow-[0_1px_6px_rgb(0_0_0/0.6)]" />
        </div>
      )}

      {/* The window's title bar, where the app's own bar is (Toolbar). */}
      {titled && (
        <header
          ref={bar}
          data-blur={blur}
          className={cn(
            "player-dock absolute inset-x-2.5 top-2.5 flex h-toolbar items-center gap-3 pr-2.5 pl-3 transition-opacity duration-[var(--duration-fast)]",
            visible ? "opacity-100" : "pointer-events-none opacity-0",
          )}
          // Its empty parts move the app's window, and a double-click maximizes it
          // (`data-tauri-drag-region` would move the window of these controls).
          onMouseDown={(e) => {
            if (e.button !== 0 || (e.target as Element).closest("button")) return;
            e.preventDefault();
            const clicks = e.detail;
            if (clicks > 2) return;
            void mainWindow()
              .then((w) => (clicks === 2 ? w.toggleMaximize() : w.startDragging()))
              .catch(() => undefined);
          }}
        >
          <ControlButton label="Back (Esc)" onClick={() => requestLayout("back")}>
            <ArrowLeft size={19} strokeWidth={1.75} />
          </ControlButton>
          <div className="min-w-0 flex-1 truncate text-sm font-semibold">{layout.title || title}</div>
          <WindowControls tooltips={false} />
        </header>
      )}

      {/* The window's top edge, which the picture covers: it still resizes the window. */}
      {titled && (
        <div
          className="absolute inset-x-0 top-0 h-1.5 cursor-ns-resize"
          onMouseDown={(e) => {
            if (e.button !== 0) return;
            e.preventDefault();
            void mainWindow()
              .then(async (w) => (await w.isMaximized()) || w.startResizeDragging("North"))
              .catch(() => undefined);
          }}
        />
      )}

      {/* The tools, and the options they open. */}
      <div
        className={cn(
          "absolute flex flex-col items-end gap-2 transition-opacity duration-[var(--duration-fast)]",
          wide ? "top-5 right-6" : tiny ? "top-2 right-2" : "top-3 right-3",
          visible ? "opacity-100" : "pointer-events-none opacity-0",
        )}
        // Below the title bar.
        style={titled ? { marginTop: TITLE_ROOM } : undefined}
      >
        {topBar}
        {s && open && open !== "subtitles" && (
          <div
            className={cn(
              "player-card min-w-full overflow-y-auto",
              open === "cast" ? "w-[min(520px,calc(100vw-24px))] p-4" : "w-[min(320px,calc(100vw-24px))] p-1.5",
            )}
            // Between the tools and the dock, whatever the window's height.
            ref={menu}
            data-blur={blur}
            style={menuHeight}
          >
            {open === "cast" ? <CastPanel onStarted={() => setPanel(null)} /> : <SettingsMenu s={s} />}
          </div>
        )}
      </div>

      {/* What plays, and its controls. */}
      <div
        ref={dock}
        data-blur={blur}
        className={cn(
          "player-dock absolute mx-auto flex flex-col transition-opacity duration-[var(--duration-fast)]",
          wide ? "inset-x-6 bottom-6 max-w-[1080px] gap-1.5 px-5 py-3" : tiny ? "inset-x-2 bottom-2 px-2 py-1" : "inset-x-3 bottom-3 gap-1 px-3 py-2",
          visible ? "opacity-100" : "pointer-events-none opacity-0",
        )}
      >
        {failed && !tiny ? (
          <div role="alert" className="flex items-center gap-3 py-1">
            <AlertTriangle size={18} className="shrink-0 text-[rgb(240_160_140)]" />
            <p className="min-w-0 flex-1 text-sm text-ink">
              <span className="inline-block first-letter:uppercase">{error ?? s?.lastError ?? "The stream could not be played."}</span>
            </p>
            <Chip selected onClick={() => void emit(PLAYER_RETRY_EVENT)}>
              <RotateCcw size={13} /> Try again
            </Chip>
          </div>
        ) : (
          s &&
          open === "subtitles" && (
            <div
              className="player-card absolute right-0 bottom-full mb-2 w-[min(320px,calc(100vw-24px))] overflow-y-auto p-1.5"
              ref={menu}
              data-blur={blur}
              style={menuHeight}
            >
              <SubtitlesMenu s={s} />
            </div>
          )
        )}
        {caps?.seek && !failed && !tiny && (
          <div className="flex items-center gap-3 text-xs text-ink/85 tabular-nums">
            <span className={cn("min-w-11", preview !== null && "text-gold")}>{formatTime(preview ?? scrub ?? shownPosition)}</span>
            <Scrubber
              position={shownPosition}
              duration={dur}
              cached={target ? 0 : (s?.cacheSeconds ?? 0)}
              onScrub={setScrub}
              onHover={setPreview}
              onSeek={seekTo}
            />
            <span className="min-w-11 text-right">{formatTime(dur)}</span>
          </div>
        )}
        <div className={cn("-mx-1 flex items-center", wide ? "gap-3" : "gap-2")}>
          {transport}
          {wide && logo && <ChannelLogo name={title} url={logo} size={52} />}
          {!tiny && <div className="min-w-0 shrink">{heading}</div>}
          {channelTools}
          <div className="flex-1" />
          {sound}
        </div>
        {programmes && !failed && !tiny && <ProgrammeLine programmes={programmes} wide={wide} />}
      </div>
    </div>
  );
}
