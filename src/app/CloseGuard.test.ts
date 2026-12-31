import { describe, expect, it } from "vitest";

import { closeText } from "./CloseGuard";

describe("closing while recording", () => {
  it("names what is being recorded", () => {
    const t = closeText({ recording: ["Match"], upcoming: 0, nextTitle: null, nextStartMs: null });
    expect(t.title).toBe("Stop recording and close?");
    expect(t.lines).toEqual(["“Match” is being recorded. Closing TUNR stops it."]);
  });

  it("names the next one that would be missed", () => {
    const t = closeText({ recording: [], upcoming: 2, nextTitle: "News", nextStartMs: 0 });
    expect(t.title).toBe("Close before your recording?");
    expect(t.lines[0]).toMatch(/“News” is due to record at .* \(and 1 more\)/);
  });
});
