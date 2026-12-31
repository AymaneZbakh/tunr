import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";

import type { GuideProgress } from "@/bindings/GuideProgress";
import type { ImportProgress } from "@/bindings/ImportProgress";
import type { JobView } from "@/bindings/JobView";
import { isGuideLoading, isImporting, useGuideProgress, useImportProgress } from "@/features/library/catalog";
import { call, isTauri } from "@/lib/ipc";
import { queryClient, queryKeys, refreshCatalog as refreshLists } from "@/lib/queryClient";

export const SOURCES_PROGRESS_EVENT = "sources://progress";
export const SOURCES_GUIDE_EVENT = "sources://guide";
const JOBS_EVENT = "jobs://updated";
const PARENTAL_EVENT = "parental://changed";
/** Copies of the same film were joined. */
const CATALOG_EVENT = "catalog://changed";
/** The job that reads a guide added by address. */
const CUSTOM_GUIDE_JOB = "epg.custom";
/** Live TV's guide data (now/next, grid, programme details). */
const LIVE_GUIDE_KEY = [...queryKeys.catalog, "live"] as const;

/** How often lists refetch while a first import is filling them. */
const LIVE_REFRESH_MS = 4000;

function refreshCatalog() {
  void refreshLists();
}

/**
 * Follows imports (mount once). Lists refresh periodically while a first
 * import commits rows, and once when any import finishes (a refresh only
 * becomes visible at its atomic publish).
 */
export function useSourceEvents(): void {
  useEffect(() => {
    if (!isTauri()) return;
    let lastRefresh = 0;
    void call("source_progress")
      .then((all) => useImportProgress.getState().setAll(all))
      .catch(() => undefined);
    const off = listen<ImportProgress>(SOURCES_PROGRESS_EVENT, (e) => {
      const p = e.payload;
      const before = useImportProgress.getState().byPlaylist[p.playlistId];
      useImportProgress.getState().set(p);
      const finished = isImporting(before) && !isImporting(p);
      if (finished || (before === undefined && !isImporting(p))) {
        void queryClient.invalidateQueries({ queryKey: queryKeys.providers });
        refreshCatalog();
        lastRefresh = Date.now();
      } else if (p.progressive && p.phase === "importing" && Date.now() - lastRefresh > LIVE_REFRESH_MS) {
        lastRefresh = Date.now();
        refreshCatalog();
        // Totals and the sidebar follow the live summary; the playlist row (status) too.
        void queryClient.invalidateQueries({ queryKey: queryKeys.providers });
      }
    });
    void call("guide_progress")
      .then((all) => useGuideProgress.getState().setAll(all))
      .catch(() => undefined);
    const offGuide = listen<GuideProgress>(SOURCES_GUIDE_EVENT, (e) => {
      const before = useGuideProgress.getState().byPlaylist[e.payload.playlistId];
      useGuideProgress.getState().set(e.payload);
      if (isGuideLoading(before) && !isGuideLoading(e.payload)) {
        // Guide status on the source row, and "on now" in Live TV.
        void queryClient.invalidateQueries({ queryKey: queryKeys.providers });
        void queryClient.invalidateQueries({ queryKey: LIVE_GUIDE_KEY });
      }
    });
    // Guides added by address run as jobs; their programmes show once one finishes.
    const offJobs = listen<JobView>(JOBS_EVENT, (e) => {
      const j = e.payload;
      if (j.kind !== CUSTOM_GUIDE_JOB || j.state === "queued" || j.state === "running") return;
      void queryClient.invalidateQueries({ queryKey: ["guide-sources"] });
      void queryClient.invalidateQueries({ queryKey: LIVE_GUIDE_KEY });
    });
    // The parental lock changed what every list may show.
    const offParental = listen(PARENTAL_EVENT, () => void queryClient.invalidateQueries());
    const offCatalog = listen(CATALOG_EVENT, () => void queryClient.invalidateQueries());
    return () => {
      void offCatalog.then((f) => f());
      void offParental.then((f) => f());
      void off.then((f) => f());
      void offGuide.then((f) => f());
      void offJobs.then((f) => f());
    };
  }, []);
}
