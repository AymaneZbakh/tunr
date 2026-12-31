// Settings tabs about the user's data: sources, privacy (what TUNR remembers
// about their viewing) and storage. Every action goes to the database and the
// figures shown are read back from it.
import { useState, type ReactNode } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Plus } from "lucide-react";

import { useNav } from "@/app/navStore";
import { useProviders } from "@/features/library/catalog";
import { GroupKinds, useHasGroups } from "@/features/sources/GroupKinds";
import { useSourceDialog } from "@/features/sources/SourceDialog";
import { SourcesPanel } from "@/features/sources/SourcesPanel";
import type { BackupInfo } from "@/bindings/BackupInfo";
import { call, IpcCallError, isTauri } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { Card, FieldRow } from "@/ui/primitives";
import { ParentalSettings } from "./ParentalSettings";
import { SettingsGroup } from "./SettingsPage";

const storageKey = ["storage"] as const;

export function formatBytes(n: number): string {
  if (n < 1024) return `${n} B`;
  if (n < 1024 * 1024) return `${Math.round(n / 1024)} KB`;
  if (n < 1024 ** 3) return `${(n / 1024 ** 2).toFixed(n < 100 * 1024 ** 2 ? 1 : 0)} MB`;
  return `${(n / 1024 ** 3).toFixed(2)} GB`;
}

const errorText = (e: unknown) => (e instanceof IpcCallError ? e.message : e instanceof Error ? e.message : String(e));

/** A row whose button runs one database action, asking first when it removes something. */
function ActionRow({
  label,
  description,
  button,
  confirm,
  run,
  done,
}: {
  label: string;
  description: string;
  button: string;
  /** Asks before running: the dialog's title and what it removes. */
  confirm?: { title: string; body: string };
  run: () => Promise<unknown>;
  done: (result: unknown) => string;
}) {
  const [asking, setAsking] = useState(false);
  const action = useMutation({ mutationFn: run, onSettled: () => setAsking(false) });
  const status = action.isPending ? "Working…" : action.isError ? errorText(action.error) : action.isSuccess ? done(action.data) : null;
  return (
    <FieldRow label={label} description={description}>
      {status && (
        <span role="status" className={action.isError ? "text-xs text-ink-2" : "text-xs text-gold"}>
          {status}
        </span>
      )}
      <Button size="sm" disabled={action.isPending || !isTauri()} onClick={() => (confirm ? setAsking(true) : action.mutate())}>
        {button}
      </Button>
      {confirm && (
        <Dialog
          open={asking}
          onClose={() => setAsking(false)}
          size="sm"
          title={confirm.title}
          description={confirm.body}
          footer={
            <>
              <Button variant="ghost" onClick={() => setAsking(false)}>
                Cancel
              </Button>
              <Button variant="primary" disabled={action.isPending} onClick={() => action.mutate()}>
                {button}
              </Button>
            </>
          }
        >
          {null}
        </Dialog>
      )}
    </FieldRow>
  );
}

const refreshCatalog = () => void queryClient.invalidateQueries({ queryKey: queryKeys.catalog });
const n = (v: unknown) => (typeof v === "number" ? v : 0);

/* ---------------------------------------------------------------- sources */

export function SourcesSettings() {
  const providers = useProviders();
  const add = useSourceDialog((s) => s.show);
  const setView = useNav((s) => s.setView);
  const list = providers.data ?? [];
  const hasGroups = useHasGroups();
  return (
    <div className="flex flex-col gap-8">
      <section className="max-w-[760px]">
        <div className="flex items-end justify-between gap-4">
          <div>
            <h2 className="text-lg font-semibold">Sources</h2>
            <p className="mt-0.5 text-sm text-ink-3">Playlists and accounts TUNR imports from. Credentials are kept in Windows Credential Manager.</p>
          </div>
          <Button size="sm" icon={<Plus size={13} />} disabled={!isTauri()} onClick={() => add()}>
            Add source
          </Button>
        </div>
        <Card className="mt-3 px-5 py-1">
          {providers.isPending && isTauri() ? (
            <p className="py-4 text-sm text-ink-3">Loading sources…</p>
          ) : providers.isError ? (
            <p className="py-4 text-sm text-ink-2">Could not load sources: {errorText(providers.error)}</p>
          ) : list.length === 0 ? (
            <p className="py-4 text-sm text-ink-3">No sources yet. Add an M3U playlist or an Xtream Codes account to build your library.</p>
          ) : (
            <SourcesPanel />
          )}
        </Card>
      </section>
      {hasGroups && (
        <SettingsGroup
          title="Playlist groups"
          description="If a playlist group landed in the wrong section, choose what it holds. The choice stays after refreshes."
        >
          <GroupKinds />
        </SettingsGroup>
      )}
      <SettingsGroup title="Refresh and versions" description="How often sources refresh and which version of a title plays first are under Playback.">
        <FieldRow label="Background refresh, preferred language and quality">
          <Button size="sm" variant="ghost" onClick={() => useNav.getState().openSettings("playback")}>
            Open Playback settings
          </Button>
        </FieldRow>
        <FieldRow label="Library on this computer" description="Source status, database and playback engine details.">
          <Button size="sm" variant="ghost" onClick={() => setView("library")}>
            Open
          </Button>
        </FieldRow>
      </SettingsGroup>
    </div>
  );
}

/* ---------------------------------------------------------------- privacy */

export function PrivacySettings() {
  const openSettings = useNav((s) => s.openSettings);
  return (
    <div className="flex flex-col gap-8">
      <SettingsGroup title="Viewing activity" description="Kept only on this computer, in TUNR's database. Nothing is sent anywhere.">
        <ActionRow
          label="Watch history"
          description="Channels, movies and episodes you played, used for History, Home and recommendations."
          button="Clear history"
          confirm={{ title: "Clear all watch history?", body: "Every play entry is removed. Resume points and watched marks are kept." }}
          run={() => call("history_clear_kind", { kind: null })}
          done={(r) => `Removed ${n(r).toLocaleString()} entries`}
        />
        <ActionRow
          label="Resume points and watched marks"
          description="Where you stopped in movies and episodes, and which you finished."
          button="Clear resume points"
          confirm={{ title: "Clear resume points?", body: "Movies and episodes will start from the beginning and lose their watched marks." }}
          run={() => call("progress_clear")}
          done={(r) => `Removed ${n(r).toLocaleString()} resume points`}
        />
        <ActionRow
          label="Recent searches"
          description="Shown when you open search with an empty field."
          button="Clear searches"
          run={() => call("search_forget", { text: null }).then((r) => (void queryClient.invalidateQueries({ queryKey: ["search-recent"] }), r))}
          done={(r) => `Removed ${n(r).toLocaleString()} searches`}
        />
      </SettingsGroup>
      <ParentalSettings />
      <SettingsGroup title="Online services" description="TUNR contacts only your sources, their guides, and the metadata service you allow.">
        <FieldRow label="Online metadata" description="Posters, plots and ratings looked up online by title. Turn the lookups off under Metadata.">
          <Button size="sm" variant="ghost" onClick={() => openSettings("metadata")}>
            Open Metadata settings
          </Button>
        </FieldRow>
      </SettingsGroup>
    </div>
  );
}

/* ---------------------------------------------------------------- storage */

function Figure({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex flex-col">
      <span className="text-2xs font-semibold text-ink-4">{label}</span>
      <span className="text-sm text-ink tabular-nums">{children}</span>
    </div>
  );
}

export function StorageSettings() {
  const info = useQuery({ queryKey: storageKey, queryFn: () => call("storage_info"), enabled: isTauri() });
  const refresh = () => void queryClient.invalidateQueries({ queryKey: storageKey });
  const d = info.data;
  const num = (v: number | undefined) => (v ?? 0).toLocaleString();
  return (
    <div className="flex flex-col gap-8">
      <section className="max-w-[760px]">
        <h2 className="text-lg font-semibold">Library database</h2>
        <p className="mt-0.5 text-sm text-ink-3">Everything TUNR keeps is in one SQLite file on this computer.</p>
        <Card className="mt-3 px-5 py-4">
          {!isTauri() ? (
            <p className="text-sm text-ink-3">Available in the desktop app.</p>
          ) : info.isPending ? (
            <p className="text-sm text-ink-3">Measuring…</p>
          ) : info.isError ? (
            <p className="text-sm text-ink-2">
              Could not read storage: {errorText(info.error)}{" "}
              <Button size="sm" variant="ghost" onClick={refresh}>
                Try again
              </Button>
            </p>
          ) : (
            d && (
              <div className="grid grid-cols-4 gap-x-6 gap-y-4 max-[900px]:grid-cols-2">
                <Figure label="Database size">{formatBytes(d.databaseBytes)}</Figure>
                <Figure label="Reclaimable">{formatBytes(d.reclaimableBytes)}</Figure>
                <Figure label="Cached responses · images">
                  {num(d.cacheEntries)} · {formatBytes(d.imageBytes)}
                </Figure>
                <Figure label="Guide programmes">{num(d.programs)}</Figure>
                <Figure label="Channels">{num(d.channels)}</Figure>
                <Figure label="Movies">{num(d.movies)}</Figure>
                <Figure label="Series · episodes">
                  {num(d.series)} · {num(d.episodes)}
                </Figure>
                <Figure label="History · resume points">
                  {num(d.historyEntries)} · {num(d.resumePoints)}
                </Figure>
              </div>
            )
          )}
        </Card>
      </section>
      <SettingsGroup title="Maintenance">
        <ActionRow
          label="Clear cached responses"
          description="Provider details fetched on demand (plots, episode lists). They are fetched again when needed."
          button="Clear cache"
          run={() => call("storage_clear_cache").finally(refresh)}
          done={(r) => `Removed ${n(r).toLocaleString()} entries`}
        />
        <ActionRow
          label="Clear cached images"
          description="Posters and logos kept for offline use. They are downloaded again when shown."
          button="Clear images"
          run={() => call("storage_clear_images").finally(refresh)}
          done={(r) => `Removed ${n(r).toLocaleString()} images`}
        />
        <ActionRow
          label="Compact database"
          description="Gives unused space back to the disk. May take a few seconds on large libraries."
          button="Compact"
          run={() => call("storage_compact").then((s) => (queryClient.setQueryData(storageKey, s), s))}
          done={(r) => `Done · ${formatBytes((r as { databaseBytes: number }).databaseBytes)}`}
        />
        <ActionRow
          label="Rebuild search index"
          description="Re-creates the index search uses for channels, titles, episodes and the guide. Use it if search misses things you know are there."
          button="Rebuild"
          run={() => call("search_rebuild").then(refreshCatalog)}
          done={() => "Index rebuilt"}
        />
      </SettingsGroup>
      <BackupsGroup />
    </div>
  );
}

/* ---------------------------------------------------------------- backups */

const backupsKey = ["backups"] as const;

function BackupsGroup() {
  const backups = useQuery({ queryKey: backupsKey, queryFn: () => call("backup_list"), enabled: isTauri() });
  const refresh = () => void queryClient.invalidateQueries({ queryKey: backupsKey });
  const list = backups.data ?? [];
  return (
    <SettingsGroup title="Backups">
      <ActionRow
        label="Back up library"
        description="Saves sources, favourites and folders, watch progress, history, guide settings and preferences. Passwords stay in Windows Credential Manager and are not included."
        button="Back up"
        run={() => call("backup_create").finally(refresh)}
        done={(r) => `Saved · ${formatBytes((r as BackupInfo).bytes)}`}
      />
      {backups.isError && <p className="py-3 text-sm text-ink-3">Could not list backups: {errorText(backups.error)}</p>}
      {list.map((b) => (
        <BackupRow key={b.name} backup={b} onChange={refresh} />
      ))}
    </SettingsGroup>
  );
}

function BackupRow({ backup, onChange }: { backup: BackupInfo; onChange: () => void }) {
  const [asking, setAsking] = useState<"restore" | "delete" | null>(null);
  const action = useMutation({
    mutationFn: (kind: "restore" | "delete") => (kind === "restore" ? call("backup_restore", { name: backup.name }) : call("backup_delete", { name: backup.name })),
    onSettled: () => (setAsking(null), onChange()),
  });
  const when = new Date(backup.createdAt * 1000).toLocaleString();
  const label = backup.beforeRestore ? `Library before a restore · ${when}` : when;
  const confirm =
    asking === "restore"
      ? {
          title: "Restore this backup?",
          body: "TUNR restarts and the library is replaced by this backup. The current library is kept as a backup, so this can be undone.",
          button: "Restore and restart",
        }
      : { title: "Delete this backup?", body: "The backup file is removed. This cannot be undone.", button: "Delete" };
  return (
    <FieldRow label={label} description={formatBytes(backup.bytes)}>
      {action.isError && (
        <span role="status" className="text-xs text-ink-2">
          {errorText(action.error)}
        </span>
      )}
      <Button size="sm" variant="ghost" disabled={action.isPending || !isTauri()} onClick={() => setAsking("delete")}>
        Delete
      </Button>
      <Button size="sm" disabled={action.isPending || !isTauri()} onClick={() => setAsking("restore")}>
        Restore
      </Button>
      <Dialog
        open={asking !== null}
        onClose={() => setAsking(null)}
        size="sm"
        title={confirm.title}
        description={confirm.body}
        footer={
          <>
            <Button variant="ghost" onClick={() => setAsking(null)}>
              Cancel
            </Button>
            <Button variant="primary" disabled={action.isPending} onClick={() => asking && action.mutate(asking)}>
              {action.isPending ? "Working…" : confirm.button}
            </Button>
          </>
        }
      >
        {null}
      </Dialog>
    </FieldRow>
  );
}
