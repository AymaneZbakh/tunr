// Plain-language labels for player state and settings, shared by the main
// window and the overlay window.
import type { AspectMode } from "@/bindings/AspectMode";
import type { BufferProfile } from "@/bindings/BufferProfile";
import type { DeinterlaceMode } from "@/bindings/DeinterlaceMode";
import type { Phase } from "@/bindings/Phase";
import type { PlayerCommand } from "@/bindings/PlayerCommand";
import type { PlayerState } from "@/bindings/PlayerState";
import type { SubtitleBackground } from "@/bindings/SubtitleBackground";
import type { SubtitleColor } from "@/bindings/SubtitleColor";
import type { SubtitleSize } from "@/bindings/SubtitleSize";
import type { ToneMapping } from "@/bindings/ToneMapping";
import type { Track } from "@/bindings/Track";
import { call } from "@/lib/ipc";

export function sendCommand(command: PlayerCommand): Promise<void> {
  return call("player_command", { command }).then(
    () => undefined,
    (e: unknown) => console.error("player command failed", e),
  );
}

export function formatTime(seconds: number | null | undefined): string {
  if (seconds == null || !Number.isFinite(seconds)) return "--:--";
  const s = Math.max(0, Math.floor(seconds));
  const h = Math.floor(s / 3600);
  const m = Math.floor((s % 3600) / 60);
  const ss = String(s % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

export const PHASE_LABEL: Record<Phase, string> = {
  idle: "Stopped",
  resolving: "Finding the stream",
  opening: "Opening",
  buffering: "Buffering",
  playing: "Playing",
  paused: "Paused",
  seeking: "Seeking",
  recovering: "Reconnecting",
  ended: "Finished",
  failed: "Could not play",
};

/** Phases where the picture is not moving because the player is waiting. */
export function isWaiting(phase: Phase | undefined): boolean {
  return phase === "resolving" || phase === "opening" || phase === "buffering" || phase === "seeking" || phase === "recovering";
}

export const ASPECTS: { value: AspectMode; label: string }[] = [
  { value: "auto", label: "Original" },
  { value: "ratio16x9", label: "16:9" },
  { value: "ratio4x3", label: "4:3" },
  { value: "ratio21x9", label: "21:9 cinema" },
  { value: "fill", label: "Fill (crop edges)" },
  { value: "stretch", label: "Stretch" },
];

export const DEINTERLACE: { value: DeinterlaceMode; label: string }[] = [
  { value: "auto", label: "Automatic" },
  { value: "on", label: "Always" },
  { value: "off", label: "Off" },
];

export const TONE_MAPPING: { value: ToneMapping; label: string; hint: string }[] = [
  { value: "auto", label: "Automatic", hint: "Engine default" },
  { value: "balanced", label: "Balanced", hint: "BT.2390" },
  { value: "detailed", label: "Detailed highlights", hint: "Spline" },
  { value: "clip", label: "Bright", hint: "Clips highlights" },
];

export const BUFFER_PROFILES: { value: BufferProfile; label: string; hint: string }[] = [
  { value: "automatic", label: "Automatic", hint: "Chosen per stream" },
  { value: "lowLatency", label: "Low latency", hint: "Fast channel opening" },
  { value: "balanced", label: "Balanced", hint: "Steady live TV" },
  { value: "stableConnection", label: "Stable connection", hint: "Deep buffer, fewer stalls" },
];

export const SUB_SIZES: { value: SubtitleSize; label: string }[] = [
  { value: "small", label: "Small" },
  { value: "medium", label: "Medium" },
  { value: "large", label: "Large" },
  { value: "extraLarge", label: "Extra large" },
];

export const SUB_COLORS: { value: SubtitleColor; label: string; swatch: string }[] = [
  { value: "white", label: "White", swatch: "#FFFFFF" },
  { value: "yellow", label: "Yellow", swatch: "#FFE45C" },
  { value: "champagne", label: "Champagne", swatch: "#EAD7AE" },
];

export const SUB_BACKGROUNDS: { value: SubtitleBackground; label: string }[] = [
  { value: "outline", label: "Outline" },
  { value: "shadow", label: "Shadow" },
  { value: "box", label: "Dark box" },
];

export const SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;

const LANGUAGE: Record<string, string> = {
  en: "English", eng: "English", fr: "French", fre: "French", fra: "French", de: "German", ger: "German", deu: "German",
  es: "Spanish", spa: "Spanish", it: "Italian", ita: "Italian", pt: "Portuguese", por: "Portuguese", nl: "Dutch", dut: "Dutch",
  nld: "Dutch", ar: "Arabic", ara: "Arabic", tr: "Turkish", tur: "Turkish", pl: "Polish", pol: "Polish", ja: "Japanese",
  jpn: "Japanese", ru: "Russian", rus: "Russian", zh: "Chinese", chi: "Chinese", zho: "Chinese", und: "Unknown",
};

function channelLabel(n: number | null): string | null {
  if (n == null) return null;
  if (n === 1) return "Mono";
  if (n === 2) return "Stereo";
  if (n === 6) return "5.1";
  if (n === 8) return "7.1";
  return `${n} ch`;
}

/** "French · 5.1 · AC3", falling back to the track number. */
export function trackLabel(t: Track): string {
  const lang = t.lang ? (LANGUAGE[t.lang.toLowerCase()] ?? t.lang.toUpperCase()) : null;
  // "French (France)" already says French.
  const main = t.title && t.title !== lang ? (lang && !t.title.toLowerCase().startsWith(lang.toLowerCase()) ? `${lang} · ${t.title}` : t.title) : (lang ?? `Track ${t.id}`);
  const extra = [t.kind === "audio" ? channelLabel(t.channels) : null, t.forced ? "Forced" : null, t.external ? "External" : null].filter(Boolean);
  return extra.length ? `${main} · ${extra.join(" · ")}` : main;
}

export function formatBitrate(bps: number | null | undefined): string | null {
  if (bps == null || !Number.isFinite(bps) || bps <= 0) return null;
  return bps >= 1_000_000 ? `${(bps / 1_000_000).toFixed(1)} Mb/s` : `${Math.round(bps / 1000)} kb/s`;
}

/** Rows for the technical information panel; only what the engine reported. */
/** "FHD · 50 FPS": what the stream really is, in a glance (null until it is known). */
export function qualityBadge(s: Pick<PlayerState, "videoWidth" | "videoHeight" | "videoFps">): string | null {
  if (!s.videoWidth || !s.videoHeight) return null;
  // Either side counts: a widescreen film is short for its definition.
  const at = (w: number, h: number) => (s.videoWidth ?? 0) >= w || (s.videoHeight ?? 0) >= h;
  const size = at(3200, 1800) ? "4K" : at(1800, 1000) ? "FHD" : at(1200, 700) ? "HD" : "SD";
  return s.videoFps ? `${size} · ${Math.round(s.videoFps)} FPS` : size;
}

/** "55 min left", "1 h 20 min left". */
export function timeLeft(endMs: number, nowMs: number): string {
  const min = Math.max(0, Math.ceil((endMs - nowMs) / 60_000));
  const h = Math.floor(min / 60);
  return `${h === 0 ? `${min} min` : min % 60 === 0 ? `${h} h` : `${h} h ${min % 60} min`} left`;
}

export function technicalRows(s: PlayerState): [string, string][] {
  const rows: [string, string | null][] = [
    ["State", PHASE_LABEL[s.phase]],
    ["Video", [s.videoCodec?.split(" / ")[0], s.videoWidth ? `${s.videoWidth}×${s.videoHeight ?? "?"}` : null, s.videoFps ? `${s.videoFps.toFixed(s.videoFps % 1 ? 2 : 0)} fps` : null].filter(Boolean).join(" · ") || null],
    ["Decoder", s.hwdec ? `Hardware (${s.hwdec})` : s.videoCodec ? "Software" : null],
    ["Color", [s.pixelFormat, s.primaries, s.gamma].filter(Boolean).join(" · ") || null],
    ["HDR", s.gamma === "pq" ? "HDR10 (PQ), tone mapped" : s.gamma === "hlg" ? "HLG, tone mapped" : null],
    ["Interlaced", s.interlaced ? (s.deinterlacing ? "Yes, deinterlaced" : "Yes, not deinterlaced") : s.deinterlacing ? "No (deinterlacing forced on)" : null],
    ["Audio", [s.audioCodec, channelLabel(s.audioChannels)].filter(Boolean).join(" · ") || null],
    ["Bitrate", [formatBitrate(s.videoBitrate), formatBitrate(s.audioBitrate)].filter(Boolean).join(" + ") || null],
    ["Container", s.fileFormat],
    ["Buffered", s.cacheSeconds != null ? `${s.cacheSeconds.toFixed(1)} s ahead` : null],
    ["Buffering", BUFFER_PROFILES.find((b) => b.value === s.picture.effectiveBuffer)?.label ?? null],
    ["Dropped frames", s.droppedFrames != null || s.decoderDroppedFrames != null ? `${s.droppedFrames ?? 0} output · ${s.decoderDroppedFrames ?? 0} decoder` : null],
    ["Startup", s.firstFrameMs != null ? `${(s.resolveMs ?? 0) + s.firstFrameMs} ms (resolve ${s.resolveMs ?? 0} · open ${s.openMs ?? "?"} · first frame ${s.firstFrameMs})` : null],
    ["Engine", s.engine || null],
  ];
  return rows.filter((r): r is [string, string] => r[1] != null && r[1] !== "");
}
