import { afterEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string, protocol: string) => `http://${protocol}.localhost/${encodeURIComponent(path)}`,
}));

import { imageSrc } from "./imageSrc";

describe("imageSrc", () => {
  afterEach(() => {
    delete (window as unknown as Record<string, unknown>)["__TAURI_INTERNALS__"];
  });

  it("leaves addresses alone outside the app", () => {
    expect(imageSrc("https://cdn.example/p.jpg")).toBe("https://cdn.example/p.jpg");
    expect(imageSrc(null)).toBeUndefined();
  });

  it("routes remote artwork through the local cache, once", () => {
    (window as unknown as Record<string, unknown>)["__TAURI_INTERNALS__"] = {};
    const mapped = imageSrc("https://cdn.example/p.jpg?w=300&h=450");
    expect(mapped).toBe("http://img.localhost/https%3A%2F%2Fcdn.example%2Fp.jpg%3Fw%3D300%26h%3D450");
    expect(imageSrc(mapped)).toBe(mapped);
    expect(imageSrc("data:image/png;base64,AAAA")).toBe("data:image/png;base64,AAAA");
    expect(imageSrc("")).toBeUndefined();
  });
});
