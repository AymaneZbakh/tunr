// Database health and background jobs (Settings › Diagnostics).
// Talks only to typed commands; all checks run in the Rust services.
import { useEffect, type ReactNode } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { listen } from "@tauri-apps/api/event";
import { Ban, DatabaseZap, Play } from "lucide-react";

import type { JobView } from "@/bindings/JobView";
import type { MaintenanceJob } from "@/bindings/MaintenanceJob";
import { call, IpcCallError } from "@/lib/ipc";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Badge, Card, ProgressBar } from "@/ui/primitives";
import { Select } from "@/ui/Select";

const JOBS: { value: MaintenanceJob; label: string }[] = [
  { value: "integrityCheck", label: "Integrity check" },
  { value: "cachePurge", label: "Purge expired cache" },
  { value: "epgPrune", label: "Prune old guide data" },
  { value: "rebuildSearch", label: "Rebuild search index" },
];

const KIND_LABEL: Record<string, string> = {
  "maintenance.integrity_check": "Integrity check",
  "maintenance.cache_purge": "Cache purge",
  "maintenance.epg_prune": "Guide cleanup",
  "maintenance.rebuild_search": "Search index rebuild",
};

function Group({ title, action, children }: { title: string; action?: ReactNode; children: ReactNode }) {
  return (
    <section>
      <div className="mb-2 flex items-center justify-between gap-3">
        <h2 className="text-lg font-semibold">{title}</h2>
        {action}
      </div>
      <Card className="px-5 py-3">{children}</Card>
    </section>
  );
}

function when(sec: number | null): string {
  if (!sec) return "—";
  return new Date(sec * 1000).toLocaleString(undefined, { hour: "2-digit", minute: "2-digit", day: "numeric", month: "short" });
}

export function DatabaseHealth() {
  const check = useMutation({ mutationFn: () => call("db_integrity_check") });
  const r = check.data;
  return (
    <Group
      title="Database health"
      action={
        <Button size="sm" icon={<DatabaseZap size={13} />} onClick={() => check.mutate()} disabled={check.isPending}>
          {check.isPending ? "Checking…" : "Run check"}
        </Button>
      }
    >
      {!r && !check.error && <p className="py-2 text-sm text-ink-3">Checks structure, foreign keys and the search index.</p>}
      {r && (
        <dl className="grid grid-cols-2 gap-x-6 gap-y-2 py-1 text-sm">
          <dt className="text-ink-3">Result</dt>
          <dd>{r.ok ? <Badge tone="gold">Healthy</Badge> : <Badge tone="outline">Problems found</Badge>}</dd>
          <dt className="text-ink-3">Schema</dt>
          <dd className="text-ink-2">v{r.schemaVersion}</dd>
          <dt className="text-ink-3">Structure</dt>
          <dd className="text-ink-2">{r.integrity.join(", ")}</dd>
          <dt className="text-ink-3">Foreign keys</dt>
          <dd className="text-ink-2">{r.foreignKeyViolations.length === 0 ? "ok" : `${r.foreignKeyViolations.length} violations`}</dd>
          <dt className="text-ink-3">Search index</dt>
          <dd className="text-ink-2">
            {r.searchIndexOk && r.searchIndexOrphans === 0 ? "ok" : `${r.searchIndexOrphans} stale entries`}
          </dd>
          <dt className="text-ink-3">Size</dt>
          <dd className="text-ink-2">{(r.sizeBytes / 1024).toFixed(0)} KB</dd>
        </dl>
      )}
      {check.error && (
        <p role="alert" className="py-2 text-sm text-ink-2">
          {check.error instanceof IpcCallError ? `${check.error.kind}: ${check.error.message}` : String(check.error)}
        </p>
      )}
    </Group>
  );
}

export function BackgroundJobs() {
  const queryClient = useQueryClient();
  const jobs = useQuery({ queryKey: ["jobs"], queryFn: () => call("jobs_list", { limit: 12 }) });
  const run = useMutation({
    mutationFn: (job: MaintenanceJob) => call("job_run", { job }),
    onSuccess: () => void queryClient.invalidateQueries({ queryKey: ["jobs"] }),
  });

  // Live updates pushed by the job service.
  useEffect(() => {
    const off = listen<JobView>("jobs://updated", () => void queryClient.invalidateQueries({ queryKey: ["jobs"] }));
    return () => void off.then((f) => f()).catch(() => undefined);
  }, [queryClient]);

  return (
    <Group
      title="Background jobs"
      action={
        <Select<MaintenanceJob>
          label="Run"
          icon={<Play />}
          value={JOBS[0]!.value}
          options={JOBS}
          onChange={(v) => run.mutate(v)}
          menuLabel="Run maintenance now"
        />
      }
    >
      {jobs.data && jobs.data.length === 0 && <p className="py-2 text-sm text-ink-3">No jobs yet.</p>}
      <ol className="flex flex-col">
        {jobs.data?.map((j) => (
          <li key={j.id} className="flex items-center gap-3 py-2 text-sm not-last:border-b not-last:border-line">
            <span
              className={cn(
                "size-1.5 shrink-0 rounded-full",
                j.state === "running" ? "bg-gold" : j.state === "succeeded" ? "bg-ink-3" : j.state === "failed" ? "bg-ink" : "bg-ink-4",
              )}
            />
            <div className="min-w-0 flex-1">
              <div className="flex items-center gap-2">
                <span className="font-medium">{KIND_LABEL[j.kind] ?? j.kind}</span>
                <Badge tone={j.state === "running" ? "gold" : "outline"}>{j.state}</Badge>
              </div>
              <div className="truncate text-xs text-ink-3">
                {j.error ?? j.message ?? (j.state === "queued" ? `Scheduled ${when(j.scheduledAt)}` : "")}
              </div>
              {j.state === "running" && j.progress !== null && <ProgressBar value={j.progress} className="mt-1.5" />}
            </div>
            <span className="shrink-0 text-xs text-ink-4 tabular-nums">{when(j.finishedAt ?? j.startedAt ?? j.scheduledAt)}</span>
            {(j.state === "queued" || j.state === "running") && (
              <IconButton label="Cancel job" size="sm" onClick={() => void call("job_cancel", { id: j.id })}>
                <Ban size={14} />
              </IconButton>
            )}
          </li>
        ))}
      </ol>
    </Group>
  );
}
