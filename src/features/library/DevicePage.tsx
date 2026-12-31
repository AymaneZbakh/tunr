import type { ReactNode } from "react";
import { useQuery } from "@tanstack/react-query";

import { useSourceDialog } from "@/features/sources/SourceDialog";
import { SourcesPanel } from "@/features/sources/SourcesPanel";
import { isTauri } from "@/lib/ipc";
import { Cable, Database, Download, FolderOpen, MonitorPlay, Plus, Tv } from "lucide-react";

import { call } from "@/lib/ipc";
import { plural } from "@/lib/format";
import { queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Badge } from "@/ui/primitives";
import { PageHeader } from "@/ui/Section";
import { Tooltip } from "@/ui/Tooltip";
import { useActiveLibrary, useProviders } from "./catalog";

function StatusCard({
  icon,
  title,
  status,
  ok,
  children,
  action,
  className,
}: {
  icon: ReactNode;
  title: string;
  status: string;
  ok?: boolean | undefined;
  children: ReactNode;
  action?: ReactNode;
  className?: string;
}) {
  return (
    <section className={cn("panel flex flex-col rounded-xl p-5", className)}>
      <div className="flex items-center gap-3">
        <span className="grid size-9 place-items-center rounded-md bg-[rgb(var(--rgb-ink)/0.05)] text-ink-2 [&>svg]:size-[18px]">{icon}</span>
        <div className="min-w-0 flex-1">
          <h2 className="text-base font-semibold">{title}</h2>
          <div className="flex items-center gap-1.5 text-xs text-ink-3">
            <span className={cn("size-1.5 rounded-full", ok === undefined ? "bg-ink-4" : ok ? "bg-gold" : "bg-ink-3")} />
            {status}
          </div>
        </div>
        {action}
      </div>
      <dl className="mt-4 flex flex-col gap-2 border-t border-line pt-4 text-sm">{children}</dl>
    </section>
  );
}

function Stat({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex justify-between gap-4">
      <dt className="text-ink-3">{label}</dt>
      <dd className="min-w-0 truncate text-right text-ink-2 tabular-nums">{children}</dd>
    </div>
  );
}

export function DevicePage() {
  const { mode, totals, playlist } = useActiveLibrary();
  const d = useQuery({ queryKey: queryKeys.diagnostics, queryFn: () => call("diagnostics_get") }).data;
  const providers = useProviders().data ?? [];
  const addSource = useSourceDialog((s) => s.show);
  const byKind = (k: string) => providers.filter((p) => p.kind === k).length;
  const preview = mode === "preview";
  const libraryStatus = preview ? "Showing development preview data" : mode === "db" ? (playlist?.name ?? "Imported") : "Empty";
  const count = (n: number | undefined) => (n ?? 0).toLocaleString();

  return (
    <div className="flex flex-col gap-6">
      <PageHeader subtitle="Sources, local library and storage on this computer." />
      {providers.length > 0 && (
        <section aria-label="Your sources" className="panel rounded-xl px-5 py-1">
          <SourcesPanel />
        </section>
      )}
      <div className="grid grid-cols-2 gap-4 max-[1000px]:grid-cols-1">
        <StatusCard
          icon={<Cable />}
          title="Sources"
          status={providers.length ? `${providers.length} connected` : "No sources connected"}
          ok={providers.length ? true : undefined}
          action={
            isTauri() ? (
              <Button size="sm" icon={<Plus size={13} />} onClick={() => addSource()}>
                Add source
              </Button>
            ) : (
              <Tooltip label="Sources can be added in the desktop app">
                <span>
                  <Button size="sm" icon={<Plus size={13} />} disabled>
                    Add source
                  </Button>
                </span>
              </Tooltip>
            )
          }
        >
          <Stat label="M3U / M3U8 playlists">{byKind("m3u")}</Stat>
          <Stat label="Xtream Codes accounts">{byKind("xtream")}</Stat>
          <Stat label="Portals">{byKind("stalker")}</Stat>
        </StatusCard>

        <StatusCard icon={<Tv />} title="Library" status={libraryStatus} ok={mode === "db" ? true : preview ? undefined : false}>
          <Stat label="Channels">{preview ? <>{count(totals?.channels)} <Badge tone="gold">Preview</Badge></> : count(totals?.channels)}</Stat>
          <Stat label="Movies">{count(totals?.movies)}</Stat>
          <Stat label="Series">{count(totals?.series)}</Stat>
        </StatusCard>

        <StatusCard icon={<Database />} title="Database" status={d ? `Schema v${d.schemaVersion}` : "Checking…"} ok={d ? true : undefined}>
          <Stat label="SQLite">{d?.sqliteVersion ?? "…"}</Stat>
          <Stat label="Full-text search">{d ? (d.fts5 ? "FTS5 available" : "Unavailable") : "…"}</Stat>
          <Stat label="File">{d?.databasePath ?? "…"}</Stat>
        </StatusCard>

        <StatusCard
          icon={<MonitorPlay />}
          title="Playback engine"
          status={d ? (d.playback.available ? "libmpv ready" : "Not available") : "Checking…"}
          ok={d?.playback.available}
        >
          <Stat label="Client API">{d?.playback.clientApi ?? "—"}</Stat>
          <Stat label="Library">{d?.playback.libraryPath ?? d?.playback.error ?? "…"}</Stat>
        </StatusCard>

        <StatusCard icon={<Download />} title="Downloads and recordings" status="None">
          <Stat label="Downloads">{plural(0, "item")}</Stat>
          <Stat label="Recordings">{plural(0, "item")}</Stat>
        </StatusCard>

        <StatusCard icon={<FolderOpen />} title="Storage" status="Local application data">
          <Stat label="Data folder">{d?.dataDir ?? "…"}</Stat>
          <Stat label="Logs">{d?.logDir ?? "…"}</Stat>
        </StatusCard>
      </div>
    </div>
  );
}
