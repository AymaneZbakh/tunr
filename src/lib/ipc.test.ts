import { mockIPC } from "@tauri-apps/api/mocks";
import { describe, expect, it } from "vitest";

import { call, IpcCallError, toIpcCallError } from "./ipc";

describe("toIpcCallError", () => {
  it("keeps the backend's typed error kind", () => {
    const err = toIpcCallError("settings_update", { kind: "invalid_input", message: "bad volume" });
    expect(err).toBeInstanceOf(IpcCallError);
    expect(err.kind).toBe("invalid_input");
    expect(err.command).toBe("settings_update");
  });

  it("wraps plain strings and unknown values as internal", () => {
    expect(toIpcCallError("app_ping", "boom").kind).toBe("internal");
    expect(toIpcCallError("app_ping", 42).message).toBe("Unknown error");
  });
});

describe("call", () => {
  it("passes named arguments and returns the result", async () => {
    mockIPC((cmd, args) => {
      expect(cmd).toBe("app_ping");
      expect(args).toEqual({ request: { message: "hi" } });
      return { reply: "pong: hi", backendVersion: "0.1.0", receivedAtMs: 1 };
    });
    await expect(call("app_ping", { request: { message: "hi" } })).resolves.toMatchObject({ reply: "pong: hi" });
  });

  it("rejects with IpcCallError", async () => {
    mockIPC(() => {
      throw { kind: "database", message: "locked" };
    });
    await expect(call("settings_get")).rejects.toMatchObject({ kind: "database", message: "locked" });
  });
});
