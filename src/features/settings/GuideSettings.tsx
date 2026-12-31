// TV guide settings: guides added by address (XMLTV, gzip accepted), and a
// time correction for each guide, including sources' own.
import { useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Plus, RefreshCw, Trash2 } from "lucide-react";

import type { GuideSourceView } from "@/bindings/GuideSourceView";
import { useProviders } from "@/features/library/catalog";
import { call, isTauri } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { Button, IconButton } from "@/ui/Button";
import { Card, FieldRow, Switch } from "@/ui/primitives";
import { Select } from "@/ui/Select";
import { UnmatchedGuide } from "./UnmatchedGuide";

const guideKey = ["guide-sources"] as const;

/** −12 h … +12 h in half hours. */
const OFFSETS = Array.from({ length: 49 }, (_, i) => (i - 24) * 30).map((m) => ({
  value: String(m),
  label: m === 0 ? "No correction" : `${m > 0 ? "+" : "−"}${Math.floor(Math.abs(m) / 60)}:${String(Math.abs(m) % 60).padStart(2, "0")} h`,
}));

function statusLine(g: GuideSourceView): string {
  if (g.status === "syncing") return "Reading the guide…";
  if (g.status === "error") return g.error ?? "The last refresh failed";
  if (g.status === "never") return "Not read yet";
  const parts = [g.programmes != null ? `${g.programmes.toLocaleString()} programmes kept` : null, g.channels != null ? `${g.channels.toLocaleString()} channels listed` : null];
  return parts.filter(Boolean).join(" · ") || "Up to date";
}

export function GuideSettings() {
  const qc = useQueryClient();
  const guides = useQuery({
    queryKey: guideKey,
    enabled: isTauri(),
    queryFn: () => call("guide_sources_list"),
    refetchInterval: (q) => (q.state.data?.some((g) => g.status === "syncing") ? 1500 : false),
  });
  const providers = useProviders().data ?? [];
  const refresh = () => {
    void qc.invalidateQueries({ queryKey: guideKey });
    void qc.invalidateQueries({ queryKey: queryKeys.catalog });
  };
  const update = useMutation({
    mutationFn: ({ id, patch }: { id: number; patch: { enabled?: boolean; offsetMin?: number } }) =>
      call("guide_source_update", { id, patch: { name: null, enabled: patch.enabled ?? null, offsetMin: patch.offsetMin ?? null } }),
    onSettled: refresh,
  });
  const remove = useMutation({ mutationFn: (id: number) => call("guide_source_remove", { id }), onSettled: refresh });
  const reload = useMutation({ mutationFn: (id: number) => call("guide_source_refresh", { id }), onSettled: refresh });
  const playlistOffset = useMutation({
    mutationFn: ({ playlistId, minutes }: { playlistId: string; minutes: number }) => call("playlist_set_guide_offset", { playlistId, minutes }),
    onSettled: () => {
      void qc.invalidateQueries({ queryKey: queryKeys.providers });
      void qc.invalidateQueries({ queryKey: queryKeys.catalog });
    },
  });

  const playlists = providers.flatMap((p) => p.playlists.map((pl) => ({ ...pl, label: p.playlists.length > 1 ? `${p.name} · ${pl.name}` : p.name })));

  return (
    <div className="flex max-w-[760px] flex-col gap-8">
      <section>
        <h2 className="text-lg font-semibold">Added guides</h2>
        <p className="mt-0.5 text-sm text-ink-3">
          XMLTV guides by address, next to the ones your sources publish. TUNR keeps only programmes for channels you have, refreshes them in the
          background, and never sends your source sign-in to these addresses.
        </p>
        <Card className="mt-3 px-5 py-1">
          {(guides.data ?? []).map((g) => (
            <div key={g.id} className="flex flex-col gap-2 border-b border-line py-3.5 last:border-0">
              <div className="flex items-center gap-3">
                <div className="min-w-0 flex-1">
                  <div className="truncate text-sm font-semibold">{g.name}</div>
                  <div className="truncate text-2xs text-ink-4">{g.url}</div>
                </div>
                <Switch checked={g.enabled} label={`Use ${g.name}`} onChange={(enabled) => update.mutate({ id: g.id, patch: { enabled } })} />
                <IconButton size="sm" label="Refresh now" disabled={g.status === "syncing"} onClick={() => reload.mutate(g.id)}>
                  <RefreshCw size={14} className={g.status === "syncing" ? "animate-spin" : ""} />
                </IconButton>
                <IconButton size="sm" label="Remove guide" onClick={() => remove.mutate(g.id)}>
                  <Trash2 size={14} />
                </IconButton>
              </div>
              <div className="flex items-center gap-3">
                <span className={g.status === "error" ? "flex-1 text-xs text-danger" : "flex-1 text-xs text-ink-3"}>{statusLine(g)}</span>
                <Select
                  label="Time correction"
                  value={String(g.offsetMin)}
                  options={OFFSETS}
                  onChange={(v) => update.mutate({ id: g.id, patch: { offsetMin: Number(v) } })}
                  menuLabel="Shift programme times"
                />
              </div>
            </div>
          ))}
          {guides.data?.length === 0 && <p className="py-4 text-sm text-ink-4">No guides added.</p>}
          <AddGuide onAdded={refresh} />
        </Card>
      </section>

      {playlists.length > 0 && (
        <section>
          <h2 className="text-lg font-semibold">Sources' own guides</h2>
          <p className="mt-0.5 text-sm text-ink-3">Shift a source's programme times when its guide is off by a time zone.</p>
          <Card className="mt-3 px-5 py-1">
            {playlists.map((pl) => (
              <FieldRow key={pl.id} label={pl.label} description={pl.epgStatus === "ok" ? "Guide read" : pl.epgStatus === "error" ? (pl.epgError ?? "Guide failed") : pl.epgStatus === "syncing" ? "Reading the guide…" : "No guide read yet"}>
                <Select
                  label="Time correction"
                  value={String(pl.epgOffsetMin)}
                  options={OFFSETS}
                  onChange={(v) => playlistOffset.mutate({ playlistId: pl.id, minutes: Number(v) })}
                  menuLabel="Shift programme times"
                />
              </FieldRow>
            ))}
          </Card>
        </section>
      )}

      <UnmatchedGuide />
    </div>
  );
}

function AddGuide({ onAdded }: { onAdded: () => void }) {
  const [name, setName] = useState("");
  const [url, setUrl] = useState("");
  const add = useMutation({
    mutationFn: () => call("guide_source_add", { name, url }),
    onSuccess: () => {
      setName("");
      setUrl("");
      onAdded();
    },
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    if (url.trim()) add.mutate();
  };
  return (
    <form onSubmit={submit} className="flex flex-col gap-2 py-3.5">
      <div className="flex gap-2">
        <input
          value={name}
          onChange={(e) => setName(e.target.value)}
          placeholder="Name (optional)"
          aria-label="Guide name"
          className="focus-ring h-control w-44 rounded-md border border-line-2 bg-surface-2/80 px-3 text-sm placeholder:text-ink-4"
        />
        <input
          value={url}
          onChange={(e) => setUrl(e.target.value)}
          placeholder="https://example.com/guide.xml.gz"
          aria-label="Guide address"
          inputMode="url"
          className="focus-ring h-control min-w-0 flex-1 rounded-md border border-line-2 bg-surface-2/80 px-3 text-sm placeholder:text-ink-4"
        />
        <Button type="submit" icon={<Plus size={14} />} disabled={!url.trim() || add.isPending}>
          Add guide
        </Button>
      </div>
      {add.error && <p className="text-xs text-danger">{(add.error as Error).message}</p>}
    </form>
  );
}
