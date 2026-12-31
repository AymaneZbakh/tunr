import { useState } from "react";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it } from "vitest";

import { searchLibrary } from "@/features/library/search";
import { buildPreviewLibrary } from "@/features/library/previewData";
import { EMPTY_LIBRARY } from "@/features/library/types";
import { Dialog } from "./Dialog";
import { Select } from "./Select";
import { SegmentedTabs } from "./Tabs";

describe("SegmentedTabs", () => {
  it("selects with click and arrow keys", async () => {
    function Harness() {
      const [v, setV] = useState<"a" | "b" | "c">("a");
      return (
        <SegmentedTabs
          label="T"
          value={v}
          onChange={setV}
          items={[
            { value: "a", label: "Alpha" },
            { value: "b", label: "Beta" },
            { value: "c", label: "Gamma" },
          ]}
        />
      );
    }
    render(<Harness />);
    const user = userEvent.setup();
    await user.click(screen.getByRole("tab", { name: "Beta" }));
    expect(screen.getByRole("tab", { name: "Beta" })).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{ArrowRight}");
    expect(screen.getByRole("tab", { name: "Gamma" })).toHaveAttribute("aria-selected", "true");
  });

  it("moves up and down in a vertical list", async () => {
    function Harness() {
      const [v, setV] = useState<"a" | "b">("a");
      return (
        <SegmentedTabs
          vertical
          label="T"
          value={v}
          onChange={setV}
          items={[
            { value: "a", label: "Alpha" },
            { value: "b", label: "Beta" },
          ]}
        />
      );
    }
    render(<Harness />);
    expect(screen.getByRole("tablist")).toHaveAttribute("aria-orientation", "vertical");
    const user = userEvent.setup();
    await user.click(screen.getByRole("tab", { name: "Alpha" }));
    await user.keyboard("{ArrowDown}");
    expect(screen.getByRole("tab", { name: "Beta" })).toHaveAttribute("aria-selected", "true");
    await user.keyboard("{ArrowUp}");
    expect(screen.getByRole("tab", { name: "Alpha" })).toHaveAttribute("aria-selected", "true");
  });
});

describe("Select", () => {
  it("opens a menu and picks an option with the keyboard", async () => {
    function Harness() {
      const [v, setV] = useState<"x" | "y">("x");
      return (
        <Select
          label="Sort"
          value={v}
          onChange={setV}
          options={[
            { value: "x", label: "Name" },
            { value: "y", label: "Rating" },
          ]}
        />
      );
    }
    render(<Harness />);
    const user = userEvent.setup();
    await user.click(screen.getByRole("button", { name: "Sort: Name" }));
    expect(screen.getByRole("menu")).toBeInTheDocument();
    await user.keyboard("{ArrowDown}{Enter}");
    expect(screen.queryByRole("menu")).not.toBeInTheDocument();
    expect(screen.getByRole("button", { name: "Sort: Rating" })).toBeInTheDocument();
  });
});

describe("Dialog", () => {
  it("closes on Escape", async () => {
    function Harness() {
      const [open, setOpen] = useState(true);
      return (
        <Dialog open={open} onClose={() => setOpen(false)} title="Hello">
          <button type="button">Inside</button>
        </Dialog>
      );
    }
    render(<Harness />);
    expect(screen.getByRole("dialog", { name: "Hello" })).toBeInTheDocument();
    await userEvent.setup().keyboard("{Escape}");
    expect(screen.queryByRole("dialog")).not.toBeInTheDocument();
  });
});

describe("library search", () => {
  it("returns nothing for an empty library", () => {
    expect(searchLibrary(EMPTY_LIBRARY, "news").total).toBe(0);
  });

  it("finds preview channels by name and number, ignoring case", () => {
    const lib = buildPreviewLibrary(0);
    const first = lib.channels[0];
    if (!first) throw new Error("preview library has no channels");
    expect(searchLibrary(lib, first.name.toUpperCase()).channels.map((c) => c.id)).toContain(first.id);
    expect(searchLibrary(lib, String(first.number)).channels[0]?.id).toBe(first.id);
  });
});
