// Downloads: the queue (with progress, pause, resume, cancel) and the
// downloaded library. Every figure is read back from the backend's jobs.
import { useState } from "react";
import { Download, FolderOpen, Pause, Play, RotateCcw, Settings2, Trash2, X } from "lucide-react";

import { useNav } from "@/app/navStore";
import type { DownloadView } from "@/bindings/DownloadView";
import { call, isTauri } from "@/lib/ipc";
import { queryClient } from "@/lib/queryClient";
import { Button, IconButton } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { Artwork } from "@/ui/media";
import { Badge, Card, EmptyState, ProgressBar } from "@/ui/primitives";
import { PageHeader, Section } from "@/ui/Section";
import { attempt, DOWNLOAD_STATE, formatBytes, mediaKeys, playSaved, useDownloads, useMediaSettings } from "./mediaData";

const refresh = () => void queryClient.invalidateQueries({ queryKey: mediaKeys.downloads });

function sizeLine(d: DownloadView): string {
  if (d.state === "completed") return d.bytesTotal ? formatBytes(d.bytesTotal) : "";
  if (d.bytesTotal) return `${formatBytes(d.bytesDone)} of ${formatBytes(d.bytesTotal)}`;
  return d.bytesDone > 0 ? formatBytes(d.bytesDone) : "";
}

function DownloadRow({ d, onRemove }: { d: DownloadView; onRemove: (d: DownloadView) => void }) {
  const active = d.state === "downloading" || d.state === "queued" || d.state === "paused";
  const progress = d.bytesTotal ? d.bytesDone / d.bytesTotal : 0;
  const note = d.state === "failed" ? d.error : (d.waiting ?? (d.state === "queued" && d.error ? `Last try: ${d.error}` : null));
  return (
    <li className="flex items-center gap-4 py-3 not-last:border-b not-last:border-line">
      {/* `relative`: the artwork fills its nearest positioned box, which must be this one. */}
      <div className="relative h-[72px] w-12 shrink-0 overflow-hidden rounded-md bg-surface-2">
        <Artwork src={d.poster ?? undefined} seed={`dl${d.id}`} title={d.title} />
      </div>
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <span className="truncate text-sm font-medium">{d.title}</span>
          <Badge tone={d.state === "downloading" ? "gold" : "outline"}>{DOWNLOAD_STATE[d.state]}</Badge>
        </div>
        <div className="mt-0.5 truncate text-xs text-ink-3">{[d.subtitle, sizeLine(d)].filter(Boolean).join(" · ")}</div>
        {active && d.bytesTotal ? <ProgressBar value={progress} className="mt-2 max-w-[420px]" /> : null}
        {note && <p className="mt-1 text-xs text-ink-3">{note}</p>}
        {d.state === "completed" && !d.fileExists && <p className="mt-1 text-xs text-ink-3">The file is no longer in its folder.</p>}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {d.state === "completed" && d.fileExists && (
          <>
            <Button size="sm" variant="primary" icon={<Play size={12} fill="currentColor" />} onClick={() => void playSaved("download", d.id, d.item, d.title)}>
              Play
            </Button>
            <IconButton label="Show in folder" size="sm" onClick={() => void attempt(() => call("media_reveal", { kind: "download", id: d.id }))}>
              <FolderOpen size={14} />
            </IconButton>
          </>
        )}
        {(d.state === "downloading" || d.state === "queued") && (
          <IconButton label="Pause" size="sm" onClick={() => void attempt(() => call("download_pause", { id: d.id }).then(refresh))}>
            <Pause size={14} />
          </IconButton>
        )}
        {(d.state === "paused" || d.state === "failed") && (
          <Button size="sm" icon={d.state === "failed" ? <RotateCcw size={12} /> : <Download size={12} />} onClick={() => void attempt(() => call("download_resume", { id: d.id }).then(refresh))}>
            {d.state === "failed" ? "Try again" : "Resume"}
          </Button>
        )}
        {active || d.state === "failed" ? (
          <IconButton label="Cancel download" size="sm" onClick={() => void attempt(() => call("download_cancel", { id: d.id }).then(refresh), `“${d.title}” cancelled`)}>
            <X size={14} />
          </IconButton>
        ) : (
          <IconButton label="Remove" size="sm" onClick={() => onRemove(d)}>
            <Trash2 size={14} />
          </IconButton>
        )}
      </div>
    </li>
  );
}

export function DownloadsPage() {
  const list = useDownloads();
  const settings = useMediaSettings().data;
  const openSettings = useNav((s) => s.openSettings);
  const setView = useNav((s) => s.setView);
  const [removing, setRemoving] = useState<DownloadView | null>(null);
  const items = list.data ?? [];
  const queue = items.filter((d) => d.state !== "completed");
  const done = items.filter((d) => d.state === "completed");
  const remove = (deleteFile: boolean) => {
    const d = removing;
    setRemoving(null);
    if (d) void attempt(() => call("download_remove", { id: d.id, deleteFile }).then(refresh), deleteFile ? `“${d.title}” deleted` : `“${d.title}” removed from the list`);
  };

  return (
    <div className="flex flex-col gap-8">
      <PageHeader
        subtitle={
          settings ? (
            <>
              Saved to <span className="text-ink">{settings.downloadDir}</span>
              {settings.downloadFree != null && <span className="text-ink-3"> · {formatBytes(settings.downloadFree)} free</span>}
            </>
          ) : (
            "Movies and episodes saved on this computer for watching offline."
          )
        }
        actions={
          <Button size="sm" variant="ghost" icon={<Settings2 size={13} />} onClick={() => openSettings("recordings")}>
            Download settings
          </Button>
        }
      />
      {!isTauri() ? (
        <EmptyState icon={<Download />} title="Available in the desktop app" />
      ) : list.isError ? (
        <p className="text-sm text-ink-2">Could not load downloads.</p>
      ) : items.length === 0 && !list.isPending ? (
        <EmptyState
          icon={<Download />}
          title="No downloads yet"
          actions={
            <Button size="sm" onClick={() => setView("movies")}>
              Browse movies
            </Button>
          }
        >
          Use Download on a movie or episode. Saving must be turned on for its source in Settings → Recordings, and only for content your subscription lets you keep.
        </EmptyState>
      ) : (
        <>
          {queue.length > 0 && (
            <Section title="In progress" subtitle={`${queue.length} ${queue.length === 1 ? "item" : "items"}`}>
              <Card className="px-5 py-1">
                <ul aria-label="Download queue">
                  {queue.map((d) => (
                    <DownloadRow key={d.id} d={d} onRemove={setRemoving} />
                  ))}
                </ul>
              </Card>
            </Section>
          )}
          {done.length > 0 && (
            <Section title="Downloaded" subtitle={`${done.length} ${done.length === 1 ? "title" : "titles"} · ${formatBytes(done.reduce((n, d) => n + (d.bytesTotal ?? 0), 0))}`}>
              <Card className="px-5 py-1">
                <ul aria-label="Downloaded titles">
                  {done.map((d) => (
                    <DownloadRow key={d.id} d={d} onRemove={setRemoving} />
                  ))}
                </ul>
              </Card>
            </Section>
          )}
        </>
      )}
      <Dialog
        open={!!removing}
        onClose={() => setRemoving(null)}
        size="sm"
        title={`Remove “${removing?.title ?? ""}”?`}
        description="Delete the file from this computer, or only take it off this list."
        footer={
          <>
            <Button variant="ghost" onClick={() => setRemoving(null)}>
              Cancel
            </Button>
            <Button onClick={() => remove(false)}>Keep file</Button>
            <Button variant="primary" onClick={() => remove(true)}>
              Delete file
            </Button>
          </>
        }
      >
        {null}
      </Dialog>
    </div>
  );
}
