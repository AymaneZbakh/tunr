// Multi-view: two to four live channels at once, each in its own native
// player. Controls sit in a bar under each picture (native video draws above
// the page, so nothing can be layered over it). Leaving the page closes
// multi-view and frees its connections.
import { useCallback, useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import { Columns2, Grid2x2, LayoutPanelLeft, Plus, Replace, Settings2, Volume2, VolumeX, X } from "lucide-react";

import { useNav } from "@/app/navStore";
import type { LibraryChannel } from "@/bindings/LibraryChannel";
import type { TileStatus } from "@/bindings/TileStatus";
import type { TileView } from "@/bindings/TileView";
import { usePlayerStore } from "@/features/player/playerStore";
import { boundsSeq, OCCLUDERS, overlaps } from "@/features/player/useVideoSurface";
import { call, isTauri } from "@/lib/ipc";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Dialog } from "@/ui/Dialog";
import { EmptyState } from "@/ui/primitives";
import { PageHeader } from "@/ui/Section";
import { ChannelSearch } from "./ChannelPicker";
import { errorText, notify, useMediaSettings } from "./mediaData";

export type Layout = 2 | 3 | 4;

const LAYOUTS: { value: Layout; label: string; icon: React.ReactNode }[] = [
  { value: 2, label: "Two side by side", icon: <Columns2 size={15} /> },
  { value: 3, label: "One large, two small", icon: <LayoutPanelLeft size={15} /> },
  { value: 4, label: "Four in a grid", icon: <Grid2x2 size={15} /> },
];

/** Grid placement of each slot per layout. */
export const GRID: Record<Layout, { grid: string; cells: string[] }> = {
  2: { grid: "grid-cols-2 grid-rows-1", cells: ["", ""] },
  3: { grid: "grid-cols-[2fr_1fr] grid-rows-2", cells: ["row-span-2", "", ""] },
  4: { grid: "grid-cols-2 grid-rows-2", cells: ["", "", "", ""] },
};

const STATUS: Record<TileStatus, string> = { loading: "Opening…", playing: "Live", buffering: "Buffering…", stopped: "Stopped" };

/** Keeps each tile's native picture over its slot; hides them under dialogs and menus. */
function useTileBounds(slots: React.RefObject<(HTMLDivElement | null)[]>, tiles: TileView[], layout: Layout) {
  useEffect(() => {
    if (!isTauri() || tiles.length === 0) return;
    let frame = 0;
    let last = "";
    const sync = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const layers = Array.from(document.querySelectorAll(OCCLUDERS)).map((o) => o.getBoundingClientRect());
        const dpr = window.devicePixelRatio;
        const rects = tiles.map((t) => {
          const el = slots.current?.[t.slot];
          const r = el?.getBoundingClientRect();
          const hidden = !r || r.width < 2 || r.height < 2 || layers.some((l) => overlaps(l, r));
          return { slot: t.slot, rect: hidden ? null : { x: r.left * dpr, y: r.top * dpr, width: r.width * dpr, height: r.height * dpr } };
        });
        const key = JSON.stringify(rects);
        if (key === last) return;
        last = key;
        call("multiview_bounds", { rects, seq: boundsSeq() }).catch((e: unknown) => console.error("multiview_bounds failed", e));
      });
    };
    const observer = new ResizeObserver(sync);
    for (const el of slots.current ?? []) if (el) observer.observe(el);
    const watch = new MutationObserver(sync);
    watch.observe(document.body, { childList: true, subtree: true });
    window.addEventListener("resize", sync);
    // A page sliding in moves the slots without resizing them: measured on the
    // way (channels taken up again after a reload), the pictures stayed a few
    // pixels off. The check covers any other such move; it sends only changes.
    document.addEventListener("animationend", sync, true);
    document.addEventListener("transitionend", sync, true);
    const check = window.setInterval(sync, 1000);
    sync();
    return () => {
      window.clearInterval(check);
      document.removeEventListener("animationend", sync, true);
      document.removeEventListener("transitionend", sync, true);
      cancelAnimationFrame(frame);
      observer.disconnect();
      watch.disconnect();
      window.removeEventListener("resize", sync);
    };
  }, [slots, tiles, layout]);
}

export function MultiviewPage() {
  const settings = useMediaSettings().data?.settings;
  const max = (settings?.multiviewMax ?? 4) as Layout;
  const openSettings = useNav((s) => s.openSettings);
  const [layout, setLayout] = useState<Layout>(4);
  const shown = Math.min(layout, max) as Layout;
  const [tiles, setTiles] = useState<TileView[]>([]);
  const [picking, setPicking] = useState<number | null>(null);
  const [busy, setBusy] = useState<number | null>(null);
  const slots = useRef<(HTMLDivElement | null)[]>([]);

  // What is open, live status from the engines, and closing on the way out.
  useEffect(() => {
    if (!isTauri()) return;
    void call("multiview_state").then(setTiles).catch(() => undefined);
    const off = listen<[number, TileStatus]>("multiview://tile", (e) => {
      const [slot, status] = e.payload;
      setTiles((ts) => ts.map((t) => (t.slot === slot ? { ...t, status } : t)));
    });
    return () => {
      void off.then((f) => f());
      void call("multiview_close").catch(() => undefined);
    };
  }, []);

  useTileBounds(slots, tiles, shown);

  const run = useCallback(async (slot: number, action: () => Promise<TileView[]>) => {
    setBusy(slot);
    try {
      setTiles(await action());
    } catch (e) {
      notify(errorText(e), "error");
    } finally {
      setBusy(null);
    }
  }, []);

  const put = (slot: number, c: LibraryChannel) => {
    setPicking(null);
    // Multi-view replaces the main player (the backend stops it).
    usePlayerStore.getState().setNowPlaying(null);
    void run(slot, () => call("multiview_set", { slot, channelId: c.channelId }));
  };

  const changeLayout = (next: Layout) => {
    setLayout(next);
    for (const t of tiles.filter((t) => t.slot >= next)) void run(t.slot, () => call("multiview_clear", { slot: t.slot }));
  };

  const grid = GRID[shown];
  return (
    <div className="flex h-full min-h-0 flex-col gap-4">
      <PageHeader
        subtitle="Watch several live channels at once. Choose which one you hear; each uses one of its source's connections."
        actions={
          <>
            <div role="radiogroup" aria-label="Layout" className="flex gap-1">
              {LAYOUTS.filter((l) => l.value <= max).map((l) => (
                <IconButton key={l.value} label={l.label} active={shown === l.value} aria-checked={shown === l.value} role="radio" onClick={() => changeLayout(l.value)}>
                  {l.icon}
                </IconButton>
              ))}
            </div>
            <IconButton label="Multi-view settings" onClick={() => openSettings("recordings")}>
              <Settings2 size={15} />
            </IconButton>
          </>
        }
      />
      {!isTauri() ? (
        <EmptyState icon={<Grid2x2 />} title="Available in the desktop app" />
      ) : (
        <div className={cn("grid min-h-0 flex-1 gap-2.5", grid.grid)}>
          {grid.cells.map((cell, slot) => {
            const tile = tiles.find((t) => t.slot === slot);
            return (
              <div key={slot} className={cn("on-picture flex min-h-0 min-w-0 flex-col overflow-hidden rounded-xl border border-line bg-black", cell, tile?.audio && "border-gold-line")}>
                <div
                  ref={(el) => {
                    slots.current[slot] = el;
                  }}
                  className="relative grid min-h-0 flex-1 place-items-center"
                >
                  {!tile && (
                    <Button icon={<Plus size={14} />} disabled={busy === slot} onClick={() => setPicking(slot)}>
                      {busy === slot ? "Opening…" : "Add channel"}
                    </Button>
                  )}
                </div>
                <div className="flex h-10 shrink-0 items-center gap-2 border-t border-line px-2.5">
                  {tile ? (
                    <>
                      <IconButton
                        label={tile.audio ? "Sound on" : "Listen to this channel"}
                        size="sm"
                        active={tile.audio}
                        className={tile.audio ? "!text-gold" : ""}
                        onClick={() => void run(slot, () => call("multiview_audio", { slot }))}
                      >
                        {tile.audio ? <Volume2 size={14} /> : <VolumeX size={14} />}
                      </IconButton>
                      <span className="min-w-0 flex-1 truncate text-sm font-medium">{tile.title}</span>
                      <span className={cn("text-2xs", tile.status === "stopped" ? "text-ink-2" : "text-ink-4")}>{STATUS[tile.status]}</span>
                      <IconButton label="Change channel" size="sm" onClick={() => setPicking(slot)}>
                        <Replace size={13} />
                      </IconButton>
                      <IconButton label="Remove channel" size="sm" onClick={() => void run(slot, () => call("multiview_clear", { slot }))}>
                        <X size={13} />
                      </IconButton>
                    </>
                  ) : (
                    <span className="text-xs text-ink-4">Empty</span>
                  )}
                </div>
              </div>
            );
          })}
        </div>
      )}
      <Dialog open={picking !== null} onClose={() => setPicking(null)} title="Add a channel" description="Favorites first; search for any other channel.">
        <ChannelSearch onPick={(c) => picking !== null && put(picking, c)} />
      </Dialog>
    </div>
  );
}
