// How far an import has got, as a single 0–1 figure for progress bars.
import type { ImportProgress } from "@/bindings/ImportProgress";

/**
 * Overall progress of an import, or null when it cannot be estimated (a
 * download of unknown size): the bar then shows activity without a figure.
 *
 * Download, parsing and saving run together as one stream, so the share of
 * the playlist downloaded tracks the whole import closely. Xtream accounts
 * load sections (live, movies, series) one after another: each finished
 * section counts fully, the one loading counts by its own download.
 */
export function importFraction(p: ImportProgress): number | null {
  switch (p.phase) {
    case "ready":
      return 1;
    case "queued":
    case "connecting":
    case "authenticating":
      return 0.02;
    case "finalizing":
      return 0.97;
    default:
      break;
  }
  const download = p.totalBytes ? Math.min(1, p.bytes / p.totalBytes) : null;
  if (p.sections.length > 0) {
    const done = p.sections.filter((s) => s.state === "ready" || s.state === "unchanged" || s.state === "failed").length;
    const loading = p.sections.some((s) => s.state === "loading") ? (download ?? 0.5) : 0;
    return clamp((done + loading) / p.sections.length);
  }
  return download === null ? null : clamp(download);
}

/** Time left, from the download rate; null while it cannot be estimated. */
export function importEtaMs(p: ImportProgress): number | null {
  if (!p.totalBytes || p.bytesPerSec <= 0 || p.sections.length > 0) return null;
  const left = Math.max(0, p.totalBytes - p.bytes);
  return (left / p.bytesPerSec) * 1000;
}

export function formatEta(ms: number): string {
  const s = Math.ceil(ms / 1000);
  if (s < 60) return `${Math.max(1, s)} s left`;
  const m = Math.round(s / 60);
  return `about ${m} min left`;
}

const clamp = (v: number) => Math.min(0.97, Math.max(0.02, v));
