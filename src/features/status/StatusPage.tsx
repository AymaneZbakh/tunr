import type { ReactNode } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { Send } from "lucide-react";

import { call, IpcCallError } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Card } from "@/ui/primitives";
import { BackgroundJobs, DatabaseHealth } from "./DataHealth";

function Row({ label, children }: { label: string; children: ReactNode }) {
  return (
    <div className="flex gap-6 py-2 text-sm not-last:border-b not-last:border-line">
      <dt className="w-40 shrink-0 text-ink-3">{label}</dt>
      <dd className="min-w-0 break-all text-ink-2">{children}</dd>
    </div>
  );
}

function Dot({ ok }: { ok: boolean | undefined }) {
  return <span className={cn("mr-2 inline-block size-1.5 rounded-full align-middle", ok === undefined ? "bg-ink-4" : ok ? "bg-gold" : "bg-ink-3")} />;
}

function ErrorText({ error }: { error: unknown }) {
  if (!error) return null;
  return (
    <p role="alert" className="mt-2 rounded-md border border-line-2 px-3 py-2 text-sm text-ink-2">
      {error instanceof IpcCallError ? `${error.kind}: ${error.message}` : String(error)}
    </p>
  );
}

function Group({ title, children }: { title: string; children: ReactNode }) {
  return (
    <section>
      <h2 className="mb-2 text-lg font-semibold">{title}</h2>
      <Card className="px-5 py-2">{children}</Card>
    </section>
  );
}

/** Foundation checks: IPC round trip, database, playback engine, paths. */
export function DiagnosticsPanel() {
  const diagnostics = useQuery({ queryKey: queryKeys.diagnostics, queryFn: () => call("diagnostics_get") });
  const ping = useMutation({
    mutationFn: async () => {
      const started = performance.now();
      const res = await call("app_ping", { request: { message: "hello from React" } });
      return { ...res, roundTripMs: performance.now() - started };
    },
  });
  const d = diagnostics.data;

  return (
    <div className="grid max-w-[1100px] grid-cols-2 gap-6 max-[1280px]:grid-cols-1">
      <Group title="Frontend ↔ Rust IPC">
        <div className="flex items-center gap-3 py-2">
          <Button icon={<Send size={14} />} onClick={() => ping.mutate()} disabled={ping.isPending}>
            Send ping
          </Button>
          {ping.data && (
            <span className="text-sm text-ink-2" data-testid="ping-result">
              <Dot ok /> {ping.data.reply} · v{ping.data.backendVersion} · {ping.data.roundTripMs.toFixed(1)} ms
            </span>
          )}
        </div>
        <ErrorText error={ping.error} />
      </Group>

      <Group title="Database">
        {d ? (
          <dl>
            <Row label="Schema version">v{d.schemaVersion}</Row>
            <Row label="SQLite">{d.sqliteVersion}</Row>
            <Row label="FTS5">
              <Dot ok={d.fts5} />
              {d.fts5 ? "available" : "missing"}
            </Row>
            <Row label="File">{d.databasePath}</Row>
          </dl>
        ) : (
          <p className="py-2 text-sm text-ink-3">{diagnostics.isPending ? "Loading…" : "Unavailable"}</p>
        )}
        <ErrorText error={diagnostics.error} />
      </Group>

      <Group title="Playback engine">
        {d && (
          <dl>
            <Row label="libmpv">
              <Dot ok={d.playback.available} />
              {d.playback.available ? "loaded" : "not available"}
            </Row>
            {d.playback.clientApi && <Row label="Client API">{d.playback.clientApi}</Row>}
            {d.playback.libraryPath && <Row label="Library">{d.playback.libraryPath}</Row>}
            {d.playback.error && <Row label="Error">{d.playback.error}</Row>}
          </dl>
        )}
      </Group>

      <DatabaseHealth />
      <BackgroundJobs />

      <Group title="Application">
        {d && (
          <dl>
            <Row label="Version">{d.appVersion}</Row>
            <Row label="Data folder">{d.dataDir}</Row>
            <Row label="Logs">{d.logDir}</Row>
          </dl>
        )}
      </Group>
    </div>
  );
}
