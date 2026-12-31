// The import in focus, as a centered card: shown when a playlist is added
// (and from the sidebar's progress bar). Closing it leaves the import running.
import { useEffect, useRef, useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { create } from "zustand";
import { CircleAlert, CircleCheck, LoaderCircle } from "lucide-react";

import type { ImportProgress } from "@/bindings/ImportProgress";
import type { PlaylistId } from "@/bindings/PlaylistId";
import type { ProviderView } from "@/bindings/ProviderView";
import type { SourceConfig } from "@/bindings/SourceConfig";
import { LogoMark } from "@/app/Logo";
import { isImporting, useImportProgress, useProviders } from "@/features/library/catalog";
import { call } from "@/lib/ipc";
import { formatBytes } from "@/features/media/mediaData";
import { plural } from "@/lib/format";
import { Button } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { importFraction } from "./importProgress";
import { useSourceDialog } from "./SourceDialog";
import { PHASE_LABEL } from "./SourcesPanel";

export const useImportCard = create<{ playlistId: PlaylistId | null; show: (id: PlaylistId) => void; hide: () => void }>()((set) => ({
  playlistId: null,
  show: (playlistId) => set({ playlistId }),
  hide: () => set({ playlistId: null }),
}));

function formatElapsed(ms: number): string {
  const s = Math.max(0, Math.floor(ms / 1000));
  const m = Math.floor(s / 60);
  return m > 0 ? `${m}m ${String(s % 60).padStart(2, "0")}s` : `${s}s`;
}

function host(server: string | null | undefined): string | null {
  if (!server) return null;
  try {
    return new URL(server.includes("://") ? server : `http://${server}`).host;
  } catch {
    return null;
  }
}

/** Where the catalog comes from, without credentials (an M3U link may carry some, so only its kind is shown). */
function sourceLabel(provider: ProviderView | undefined, p: ImportProgress | undefined): string {
  if (!provider) return "—";
  const c = provider.config as Partial<SourceConfig>;
  if (provider.kind === "xtream" || p?.strategy === "xtream") return `Xtream server: ${host(c.server) ?? "account"}`;
  if (provider.kind === "stalker") return `Portal: ${host(c.server) ?? "portal"}`;
  if (c.path) return `File: ${c.path.split(/[\\/]/).pop()}`;
  return "M3U playlist link";
}

/** What has been read and saved, or the sections still loading. */
function stage(p: ImportProgress): string {
  const loading = p.sections.filter((s) => s.state === "loading").map((s) => s.name);
  if (loading.length && isImporting(p)) return `${PHASE_LABEL[p.phase]} · ${loading.join(", ")}`;
  return PHASE_LABEL[p.phase];
}

function arrived(p: ImportProgress): string {
  const s = p.summary;
  const parts = [
    s.channels && plural(s.channels, "channel"),
    s.movies && plural(s.movies, "movie"),
    s.series && plural(s.series, "series", "series"),
  ].filter(Boolean);
  if (parts.length) return parts.join(" · ");
  if (p.parsed > 0) return `${plural(p.parsed, "entry", "entries")} read`;
  return isImporting(p) ? "Waiting for the first entries…" : "Nothing was imported";
}

/** Below this, after a while, the card says the connection is what is slow. */
const SLOW_BYTES = 400 * 1024;
const RATE_OVER_MS = 8000;

/** Download speed over the last few seconds, bytes per second; null until known. */
function useSpeed(p: ImportProgress | undefined, now: number): number | null {
  const samples = useRef<{ at: number; bytes: number }[]>([]);
  const bytes = p?.bytes ?? 0;
  useEffect(() => {
    const t = Date.now();
    samples.current = [...samples.current.filter((s) => t - s.at < RATE_OVER_MS), { at: t, bytes }];
  }, [bytes, now]);
  const first = samples.current[0];
  const span = first ? now - first.at : 0;
  return first && span >= 3000 ? (Math.max(0, bytes - first.bytes) / span) * 1000 : null;
}

export function ImportCard() {
  const playlistId = useImportCard((s) => s.playlistId);
  if (!playlistId) return null;
  return <Card key={playlistId} playlistId={playlistId} />;
}

function Card({ playlistId }: { playlistId: PlaylistId }) {
  const hide = useImportCard((s) => s.hide);
  const edit = useSourceDialog((s) => s.show);
  const p = useImportProgress((s) => s.byPlaylist[playlistId]);
  const provider = useProviders().data?.find((v) => v.playlists.some((pl) => pl.id === playlistId));
  const cancel = useMutation({ mutationFn: () => call("source_cancel", { playlistId }) });
  const running = p === undefined || isImporting(p);

  // Elapsed time ticks between progress events (they arrive every ~0.5 s, or less when idle).
  const [shownAt] = useState(() => Date.now());
  const [now, setNow] = useState(shownAt);
  useEffect(() => {
    if (!running) return;
    const t = setInterval(() => setNow(Date.now()), 1000);
    return () => clearInterval(t);
  }, [running]);
  const base = p ? p.elapsedMs : 0;
  const [baseAt, setBaseAt] = useState(now);
  useEffect(() => setBaseAt(Date.now()), [base]);
  const elapsed = running ? base + Math.max(0, now - baseAt) : base;

  const speed = useSpeed(p, now);
  const downloading = running && !!p && (p.phase === "downloading" || p.phase === "parsing" || p.phase === "importing");
  const slow = downloading && elapsed > 20_000 && speed !== null && speed < SLOW_BYTES;
  // Parts of the list that never arrived.
  const missing = p?.phase === "ready" ? p.sections.filter((s) => s.state === "failed").map((s) => s.name) : [];
  const partial = missing.length > 0;

  // A finished import closes on its own shortly after; a failure stays to be read.
  useEffect(() => {
    if (p?.phase !== "ready" || partial) return;
    const t = setTimeout(hide, 2200);
    return () => clearTimeout(t);
  }, [p?.phase, partial, hide]);

  const fraction = p ? importFraction(p) : 0.02;
  const pct = fraction === null ? null : Math.round(fraction * 100);
  const failed = p?.phase === "failed" || p?.phase === "cancelled";
  const status = p ? `${PHASE_LABEL[p.phase]}${pct !== null ? ` (${pct}%)` : ""}` : "Starting…";

  const rows: [string, string][] = [
    ["Stage", p ? stage(p) : "Queued"],
    ["Progress", p ? arrived(p) : "—"],
    ...(downloading ? [["Download", `${formatBytes(p.bytes)}${speed !== null ? ` · ${formatBytes(Math.round(speed))}/s` : ""}`] as [string, string]] : []),
    ["Elapsed", formatElapsed(elapsed)],
    ["Source", sourceLabel(provider, p)],
  ];

  return (
    <Dialog
      open
      onClose={hide}
      size="sm"
      bare
      title="Importing playlist"
      footer={
        running ? (
          <>
            <Button variant="ghost" disabled={cancel.isPending || p?.phase === "finalizing"} onClick={() => cancel.mutate()} className="mr-auto">
              Cancel import
            </Button>
            <Button variant="primary" onClick={hide}>
              Continue in background
            </Button>
          </>
        ) : failed && provider ? (
          <>
            <Button variant="ghost" onClick={hide} className="mr-auto">
              Close
            </Button>
            <Button
              variant="primary"
              onClick={() => {
                hide();
                edit(provider);
              }}
            >
              Edit details
            </Button>
          </>
        ) : (
          <Button variant="primary" onClick={hide}>
            {failed ? "Close" : "Start watching"}
          </Button>
        )
      }
    >
      <div className="flex flex-col items-center px-7 pt-8 pb-6 text-center">
        <LogoMark size={52} />
        <p className="mt-4 text-2xs font-semibold tracking-[0.18em] text-ink-4">{running ? "IMPORTING PLAYLIST" : "PLAYLIST IMPORT"}</p>
        <h3 className="mt-1 max-w-full truncate text-lg font-semibold text-ink">{provider?.name ?? "Playlist"}</h3>
        <p role="status" className="mt-1 flex items-center gap-1.5 text-sm text-ink-2 tabular-nums">
          {running ? (
            <LoaderCircle size={14} className="animate-spin text-gold" />
          ) : failed ? (
            <CircleAlert size={14} className="text-ink-3" />
          ) : (
            <CircleCheck size={14} className="text-gold" />
          )}
          {status}
        </p>

        <dl className="mt-5 w-full rounded-lg border border-line bg-[rgb(var(--rgb-bg)/0.4)] px-4 py-3 text-left text-xs">
          <dt className="mb-2 text-2xs font-semibold tracking-[0.14em] text-ink-4">DETAILS</dt>
          {rows.map(([k, v]) => (
            <div key={k} className="flex gap-3 py-1">
              <span className="w-16 shrink-0 text-ink-4">{k}</span>
              <span className="min-w-0 flex-1 truncate text-ink-2 tabular-nums" title={v}>
                {v}
              </span>
            </div>
          ))}
        </dl>
        {failed && p?.message && <p className="mt-3 text-xs text-ink-3 first-letter:uppercase">{p.message}</p>}

        {/* Nothing moves any more once it failed. */}
        <div
          hidden={failed}
          role="progressbar"
          aria-label="Import progress"
          aria-valuemin={0}
          aria-valuemax={100}
          {...(pct !== null ? { "aria-valuenow": pct } : { "aria-valuetext": status })}
          className="mt-5 h-1.5 w-full overflow-hidden rounded-full bg-[rgb(var(--rgb-ink)/0.12)]"
        >
          {pct !== null ? (
            <div
              className="h-full rounded-full bg-gold shadow-[0_0_10px_rgb(var(--rgb-gold)/0.55)] transition-[width] duration-500 ease-out"
              style={{ width: `${pct}%` }}
            />
          ) : (
            <div className="h-full w-1/3 animate-[indeterminate_1.4s_ease-in-out_infinite] rounded-full bg-gold/70" />
          )}
        </div>
        {partial && (
          <p role="alert" className="mt-3 text-xs text-ink-2">
            The connection dropped, so {missing.join(" and ")} {missing.length > 1 ? "are" : "is"} incomplete. Refresh the playlist to get the rest.
          </p>
        )}
        {running && (
          <p className="mt-3 text-2xs text-ink-4">
            {slow ? "Your connection to the provider is slow right now. " : ""}Channels appear as they arrive — you can start browsing at any time.
          </p>
        )}
      </div>
    </Dialog>
  );
}
