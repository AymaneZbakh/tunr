import { useState } from "react";
import { useMutation } from "@tanstack/react-query";
import { CircleAlert, Pencil, RefreshCw, Star, Trash2, X } from "lucide-react";

import { useNav } from "@/app/navStore";
import type { ImportPhase } from "@/bindings/ImportPhase";
import type { ImportProgress } from "@/bindings/ImportProgress";
import type { PlaylistView } from "@/bindings/PlaylistView";
import type { ProviderView } from "@/bindings/ProviderView";
import { notify } from "@/features/media/mediaData";
import { isGuideLoading, isImporting, useGuideProgress, useImportProgress, useProviders } from "@/features/library/catalog";
import { plural } from "@/lib/format";
import { call, IpcCallError } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Dialog } from "@/ui/Dialog";
import { Badge, ProgressBar, Switch } from "@/ui/primitives";
import { useSourceDialog } from "./SourceDialog";

const STRATEGY: Record<string, string> = { xtream: "Xtream API", "xtream-m3u": "M3U fallback", stalker: "Stalker portal" };

export const PHASE_LABEL: Record<ImportPhase, string> = {
  queued: "Queued",
  connecting: "Connecting",
  authenticating: "Authenticating",
  downloading: "Downloading",
  parsing: "Parsing",
  importing: "Importing",
  finalizing: "Finalizing",
  ready: "Ready",
  failed: "Failed",
  cancelled: "Cancelled",
};

const KIND_LABEL: Record<ProviderView["kind"], string> = { m3u: "M3U playlist", xtream: "Xtream Codes", stalker: "Portal" };

function formatBytes(n: number): string {
  if (n < 1024 * 1024) return `${Math.max(1, Math.round(n / 1024))} KB`;
  return `${(n / (1024 * 1024)).toFixed(n < 100 * 1024 * 1024 ? 1 : 0)} MB`;
}

function formatElapsed(ms: number): string {
  const s = Math.floor(ms / 1000);
  return s < 60 ? `${s}s` : `${Math.floor(s / 60)}m ${String(s % 60).padStart(2, "0")}s`;
}

function errorText(e: unknown): string {
  return e instanceof IpcCallError ? e.message : e instanceof Error ? e.message : String(e);
}

const refreshProviders = () => void queryClient.invalidateQueries({ queryKey: queryKeys.providers });

/** Live import status: phase, counts, speed, elapsed time and per-section state. */
function ImportStatus({ p }: { p: ImportProgress }) {
  const s = p.summary;
  const counts = [
    s.channels && plural(s.channels, "channel"),
    s.movies && plural(s.movies, "movie"),
    s.series && plural(s.series, "series", "series"),
    s.episodes && plural(s.episodes, "episode"),
  ].filter(Boolean);
  const fraction = p.totalBytes ? p.bytes / p.totalBytes : null;
  return (
    <div className="mt-3 flex flex-col gap-2 rounded-lg border border-line bg-[rgb(var(--rgb-bg)/0.35)] p-3">
      <div className="flex items-center gap-2 text-xs">
        <span className="font-semibold text-gold">{PHASE_LABEL[p.phase]}</span>
        {p.strategy && <Badge tone="outline">{STRATEGY[p.strategy] ?? "M3U"}</Badge>}
        <span className="ml-auto text-ink-4 tabular-nums">{formatElapsed(p.elapsedMs)}</span>
      </div>
      {fraction !== null ? <ProgressBar value={fraction} /> : isImporting(p) && <div className="h-[3px] overflow-hidden rounded-full bg-[rgb(var(--rgb-ink)/0.12)]"><div className="h-full w-1/3 animate-[indeterminate_1.4s_ease-in-out_infinite] rounded-full bg-gold/70" /></div>}
      <div className="flex flex-wrap gap-x-4 gap-y-1 text-2xs text-ink-3 tabular-nums">
        <span>
          {formatBytes(p.bytes)}
          {p.totalBytes ? ` of ${formatBytes(p.totalBytes)}` : ""}
          {p.bytesPerSec > 0 ? ` · ${formatBytes(p.bytesPerSec)}/s` : ""}
        </span>
        <span>{plural(p.parsed, "entry", "entries")} read</span>
        {p.recordsPerSec > 0 && <span>{Math.round(p.recordsPerSec).toLocaleString()} records/s</span>}
        {counts.length > 0 && <span>{p.progressive ? "Available: " : "Staged: "}{counts.join(" · ")}</span>}
        {s.malformed > 0 && <span>{plural(s.malformed, "unreadable line")}</span>}
      </div>
      {p.sections.length > 0 && (
        <div className="flex flex-wrap gap-1.5">
          {p.sections.map((sec) => (
            <Badge key={sec.name} tone={sec.state === "ready" || sec.state === "unchanged" ? "gold" : "outline"}>
              {sec.name} · {sec.state === "failed" ? "failed" : sec.state === "ready" ? sec.items.toLocaleString() : sec.state}
            </Badge>
          ))}
        </div>
      )}
      {!p.progressive && isImporting(p) && <p className="text-2xs text-ink-4">The current catalog stays available until the refresh completes.</p>}
      {p.message && <p className="text-2xs text-ink-3 first-letter:uppercase">{p.message}</p>}
    </div>
  );
}

function lastSyncText(pl: PlaylistView): string {
  if (pl.syncStatus === "never") return "Not imported yet";
  if (!pl.lastSyncAt) return pl.syncStatus;
  const when = new Date(pl.lastSyncAt * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" });
  return `Updated ${when}`;
}

function PlaylistBlock({ playlist }: { playlist: PlaylistView }) {
  const progress = useImportProgress((s) => s.byPlaylist[playlist.id]);
  const active = isImporting(progress);
  const refresh = useMutation({ mutationFn: () => call("source_refresh", { playlistId: playlist.id }) });
  const cancel = useMutation({ mutationFn: () => call("source_cancel", { playlistId: playlist.id }) });
  const stats = (playlist.stats ?? {}) as { channels?: number; movies?: number; series?: number; warnings?: string[]; strategy?: string };
  const counts = [
    stats.channels ? plural(stats.channels, "channel") : null,
    stats.movies ? plural(stats.movies, "movie") : null,
    stats.series ? plural(stats.series, "series", "series") : null,
  ].filter(Boolean);
  const failedNow = progress && (progress.phase === "failed" || progress.phase === "cancelled");

  return (
    <div className="mt-3">
      <div className="flex items-center gap-2 text-xs text-ink-3">
        <span>{lastSyncText(playlist)}</span>
        {counts.length > 0 && <span className="text-ink-4">· {counts.join(" · ")}</span>}
        <span className="ml-auto flex gap-1.5">
          {active ? (
            <Button size="sm" icon={<X size={13} />} onClick={() => cancel.mutate()} disabled={cancel.isPending}>
              Cancel
            </Button>
          ) : (
            <Button size="sm" icon={<RefreshCw size={13} />} onClick={() => refresh.mutate()} disabled={refresh.isPending}>
              Refresh
            </Button>
          )}
        </span>
      </div>
      {progress && (active || failedNow) && <ImportStatus p={progress} />}
      {!active && playlist.syncError && (
        <p className="mt-2 flex items-start gap-1.5 text-xs text-ink-2">
          <CircleAlert size={13} className="mt-0.5 shrink-0 text-ink-3" />
          <span className="inline-block first-letter:uppercase">{playlist.syncError}</span>
        </p>
      )}
      {!active && (stats.warnings?.length ?? 0) > 0 && (
        <ul className="mt-2 flex flex-col gap-0.5 text-2xs text-ink-3">
          {stats.warnings?.slice(0, 3).map((w) => <li key={w}>· {w}</li>)}
        </ul>
      )}
      {(refresh.error || cancel.error) && <p className="mt-2 text-xs text-ink-2">{errorText(refresh.error ?? cancel.error)}</p>}
      {!active && <GuideLine playlist={playlist} />}
    </div>
  );
}

/** Guide (XMLTV) status: loading progress, last update, or why it failed. */
function GuideLine({ playlist }: { playlist: PlaylistView }) {
  const progress = useGuideProgress((s) => s.byPlaylist[playlist.id]);
  const loading = isGuideLoading(progress);
  const refresh = useMutation({ mutationFn: () => call("guide_refresh", { playlistId: playlist.id }) });
  const cancel = useMutation({ mutationFn: () => call("guide_cancel", { playlistId: playlist.id }) });
  const kept = (playlist.epgStats as { kept?: number } | null)?.kept ?? 0;
  let text: string | null = null;
  if (loading && progress) {
    text = progress.phase === "queued" ? "Guide: waiting…" : `Guide: loading… ${plural(Number(progress.programmes), "programme")}`;
  } else if (playlist.epgStatus === "error") {
    text = `Guide: ${playlist.epgError ?? "could not be loaded"}`;
  } else if (playlist.epgStatus === "ok") {
    const when = playlist.epgSyncedAt ? new Date(playlist.epgSyncedAt * 1000).toLocaleString(undefined, { dateStyle: "medium", timeStyle: "short" }) : null;
    text = playlist.epgError ?? `Guide: ${plural(kept, "programme")}${when ? ` · updated ${when}` : ""}`;
  }
  if (text === null) return null;
  return (
    <div className="mt-1.5 flex items-center gap-2 text-2xs text-ink-4">
      <span className="truncate">{text}</span>
      <button
        type="button"
        className="pressable focus-ring ml-auto shrink-0 rounded-sm px-1 text-ink-3 hover:text-ink"
        onClick={() => (loading ? cancel.mutate() : refresh.mutate())}
      >
        {loading ? "Cancel" : "Refresh guide"}
      </button>
    </div>
  );
}

function ProviderRow({ p, onRemove }: { p: ProviderView; onRemove: () => void }) {
  const edit = useSourceDialog((s) => s.show);
  const setDefault = useMutation({ mutationFn: () => call("provider_set_default", { id: p.id }), onSettled: refreshProviders });
  const setEnabled = useMutation({ mutationFn: (enabled: boolean) => call("provider_set_enabled", { id: p.id, enabled }), onSettled: refreshProviders });
  return (
    <li className={cn("py-4 not-last:border-b not-last:border-line", !p.enabled && "opacity-60")}>
      <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1">
          <div className="flex items-center gap-2">
            <span className="truncate text-sm font-semibold">{p.name}</span>
            {p.isDefault && <Badge tone="gold">Default</Badge>}
          </div>
          <div className="text-xs text-ink-4">{KIND_LABEL[p.kind]}</div>
        </div>
        {!p.isDefault && (
          <IconButton size="sm" label="Make default" onClick={() => setDefault.mutate()}>
            <Star size={14} />
          </IconButton>
        )}
        <IconButton size="sm" label="Edit" onClick={() => edit(p)}>
          <Pencil size={14} />
        </IconButton>
        <IconButton size="sm" label="Remove" onClick={onRemove}>
          <Trash2 size={14} />
        </IconButton>
        <Switch label={`${p.name} enabled`} checked={p.enabled} onChange={(v) => setEnabled.mutate(v)} />
      </div>
      {p.playlists.map((pl) => (
        <PlaylistBlock key={pl.id} playlist={pl} />
      ))}
    </li>
  );
}

export function SourcesPanel() {
  const providers = useProviders().data ?? [];
  const [removing, setRemoving] = useState<ProviderView | null>(null);
  // Instant: the backend only hides the source (its content is deleted in the
  // background), and the list drops it before the call even returns.
  const remove = useMutation({
    mutationFn: (id: string) => call("provider_remove", { id }),
    onMutate: (id) => {
      setRemoving(null);
      void queryClient.cancelQueries({ queryKey: queryKeys.providers });
      const left = (queryClient.getQueryData<ProviderView[]>(queryKeys.providers) ?? []).filter((p) => p.id !== id);
      queryClient.setQueryData<ProviderView[]>(queryKeys.providers, left);
      // The last one gone: back to the page where a source is added.
      if (left.length === 0) useNav.getState().setView("home");
    },
    onError: (e) => notify(`Could not remove the source: ${errorText(e)}`, "error"),
    onSettled: () => {
      refreshProviders();
      void queryClient.invalidateQueries({ queryKey: queryKeys.catalog });
    },
  });
  if (providers.length === 0) return null;
  return (
    <>
      <ul className="flex flex-col">
        {providers.map((p) => (
          <ProviderRow key={p.id} p={p} onRemove={() => setRemoving(p)} />
        ))}
      </ul>
      <Dialog
        open={removing !== null}
        onClose={() => setRemoving(null)}
        size="sm"
        title={`Remove ${removing?.name ?? "source"}?`}
        description="Its channels, movies and series leave the library, and its stored credentials are deleted."
        footer={
          <>
            <Button variant="ghost" onClick={() => setRemoving(null)}>
              Keep
            </Button>
            <Button variant="primary" onClick={() => removing && remove.mutate(removing.id)}>
              Remove source
            </Button>
          </>
        }
      >
        {null}
      </Dialog>
    </>
  );
}
