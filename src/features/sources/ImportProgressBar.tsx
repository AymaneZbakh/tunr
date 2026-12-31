// Import progress in the main menu: a bar with the percentage, the phase and
// what has arrived so far, visible from every page while a playlist imports.
// Clicking it opens the import card with the details.
import { useShallow } from "zustand/react/shallow";

import type { ImportProgress } from "@/bindings/ImportProgress";
import { isImporting, useImportProgress } from "@/features/library/catalog";
import { plural } from "@/lib/format";
import { cn } from "@/ui/cn";
import { Tooltip } from "@/ui/Tooltip";
import { useImportCard } from "./ImportCard";
import { formatEta, importEtaMs, importFraction } from "./importProgress";
import { PHASE_LABEL } from "./SourcesPanel";

/** Imports running now, newest first. */
function useRunningImports(): ImportProgress[] {
  return useImportProgress(useShallow((s) => Object.values(s.byPlaylist).filter((p) => isImporting(p))));
}

function arrived(p: ImportProgress): string {
  const s = p.summary;
  const parts = [
    s.channels && plural(s.channels, "channel"),
    s.movies && plural(s.movies, "movie"),
    s.series && plural(s.series, "series", "series"),
  ].filter(Boolean);
  if (parts.length) return parts.join(" · ");
  return p.parsed > 0 ? `${plural(p.parsed, "entry", "entries")} read` : "Starting…";
}

export function ImportProgressBar({ compact }: { compact: boolean }) {
  const running = useRunningImports();
  const showCard = useImportCard((s) => s.show);
  const p = running[0];
  if (!p) return null;
  const fraction = importFraction(p);
  const pct = fraction === null ? null : Math.round(fraction * 100);
  const eta = importEtaMs(p);
  const title = `${PHASE_LABEL[p.phase]}${pct !== null ? ` · ${pct}%` : ""}${running.length > 1 ? ` (${running.length} playlists)` : ""}`;

  const bar = (
    <div
      role="progressbar"
      aria-label="Playlist import"
      aria-valuemin={0}
      aria-valuemax={100}
      {...(pct !== null ? { "aria-valuenow": pct } : { "aria-valuetext": PHASE_LABEL[p.phase] })}
      className="h-1 overflow-hidden rounded-full bg-[rgb(var(--rgb-ink)/0.12)]"
    >
      {pct !== null ? (
        <div
          className="h-full rounded-full bg-gold shadow-[0_0_8px_rgb(var(--rgb-gold)/0.5)] transition-[width] duration-500 ease-out"
          style={{ width: `${pct}%` }}
        />
      ) : (
        <div className="h-full w-1/3 animate-[indeterminate_1.4s_ease-in-out_infinite] rounded-full bg-gold/70" />
      )}
    </div>
  );

  if (compact) {
    return (
      <Tooltip label={`${title} — ${arrived(p)}`} side="right">
        <button type="button" onClick={() => showCard(p.playlistId)} aria-label={`Import: ${title}`} className="focus-ring mx-1 mb-2 rounded-sm py-1">
          {bar}
        </button>
      </Tooltip>
    );
  }
  return (
    <button
      type="button"
      onClick={() => showCard(p.playlistId)}
      className={cn("focus-ring mb-2 flex w-full flex-col gap-1.5 rounded-md border border-line bg-[rgb(var(--rgb-bg)/0.35)] px-3 py-2.5 text-left")}
    >
      <span className="flex items-baseline gap-2 text-xs">
        <span className="font-semibold text-ink">{PHASE_LABEL[p.phase]}</span>
        {pct !== null && <span className="ml-auto font-semibold text-gold tabular-nums">{pct}%</span>}
      </span>
      {bar}
      <span className="truncate text-2xs text-ink-3 tabular-nums">{arrived(p)}</span>
      {eta !== null && eta > 3_000 && <span className="text-2xs text-ink-4">{formatEta(eta)}</span>}
    </button>
  );
}
