import { QueryClientProvider } from "@tanstack/react-query";
import { mockIPC } from "@tauri-apps/api/mocks";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it } from "vitest";

import type { LockableCategory } from "@/bindings/LockableCategory";
import type { ParentalStatus } from "@/bindings/ParentalStatus";
import { createQueryClient } from "@/lib/queryClient";
import { ParentalSettings } from "./ParentalSettings";

type Call = { cmd: string; args: Record<string, unknown> };

const category = (name: string, kind: string, locked: boolean): LockableCategory => ({ playlistId: "pl", source: "Home", kind, sourceId: name, name, locked });

function mock(status: ParentalStatus, categories: LockableCategory[] = []) {
  const calls: Call[] = [];
  mockIPC(async (cmd, args) => {
    calls.push({ cmd, args: (args ?? {}) as Record<string, unknown> });
    switch (cmd) {
      case "parental_status":
        return status;
      case "parental_categories":
        return categories;
      case "parental_unlock":
        if ((args as { pin: string }).pin !== "2468") throw { kind: "invalid_input", message: "wrong PIN" };
        return null;
      case "parental_set_pin":
      case "parental_set_categories":
      case "parental_lock":
        return null;
    }
    throw new Error(`unexpected command ${cmd}`);
  });
  return calls;
}

const wrap = () =>
  render(
    <QueryClientProvider client={createQueryClient()}>
      <ParentalSettings />
    </QueryClientProvider>,
  );

describe("Parental lock settings", () => {
  it("asks for the PIN while locked and never lists the locked categories", async () => {
    const calls = mock({ pinSet: true, engaged: true, lockedCategories: 2 });
    wrap();
    const pin = await screen.findByLabelText("PIN");
    fireEvent.change(pin, { target: { value: "12ab34" } });
    expect((pin as HTMLInputElement).value).toBe("1234");
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
    expect(await screen.findByRole("status")).toBeTruthy();
    fireEvent.change(pin, { target: { value: "2468" } });
    fireEvent.click(screen.getByRole("button", { name: "Unlock" }));
    await waitFor(() => expect(calls.filter((c) => c.cmd === "parental_unlock").map((c) => c.args["pin"])).toEqual(["1234", "2468"]));
    expect(calls.some((c) => c.cmd === "parental_categories")).toBe(false);
  });

  it("locks categories one switch at a time once unlocked, locked ones first", async () => {
    const calls = mock({ pinSet: true, engaged: false, lockedCategories: 1 }, [category("News", "live", false), category("Adults", "movie", true)]);
    wrap();
    const switches = await screen.findAllByRole("switch");
    expect(switches.map((s) => s.getAttribute("aria-label"))).toEqual(["Lock Adults", "Lock News"]);
    fireEvent.click(screen.getByRole("switch", { name: "Lock News" }));
    await waitFor(() =>
      expect(calls.find((c) => c.cmd === "parental_set_categories")?.args["changes"]).toEqual([{ playlistId: "pl", kind: "live", sourceId: "News", locked: true }]),
    );
    expect(screen.getByRole("button", { name: "Lock now" })).toBeTruthy();
  });

  it("sets a PIN only when both entries match", async () => {
    const calls = mock({ pinSet: false, engaged: false, lockedCategories: 0 });
    wrap();
    fireEvent.change(await screen.findByLabelText("PIN"), { target: { value: "1357" } });
    fireEvent.change(screen.getByLabelText("Repeat"), { target: { value: "1358" } });
    expect(screen.getByText("The PINs differ")).toBeTruthy();
    const set = screen.getByRole("button", { name: "Set PIN" }) as HTMLButtonElement;
    expect(set.disabled).toBe(true);
    fireEvent.change(screen.getByLabelText("Repeat"), { target: { value: "1357" } });
    fireEvent.click(set);
    await waitFor(() => expect(calls.find((c) => c.cmd === "parental_set_pin")?.args).toEqual({ current: null, pin: "1357" }));
  });
});
