import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import { Intro, INTRO_HOLD_MS, INTRO_LEAVE_MS } from "./Intro";

describe("intro", () => {
  beforeEach(() => {
    sessionStorage.clear();
    vi.useFakeTimers();
  });
  afterEach(() => vi.useRealTimers());

  it("draws the wordmark, then leaves for the app", () => {
    render(<Intro />);
    const intro = screen.getByTestId("intro");
    expect(intro.querySelectorAll("path")).toHaveLength(5);
    expect(intro.querySelector(".intro-needle")).not.toBeNull();

    act(() => void vi.advanceTimersByTime(INTRO_HOLD_MS));
    expect(intro).toHaveClass("intro-leave");
    act(() => void vi.advanceTimersByTime(INTRO_LEAVE_MS));
    expect(screen.queryByTestId("intro")).toBeNull();
  });

  it("a key or a click skips it", () => {
    render(<Intro />);
    fireEvent.keyDown(window, { key: "Escape" });
    expect(screen.getByTestId("intro")).toHaveClass("intro-leave");
    act(() => void vi.advanceTimersByTime(INTRO_LEAVE_MS));
    expect(screen.queryByTestId("intro")).toBeNull();
  });

  it("plays once per launch: a reload of the page does not replay it", () => {
    const first = render(<Intro />);
    first.unmount();
    render(<Intro />);
    expect(screen.queryByTestId("intro")).toBeNull();
  });
});
