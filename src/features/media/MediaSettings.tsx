// Settings → Recordings: where recordings and downloads go, recording
// padding, how many jobs run at once, and which sources allow saving.
import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";

import type { MediaSettings as Settings } from "@/bindings/MediaSettings";
import type { SourceSaving } from "@/bindings/SourceSaving";
import { call, isTauri } from "@/lib/ipc";
import { queryClient } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { Card, FieldRow, Switch } from "@/ui/primitives";
import { Select } from "@/ui/Select";
import { attempt, formatBytes, mediaKeys, useMediaSettings, useMediaSources } from "./mediaData";

const FIELD = "focus-ring h-control rounded-md border border-line-2 bg-surface-2/80 px-3 text-sm placeholder:text-ink-4";
const USE_LABEL = { playback: "watching", tile: "multi-view", recording: "recording", download: "downloading" } as const;

const options = (values: number[], unit: string) => values.map((v) => ({ value: String(v), label: `${v} ${unit}` }));

function FolderField({ label, value, used, free, onSave }: { label: string; value: string | null; used: string; free: number | null; onSave: (dir: string | null) => void }) {
  const [text, setText] = useState(value ?? "");
  useEffect(() => setText(value ?? ""), [value]);
  const changed = text.trim() !== (value ?? "");
  return (
    <div className="flex flex-col gap-2 py-3.5 not-last:border-b not-last:border-line">
      <div className="text-sm font-medium">{label}</div>
      <div className="flex gap-2">
        <input aria-label={label} value={text} onChange={(e) => setText(e.target.value)} placeholder={used} className={`${FIELD} min-w-0 flex-1`} spellCheck={false} />
        <Button size="sm" disabled={!changed} onClick={() => onSave(text.trim() || null)}>
          Save
        </Button>
      </div>
      <div className="text-xs text-ink-3">
        Using {used}
        {free != null && ` · ${formatBytes(free)} free`}
      </div>
    </div>
  );
}

function SourceRow({ s, inUse }: { s: SourceSaving; inUse: string }) {
  const [limit, setLimit] = useState(s.maxConnections != null ? String(s.maxConnections) : "");
  useEffect(() => setLimit(s.maxConnections != null ? String(s.maxConnections) : ""), [s.maxConnections]);
  const save = (allowSaving: boolean, max: number | null) =>
    void attempt(async () => {
      const next = await call("media_source_set", { providerId: s.providerId, allowSaving, maxConnections: max });
      queryClient.setQueryData(mediaKeys.sources, next);
    });
  const parsed = limit.trim() === "" ? null : Number(limit);
  const valid = parsed === null || (Number.isInteger(parsed) && parsed >= 1 && parsed <= 20);
  return (
    <div className="flex flex-col gap-3 py-3.5 not-last:border-b not-last:border-line">
      <div className="flex items-center gap-3">
        <div className="min-w-0 flex-1">
          <div className="truncate text-sm font-semibold">{s.name}</div>
          <div className="text-xs text-ink-3">{inUse || "No connection in use"}</div>
        </div>
        <span className="text-xs text-ink-3">Allow saving</span>
        <Switch checked={s.allowSaving} label={`Allow saving from ${s.name}`} onChange={(on) => save(on, s.maxConnections)} />
      </div>
      <div className="flex items-center gap-2 text-xs text-ink-3">
        <label htmlFor={`limit-${s.providerId}`}>Connections at once</label>
        <input
          id={`limit-${s.providerId}`}
          inputMode="numeric"
          value={limit}
          onChange={(e) => setLimit(e.target.value)}
          placeholder={s.reportedConnections ? String(s.reportedConnections) : "No limit"}
          className={`${FIELD} h-8 w-24`}
        />
        <Button size="sm" variant="ghost" disabled={!valid || parsed === s.maxConnections} onClick={() => save(s.allowSaving, parsed)}>
          Save
        </Button>
        {s.reportedConnections ? <span>Your account reports {s.reportedConnections}.</span> : null}
      </div>
    </div>
  );
}

export function MediaSettings() {
  const view = useMediaSettings();
  const sources = useMediaSources();
  const connections = useQuery({ queryKey: mediaKeys.connections, queryFn: () => call("media_connections"), enabled: isTauri(), refetchInterval: 5000 });
  const settings = view.data?.settings;
  const save = (patch: Partial<Settings>) => {
    if (!settings) return;
    void attempt(async () => {
      const next = await call("media_settings_set", { settings: { ...settings, ...patch } });
      queryClient.setQueryData(mediaKeys.settings, next);
    });
  };
  const inUse = (provider: string) =>
    (connections.data ?? [])
      .filter((c) => c.providerId === provider && c.count > 0)
      .map((c) => `${c.count} ${USE_LABEL[c.kind]}`)
      .join(" · ");

  if (!isTauri()) return <p className="text-sm text-ink-3">Recordings and downloads are available in the desktop app.</p>;
  if (view.isError) return <p className="text-sm text-ink-2">Could not load these settings.</p>;
  if (!settings || !view.data) return null;
  return (
    <div className="flex max-w-[760px] flex-col gap-8">
      <section>
        <h2 className="text-lg font-semibold">Saving from your sources</h2>
        <p className="mt-0.5 text-sm text-ink-3">
          Turn saving on only for sources whose subscription allows you to record or keep its content. TUNR never saves encrypted or protected
          streams, and keeps within each source's number of connections: watching always comes first, and downloads pause to make room.
        </p>
        <Card className="mt-3 px-5 py-1">
          {(sources.data ?? []).map((s) => (
            <SourceRow key={s.providerId} s={s} inUse={inUse(s.providerId)} />
          ))}
          {sources.data?.length === 0 && <p className="py-3.5 text-sm text-ink-3">No sources yet.</p>}
        </Card>
      </section>
      <section>
        <h2 className="text-lg font-semibold">Recordings</h2>
        <Card className="mt-3 px-5 py-1">
          <FolderField label="Recordings folder" value={settings.recordingDir} used={view.data.recordingDir} free={view.data.recordingFree} onSave={(recordingDir) => save({ recordingDir })} />
          <FieldRow label="Start early" description="Recorded before a programme's listed start.">
            <Select label="Start early" value={String(settings.padBeforeMin)} options={options([0, 1, 2, 5, 10, 15, 30], "min")} onChange={(v) => save({ padBeforeMin: Number(v) })} />
          </FieldRow>
          <FieldRow label="End late" description="Recorded after a programme's listed end.">
            <Select label="End late" value={String(settings.padAfterMin)} options={options([0, 2, 5, 10, 15, 30, 60], "min")} onChange={(v) => save({ padAfterMin: Number(v) })} />
          </FieldRow>
          <FieldRow label="Record now length" description="Used when the guide has nothing on the channel.">
            <Select label="Record now length" value={String(settings.recordMinutes)} options={options([15, 30, 60, 90, 120, 180, 240], "min")} onChange={(v) => save({ recordMinutes: Number(v) })} />
          </FieldRow>
        </Card>
      </section>
      <section>
        <h2 className="text-lg font-semibold">Downloads</h2>
        <Card className="mt-3 px-5 py-1">
          <FolderField label="Downloads folder" value={settings.downloadDir} used={view.data.downloadDir} free={view.data.downloadFree} onSave={(downloadDir) => save({ downloadDir })} />
          <FieldRow label="Downloads at once" description="Each uses one of its source's connections.">
            <Select label="Downloads at once" value={String(settings.maxDownloads)} options={options([1, 2, 3], "at once")} onChange={(v) => save({ maxDownloads: Number(v) })} />
          </FieldRow>
        </Card>
      </section>
      <section>
        <h2 className="text-lg font-semibold">Multi-view</h2>
        <Card className="mt-3 px-5 py-1">
          <FieldRow label="Most channels" description="Each channel is a separate player and connection; fewer is lighter on this computer.">
            <Select label="Most channels" value={String(settings.multiviewMax)} options={options([2, 3, 4], "channels")} onChange={(v) => save({ multiviewMax: Number(v) })} />
          </FieldRow>
        </Card>
      </section>
    </div>
  );
}
