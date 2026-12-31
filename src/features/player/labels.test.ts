import { describe, expect, it } from "vitest";

import type { PlayerState } from "@/bindings/PlayerState";
import type { Track } from "@/bindings/Track";
import { formatBitrate, formatTime, isWaiting, technicalRows, trackLabel } from "./labels";

const track = (t: Partial<Track>): Track => ({
  id: 1,
  kind: "audio",
  title: null,
  lang: null,
  codec: null,
  default: false,
  forced: false,
  external: false,
  selected: false,
  channels: null,
  ...t,
});

describe("player labels", () => {
  it("formats times with hours only when needed", () => {
    expect(formatTime(null)).toBe("--:--");
    expect(formatTime(65.9)).toBe("1:05");
    expect(formatTime(3725)).toBe("1:02:05");
  });

  it("names tracks in plain language", () => {
    expect(trackLabel(track({ lang: "fre", channels: 6 }))).toBe("French · 5.1");
    expect(trackLabel(track({ kind: "sub", lang: "en", forced: true }))).toBe("English · Forced");
    expect(trackLabel(track({ id: 3 }))).toBe("Track 3");
    expect(trackLabel(track({ lang: "xx", title: "Director commentary", channels: 2 }))).toBe("XX · Director commentary · Stereo");
    expect(trackLabel(track({ lang: "fre", title: "French (Canadien)", channels: 6 }))).toBe("French (Canadien) · 5.1");
  });

  it("treats only engine-waiting phases as waiting", () => {
    expect(isWaiting("buffering")).toBe(true);
    expect(isWaiting("recovering")).toBe(true);
    expect(isWaiting("paused")).toBe(false);
    expect(isWaiting("failed")).toBe(false);
  });

  it("lists only technical facts the engine reported", () => {
    expect(formatBitrate(0)).toBeNull();
    expect(formatBitrate(4_200_000)).toBe("4.2 Mb/s");
    const rows = technicalRows({
      phase: "playing",
      videoCodec: "h264 / H.264",
      videoWidth: 1920,
      videoHeight: 1080,
      videoFps: 25,
      hwdec: "d3d11va",
      gamma: "pq",
      picture: { deinterlace: "auto", effectiveBuffer: "lowLatency" },
      firstFrameMs: 300,
      resolveMs: 20,
      openMs: 120,
      engine: "mpv",
    } as unknown as PlayerState);
    const labels = Object.fromEntries(rows);
    expect(labels["Video"]).toBe("h264 · 1920×1080 · 25 fps");
    expect(labels["Decoder"]).toBe("Hardware (d3d11va)");
    expect(labels["HDR"]).toContain("PQ");
    expect(labels["Buffering"]).toBe("Low latency");
    expect(labels["Startup"]).toContain("320 ms");
    expect(labels).not.toHaveProperty("Bitrate");
    expect(labels).not.toHaveProperty("Interlaced");
  });
});
