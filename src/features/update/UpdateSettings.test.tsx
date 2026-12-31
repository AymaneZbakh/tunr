import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it } from "vitest";

import type { UpdateView } from "@/bindings/UpdateView";
import { createQueryClient } from "@/lib/queryClient";
import { DEFAULT_SETTINGS } from "@/lib/settings";
import { UpdateSettings } from "./UpdateSettings";
import { useUpdateStore } from "./update";

const AVAILABLE: UpdateView = { configured: true, phase: "available", version: "0.2.0", notes: "Faster imports", percent: null, error: null };

function show(state: UpdateView, recording: boolean) {
  const installs: boolean[] = [];
  mockIPC((cmd, args) => {
    if (cmd === "settings_get") return DEFAULT_SETTINGS;
    if (cmd === "update_state") return state;
    if (cmd === "update_install") {
      const { confirmed } = args as { confirmed: boolean };
      installs.push(confirmed);
      return recording && !confirmed ? { recording: ["The Match"], upcoming: 0, nextTitle: null, nextStartMs: null } : null;
    }
    return null;
  });
  render(
    <QueryClientProvider client={createQueryClient()}>
      <UpdateSettings />
    </QueryClientProvider>,
  );
  return installs;
}

describe("updates", () => {
  beforeEach(() => useUpdateStore.setState({ configured: false, phase: "idle", version: null, notes: null, percent: null, error: null }));

  it("says so, and offers nothing, in a build that has no update address", async () => {
    show({ ...AVAILABLE, configured: false, phase: "idle", version: null, notes: null }, false);
    expect(await screen.findByText("This version of TUNR does not receive updates yet.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Check now" })).toBeDisabled();
  });

  it("shows what is new and installs only on a click", async () => {
    const installs = show(AVAILABLE, false);
    expect(await screen.findByText("Faster imports")).toBeInTheDocument();
    expect(installs).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Update now" }));
    await waitFor(() => expect(installs).toEqual([false]));
  });

  it("asks before an update that would stop a recording", async () => {
    const installs = show(AVAILABLE, true);
    fireEvent.click(await screen.findByRole("button", { name: "Update now" }));
    expect(await screen.findByText(/“The Match” is being recorded/)).toBeInTheDocument();
    fireEvent.click(screen.getByRole("button", { name: "Not now" }));
    expect(installs).toEqual([false]);

    fireEvent.click(screen.getByRole("button", { name: "Update now" }));
    fireEvent.click(await screen.findByRole("button", { name: "Stop and update" }));
    await waitFor(() => expect(installs).toEqual([false, false, true]));
  });

  it("keeps the update on offer, with the reason, after a failure", async () => {
    show({ ...AVAILABLE, error: "The update could not be downloaded." }, false);
    expect(await screen.findByText("The update could not be downloaded.")).toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Update now" })).toBeEnabled();
  });
});
