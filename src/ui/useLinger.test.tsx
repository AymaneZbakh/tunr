import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";

import { useLinger } from "./useLinger";

describe("useLinger", () => {
  afterEach(() => vi.useRealTimers());

  it("keeps the last value while it leaves, then drops it", () => {
    vi.useFakeTimers();
    const { result, rerender } = renderHook(({ v }: { v: string | null }) => useLinger(v, 300), { initialProps: { v: "a" as string | null } });
    expect(result.current).toEqual({ shown: "a", open: true });
    rerender({ v: null });
    expect(result.current).toEqual({ shown: "a", open: false });
    act(() => void vi.advanceTimersByTime(300));
    expect(result.current).toEqual({ shown: null, open: false });
  });

  it("comes back if it returns before it has gone", () => {
    vi.useFakeTimers();
    const { result, rerender } = renderHook(({ v }: { v: string | null }) => useLinger(v, 300), { initialProps: { v: "a" as string | null } });
    rerender({ v: null });
    rerender({ v: "b" });
    act(() => void vi.advanceTimersByTime(1000));
    expect(result.current).toEqual({ shown: "b", open: true });
  });
});
