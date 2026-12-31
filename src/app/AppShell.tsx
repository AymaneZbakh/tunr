import { useCallback, useEffect, useState } from "react";

import { useMetadataEvents } from "@/features/discover/metadata";
import { FavoritesPage } from "@/features/favorites/FavoritesPage";
import { HistoryPage } from "@/features/history/HistoryPage";
import { HomePage } from "@/features/home/HomePage";
import { useActiveLibrary, useProviders } from "@/features/library/catalog";
import { DevicePage } from "@/features/library/DevicePage";
import { initLibrary } from "@/features/library/libraryStore";
import { LiveTvPage } from "@/features/live/LiveTvPage";
import { ReminderNotices } from "@/features/live/ReminderNotices";
import { DownloadsPage } from "@/features/media/DownloadsPage";
import { MediaNotices } from "@/features/media/MediaNotices";
import { useMediaEvents } from "@/features/media/mediaData";
import { MultiviewPage } from "@/features/media/MultiviewPage";
import { RecordingsPage } from "@/features/media/RecordingsPage";
import { MoviesPage } from "@/features/movies/MoviesPage";
import { WelcomePage } from "@/features/onboarding/WelcomePage";
import { ImportCard } from "@/features/sources/ImportCard";
import { CastBar } from "@/features/player/CastBar";
import { NowPlaying, usePlaybackEvents } from "@/features/player/NowPlaying";
import { playerCover, usePlayerStore } from "@/features/player/playerStore";
import { TouchBar } from "@/features/player/TouchBar";
import { SeriesPage } from "@/features/series/SeriesPage";
import { SettingsPage } from "@/features/settings/SettingsPage";
import { SourceDialog } from "@/features/sources/SourceDialog";
import { useSourceEvents } from "@/features/sources/useSourceEvents";
import { useHotkey, useMediaQuery } from "@/lib/hooks";
import { call, isTauri } from "@/lib/ipc";
import { smoothScroller, useSmoothWheel } from "@/lib/smoothScroll";
import { cn } from "@/ui/cn";
import { useBrowse } from "./browseStore";
import { CATEGORY_VIEWS, CategoryPanel, type CategoryView } from "./CategoryPanel";
import { restoreUiState, useNav, type View } from "./navStore";
import { ScrollContext } from "./scroll";
import { Sidebar } from "./Sidebar";
import { Toolbar } from "./Toolbar";

let renderedLogged = false;

/** Views that manage their own internal scrolling and fill the viewport. */
const FILL_VIEWS: ReadonlySet<View> = new Set(["live", "multiview"]);

function ViewContent({ view }: { view: View }) {
  switch (view) {
    case "home":
      return <HomePage />;
    case "live":
      return <LiveTvPage />;
    case "movies":
      return <MoviesPage />;
    case "series":
      return <SeriesPage />;
    case "favorites":
      return <FavoritesPage />;
    case "history":
      return <HistoryPage />;
    case "library":
      return <DevicePage />;
    case "multiview":
      return <MultiviewPage />;
    case "recordings":
      return <RecordingsPage />;
    case "downloads":
      return <DownloadsPage />;
    case "settings":
      return <SettingsPage />;
  }
}

export function AppShell() {
  const view = useNav((s) => s.view);
  const openSettings = useNav((s) => s.openSettings);
  const narrow = useMediaQuery("(max-width: 1180px)");
  // The menu collapses to icons on narrow windows unless the user chose otherwise.
  const navCollapsed = useBrowse((s) => s.navCollapsed);
  const compact = navCollapsed ?? narrow;
  const detailOpen = useNav((s) => s.detailOpen);
  const { mode } = useActiveLibrary();
  // Waits for the source list, so the welcome page never flashes at startup.
  const providersLoading = useProviders().isLoading;
  const welcome = mode === "empty" && !providersLoading;
  const [scroller, setScroller] = useState<HTMLDivElement | null>(null);
  const fill = FILL_VIEWS.has(view);

  useEffect(() => {
    initLibrary();
  }, []);
  // Startup timing: logged once the first screen has been painted.
  useEffect(() => {
    if (!isTauri() || renderedLogged) return;
    renderedLogged = true;
    requestAnimationFrame(() => setTimeout(() => void call("app_rendered", { view: useNav.getState().view }).catch(() => undefined), 0));
  }, []);
  // Reopen the section the user last had open, and remember it from now on.
  useEffect(() => {
    if (!isTauri()) return;
    let off: (() => void) | undefined;
    let gone = false;
    void restoreUiState(
      () => call("ui_state_get"),
      (ui) => call("ui_state_set", { ui }),
    ).then((o) => (gone ? o() : (off = o)));
    return () => {
      gone = true;
      off?.();
    };
  }, []);
  useSourceEvents();
  usePlaybackEvents();
  useMetadataEvents();
  useMediaEvents();
  useSmoothWheel(scroller, "y");
  useHotkey(
    ",",
    useCallback(() => openSettings("general"), [openSettings]),
  );
  useHotkey(
    "b",
    useCallback(() => {
      const b = useBrowse.getState();
      b.setNavCollapsed(!(b.navCollapsed ?? window.matchMedia("(max-width: 1180px)").matches));
    }, []),
  );
  // Block body matters: newer Chromium returns a Promise from scrollTo().
  useEffect(() => {
    if (scroller) smoothScroller(scroller).jump(0, 0);
  }, [view, scroller]);

  // What the full player covers (see `[data-player]` in index.css).
  const player = usePlayerStore(playerCover);

  // No playlist yet: the welcome page, until one is connected (Settings stays reachable).
  if (welcome && view !== "settings") {
    return (
      <>
        <WelcomePage />
        <SourceDialog />
        <ImportCard />
      </>
    );
  }

  return (
    // The window has no system frame: its margin is a drag handle too.
    <div
      data-tauri-drag-region
      data-player={player ?? undefined}
      className="flex h-full window-bg gap-2.5 p-2.5"
    >
      <div data-menu className="contents" inert={detailOpen || player !== null}>
        <Sidebar compact={compact} />
        <CategoryPanel view={CATEGORY_VIEWS.has(view) && compact && mode !== "empty" ? (view as CategoryView) : null} />
      </div>
      <div className="relative min-w-0 flex-1">
        <ScrollContext.Provider value={scroller}>
          <div ref={setScroller} data-under-player inert={detailOpen} className={cn("absolute inset-0 rounded-xl", fill ? "overflow-hidden" : "page-scrollbar overflow-y-auto")}>
            <div
              key={view}
              className={cn(
                // The page padding is exposed as variables so full-bleed banners can cancel it.
                "animate-view-in px-[var(--page-x)] pt-[var(--page-top)] [--page-top:calc(var(--spacing-toolbar)+22px)]",
                fill ? "flex h-full flex-col pb-4" : "pb-12",
                // Keep the page on its own GPU layer so eased, sub-pixel scrolling never
                // waits on layer creation (measured: 28 dropped frames → 0 at 240 Hz).
                // Not on Settings: the Playback lab's fullscreen uses position: fixed.
                !fill && view !== "settings" && "will-change-transform",
                narrow ? "[--page-x:1.25rem]" : "[--page-x:1.75rem]",
              )}
            >
              <ViewContent view={view} />
            </div>
          </div>
        </ScrollContext.Provider>
        <NowPlaying />
        <div className="contents" inert={detailOpen || player !== null}>
          <Toolbar />
        </div>
      </div>
      <CastBar />
      <TouchBar />
      <SourceDialog />
      <ImportCard />
      <ReminderNotices />
      <MediaNotices />
    </div>
  );
}
