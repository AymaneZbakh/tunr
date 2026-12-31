import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import type { IntegrityReport } from "@/bindings/IntegrityReport";
import type { JobView } from "@/bindings/JobView";
import { createQueryClient } from "@/lib/queryClient";
import { BackgroundJobs, DatabaseHealth } from "./DataHealth";

const wrap = (ui: React.ReactNode) => render(<QueryClientProvider client={createQueryClient()}>{ui}</QueryClientProvider>);

describe("DatabaseHealth", () => {
  it("runs the backend integrity check and shows the report", async () => {
    const report: IntegrityReport = {
      ok: true,
      schemaVersion: 2,
      integrity: ["ok"],
      foreignKeyViolations: [],
      searchIndexOk: true,
      searchIndexOrphans: 0,
      sizeBytes: 204800,
    };
    mockIPC((cmd) => {
      if (cmd === "db_integrity_check") return report;
      throw new Error(`unexpected ${cmd}`);
    });
    wrap(<DatabaseHealth />);
    await userEvent.setup().click(screen.getByRole("button", { name: "Run check" }));
    expect(await screen.findByText("Healthy")).toBeInTheDocument();
    expect(screen.getByText("v2")).toBeInTheDocument();
    expect(screen.getByText("200 KB")).toBeInTheDocument();
  });
});

describe("BackgroundJobs", () => {
  it("lists jobs and starts maintenance through typed commands", async () => {
    const jobs: JobView[] = [
      {
        id: "8f0d6b0e-2f8b-4b6e-9a51-0c0f5d9b1a11",
        kind: "maintenance.cache_purge",
        state: "succeeded",
        progress: 1,
        message: "Removed 3 expired cache entries",
        error: null,
        attempts: 1,
        scheduledAt: 1_800_000_000,
        startedAt: 1_800_000_001,
        finishedAt: 1_800_000_002,
      },
    ];
    const calls: { cmd: string; args: unknown }[] = [];
    mockIPC((cmd, args) => {
      calls.push({ cmd, args });
      if (cmd === "jobs_list") return jobs;
      if (cmd === "job_run") return "4b1d6b0e-2f8b-4b6e-9a51-0c0f5d9b1a22";
      return null;
    }, { shouldMockEvents: true });
    wrap(<BackgroundJobs />);
    expect(await screen.findByText("Removed 3 expired cache entries")).toBeInTheDocument();
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: /^Run:/ }));
    await user.click(screen.getByRole("menuitemradio", { name: "Rebuild search index" }));
    expect(calls).toContainEqual({ cmd: "job_run", args: { job: "rebuildSearch" } });
  });
});
