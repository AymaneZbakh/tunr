import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import { createQueryClient } from "@/lib/queryClient";
import { StorageSettings } from "./DataSettings";

const storage = {
  databaseBytes: 1, reclaimableBytes: 0, cacheEntries: 0, imageBytes: 2048, channels: 0, movies: 0, series: 0, episodes: 0, programs: 0, historyEntries: 0, resumePoints: 0,
};

describe("Backups", () => {
  it("restores a backup only after confirming", async () => {
    const calls: { cmd: string; args: unknown }[] = [];
    mockIPC(async (cmd, args) => {
      calls.push({ cmd, args });
      switch (cmd) {
        case "storage_info":
          return storage;
        case "backup_list":
          return [{ name: "tunr-backup-20261209-101500.db", bytes: 5 * 1024 * 1024, createdAt: 1_796_800_000, beforeRestore: false }];
        case "backup_restore":
          return null;
      }
      throw new Error(`unexpected command ${cmd}`);
    });
    render(
      <QueryClientProvider client={createQueryClient()}>
        <StorageSettings />
      </QueryClientProvider>,
    );
    expect(await screen.findByText("5.0 MB")).toBeTruthy();
    expect(screen.getAllByText((_, el) => el?.tagName === "SPAN" && el.textContent === "0 · 2 KB").length).toBe(1);
    fireEvent.click(screen.getByRole("button", { name: "Restore" }));
    expect(calls.some((c) => c.cmd === "backup_restore")).toBe(false);
    fireEvent.click(await screen.findByRole("button", { name: "Restore and restart" }));
    await waitFor(() => expect(calls.find((c) => c.cmd === "backup_restore")?.args).toEqual({ name: "tunr-backup-20261209-101500.db" }));
  });
});
