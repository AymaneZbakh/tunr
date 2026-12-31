// Recordings: what is recording now, what is scheduled, and the recorded
// library. Recordings are made by the backend scheduler, also while this
// page is closed.
import { useState } from "react";
import { CircleDot, FolderOpen, Play, Plus, Settings2, Square, Trash2, X } from "lucide-react";

import { useNav } from "@/app/navStore";
import type { LibraryChannel } from "@/bindings/LibraryChannel";
import type { RecordingView } from "@/bindings/RecordingView";
import { formatClock } from "@/lib/format";
import { call, isTauri } from "@/lib/ipc";
import { queryClient } from "@/lib/queryClient";
import { Button, IconButton } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { ChannelLogo } from "@/ui/media";
import { Badge, Card, EmptyState, LiveDot } from "@/ui/primitives";
import { PageHeader, Section } from "@/ui/Section";
import { ChannelSearch } from "./ChannelPicker";
import { attempt, formatBytes, mediaKeys, playSaved, RECORDING_STATE, stopRecording, useMediaSettings, useRecordings } from "./mediaData";

const dayFmt = new Intl.DateTimeFormat(undefined, { weekday: "short", day: "numeric", month: "short" });
const refresh = () => {
  void queryClient.invalidateQueries({ queryKey: mediaKeys.recordings });
  void queryClient.invalidateQueries({ queryKey: mediaKeys.planned });
};

function windowLine(r: RecordingView): string {
  const pad = [r.padBeforeS > 0 && `${Math.round(r.padBeforeS / 60)} min before`, r.padAfterS > 0 && `${Math.round(r.padAfterS / 60)} min after`].filter(Boolean).join(", ");
  return `${dayFmt.format(r.startMs)} · ${formatClock(r.startMs)} – ${formatClock(r.endMs)}${pad ? ` (+ ${pad})` : ""}`;
}

function RecordingRow({ r, onRemove }: { r: RecordingView; onRemove: (r: RecordingView) => void }) {
  const live = r.state === "recording";
  const finished = r.state === "completed" || r.state === "partial" || r.state === "failed";
  return (
    <li className="flex items-center gap-4 py-3 not-last:border-b not-last:border-line">
      <ChannelLogo name={r.channelName} size={36} />
      <div className="min-w-0 flex-1">
        <div className="flex items-center gap-2">
          <span className="truncate text-sm font-medium">{r.title}</span>
          <Badge tone={live ? "gold" : "outline"} className="gap-1">
            {live && <LiveDot />}
            {RECORDING_STATE[r.state]}
          </Badge>
        </div>
        <div className="mt-0.5 truncate text-xs text-ink-3">
          {r.channelName} · {windowLine(r)}
          {r.bytes > 0 && ` · ${formatBytes(r.bytes)}`}
        </div>
        {r.error && <p className="mt-1 text-xs text-ink-3">{r.error}</p>}
        {finished && r.path && !r.fileExists && r.bytes > 0 && <p className="mt-1 text-xs text-ink-3">The file is no longer in its folder.</p>}
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {r.fileExists && r.bytes > 0 && (
          <>
            <Button
              size="sm"
              variant={finished ? "primary" : "secondary"}
              icon={<Play size={12} fill="currentColor" />}
              onClick={() => void playSaved("recording", r.id, r.channelId != null ? { kind: "channel", id: r.channelId } : null, r.title)}
            >
              Play
            </Button>
            <IconButton label="Show in folder" size="sm" onClick={() => void attempt(() => call("media_reveal", { kind: "recording", id: r.id }))}>
              <FolderOpen size={14} />
            </IconButton>
          </>
        )}
        {live && (
          <Button size="sm" icon={<Square size={11} fill="currentColor" />} onClick={() => void stopRecording(r)}>
            Stop
          </Button>
        )}
        {r.state === "scheduled" && (
          <IconButton label="Cancel recording" size="sm" onClick={() => void stopRecording(r)}>
            <X size={14} />
          </IconButton>
        )}
        {finished && (
          <IconButton label="Remove" size="sm" onClick={() => onRemove(r)}>
            <Trash2 size={14} />
          </IconButton>
        )}
      </div>
    </li>
  );
}

const pad2 = (n: number) => String(n).padStart(2, "0");
const localDate = (d: Date) => `${d.getFullYear()}-${pad2(d.getMonth() + 1)}-${pad2(d.getDate())}`;
const localTime = (d: Date) => `${pad2(d.getHours())}:${pad2(d.getMinutes())}`;
const FIELD = "focus-ring h-control rounded-md border border-line-2 bg-surface-2/80 px-3 text-sm placeholder:text-ink-4";

/** A recording at a chosen time on a chosen channel. */
function NewRecordingDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const [channel, setChannel] = useState<LibraryChannel | null>(null);
  const start = new Date(Date.now() + 5 * 60_000);
  const [date, setDate] = useState(localDate(start));
  const [time, setTime] = useState(localTime(start));
  const [minutes, setMinutes] = useState(60);
  const [title, setTitle] = useState("");
  const [busy, setBusy] = useState(false);
  const close = () => {
    setChannel(null);
    setTitle("");
    onClose();
  };
  const startMs = new Date(`${date}T${time}`).getTime();
  const valid = !!channel && Number.isFinite(startMs) && minutes >= 1 && minutes <= 720;
  const save = async () => {
    if (!channel || !valid) return;
    setBusy(true);
    const ok = await attempt(async () => {
      await call("recording_schedule", {
        request: { channelId: channel.channelId, programId: null, title: title.trim() || null, startMs, endMs: startMs + minutes * 60_000, padBeforeMin: null, padAfterMin: null },
      });
      refresh();
    }, `Recording on ${channel.name} scheduled`);
    setBusy(false);
    if (ok) close();
  };
  return (
    <Dialog
      open={open}
      onClose={close}
      title="New recording"
      description={channel ? `On ${channel.name}` : "Choose a channel. To record a programme, pick it in the TV guide instead."}
      footer={
        channel ? (
          <>
            <Button variant="ghost" onClick={() => setChannel(null)}>
              Other channel
            </Button>
            <Button variant="primary" disabled={!valid || busy} onClick={() => void save()}>
              Schedule
            </Button>
          </>
        ) : undefined
      }
    >
      {channel ? (
        <div className="grid grid-cols-[auto_1fr] items-center gap-x-4 gap-y-3 text-sm">
          <label htmlFor="rec-date">Day</label>
          <input id="rec-date" type="date" value={date} onChange={(e) => setDate(e.target.value)} className={FIELD} />
          <label htmlFor="rec-time">Starts at</label>
          <input id="rec-time" type="time" value={time} onChange={(e) => setTime(e.target.value)} className={FIELD} />
          <label htmlFor="rec-length">Length (minutes)</label>
          <input id="rec-length" type="number" min={1} max={720} value={minutes} onChange={(e) => setMinutes(Number(e.target.value))} className={`${FIELD} w-28`} />
          <label htmlFor="rec-title">Name</label>
          <input id="rec-title" value={title} onChange={(e) => setTitle(e.target.value)} placeholder={channel.name} className={FIELD} maxLength={300} />
        </div>
      ) : (
        <ChannelSearch onPick={setChannel} />
      )}
    </Dialog>
  );
}

export function RecordingsPage() {
  const list = useRecordings();
  const settings = useMediaSettings().data;
  const openSettings = useNav((s) => s.openSettings);
  const setView = useNav((s) => s.setView);
  const [creating, setCreating] = useState(false);
  const [removing, setRemoving] = useState<RecordingView | null>(null);
  const items = list.data ?? [];
  const now = items.filter((r) => r.state === "recording");
  const upcoming = items.filter((r) => r.state === "scheduled");
  const library = items.filter((r) => r.state !== "recording" && r.state !== "scheduled");
  const remove = (deleteFile: boolean) => {
    const r = removing;
    setRemoving(null);
    if (r) void attempt(() => call("recording_remove", { id: r.id, deleteFile }).then(refresh), deleteFile ? `“${r.title}” deleted` : `“${r.title}” removed from the list`);
  };
  const section = (title: string, rows: RecordingView[], label: string) =>
    rows.length > 0 && (
      <Section title={title} subtitle={`${rows.length} ${rows.length === 1 ? "recording" : "recordings"}`}>
        <Card className="px-5 py-1">
          <ul aria-label={label}>
            {rows.map((r) => (
              <RecordingRow key={r.id} r={r} onRemove={setRemoving} />
            ))}
          </ul>
        </Card>
      </Section>
    );

  return (
    <div className="flex flex-col gap-8">
      <PageHeader
        subtitle={
          settings ? (
            <>
              Saved to <span className="text-ink">{settings.recordingDir}</span>
              {settings.recordingFree != null && <span className="text-ink-3"> · {formatBytes(settings.recordingFree)} free</span>}
            </>
          ) : (
            "Live TV recorded on this computer."
          )
        }
        actions={
          <>
            <Button size="sm" variant="ghost" icon={<Settings2 size={13} />} onClick={() => openSettings("recordings")}>
              Recording settings
            </Button>
            <Button size="sm" icon={<Plus size={13} />} disabled={!isTauri()} onClick={() => setCreating(true)}>
              New recording
            </Button>
          </>
        }
      />
      {!isTauri() ? (
        <EmptyState icon={<CircleDot />} title="Available in the desktop app" />
      ) : list.isError ? (
        <p className="text-sm text-ink-2">Could not load recordings.</p>
      ) : items.length === 0 && !list.isPending ? (
        <EmptyState
          icon={<CircleDot />}
          title="No recordings yet"
          actions={
            <Button size="sm" onClick={() => setView("live")}>
              Open the TV guide
            </Button>
          }
        >
          Record what is on now, a programme from the guide, or a time you choose. TUNR must be running to record, and saving must be turned on for the channel's source.
        </EmptyState>
      ) : (
        <>
          {section("Recording now", now, "Recording now")}
          {section("Scheduled", upcoming, "Scheduled recordings")}
          {section("Recorded", library, "Recorded")}
        </>
      )}
      <NewRecordingDialog open={creating} onClose={() => setCreating(false)} />
      <Dialog
        open={!!removing}
        onClose={() => setRemoving(null)}
        size="sm"
        title={`Remove “${removing?.title ?? ""}”?`}
        description="Delete the recording from this computer, or only take it off this list."
        footer={
          <>
            <Button variant="ghost" onClick={() => setRemoving(null)}>
              Cancel
            </Button>
            <Button onClick={() => remove(false)}>Keep file</Button>
            <Button variant="primary" disabled={!removing?.path} onClick={() => remove(true)}>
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
