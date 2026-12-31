// Metadata on the interface side: Home's collections, the "these are on
// screen" hint for the identification queue, live refresh when an item is
// identified, and the user's corrections.
import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import type { MetaTarget } from "@/bindings/MetaTarget";
import { call, isTauri } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";

export const METADATA_UPDATED_EVENT = "metadata://updated";
export const homeKey = [...queryKeys.catalog, "home"] as const;
/** Under Home's key: what refreshes Home refreshes its collections. */
const collectionsKey = [...homeKey, "collections"] as const;
export const metadataSourcesKey = ["metadata-sources"] as const;

/** The collections Home shows below its own rows: "Because you watched" and the genres. */
export function useCollections() {
  return useQuery({
    queryKey: collectionsKey,
    queryFn: () => call("discover_home"),
    enabled: isTauri(),
    staleTime: 60_000,
  });
}

export function useMetadataSources() {
  return useQuery({ queryKey: metadataSourcesKey, queryFn: () => call("metadata_sources"), enabled: isTauri() });
}

/** Query key of an item's page, which carries its metadata view. */
function pageKey(t: MetaTarget) {
  return [...queryKeys.catalog, t.kind === "movie" ? "movie-page" : "series-page", t.id];
}

// Items reported as visible are sent in one batch shortly after scrolling
// settles, so a fast scroll through a grid does not queue everything it passes.
let pending = new Map<string, MetaTarget>();
let timer: ReturnType<typeof setTimeout> | null = null;

/** Asks for these items to be identified before the rest of the library. */
export function prioritize(targets: MetaTarget[]) {
  if (!isTauri() || targets.length === 0) return;
  for (const t of targets) pending.set(`${t.kind}${t.id}`, t);
  if (timer) clearTimeout(timer);
  timer = setTimeout(() => {
    timer = null;
    const batch = [...pending.values()].slice(-200);
    pending = new Map();
    void call("metadata_prioritize", { targets: batch }).catch(() => {});
  }, 400);
}

/** Refreshes what an identification changed: that item's page at once, Home shortly after. */
export function useMetadataEvents() {
  useEffect(() => {
    if (!isTauri()) return;
    let homeTimer: ReturnType<typeof setTimeout> | null = null;
    const off = listen<MetaTarget>(METADATA_UPDATED_EVENT, (e) => {
      void queryClient.invalidateQueries({ queryKey: pageKey(e.payload) });
      // Identification runs item by item; collections are rebuilt once things settle.
      if (homeTimer) clearTimeout(homeTimer);
      homeTimer = setTimeout(() => void queryClient.invalidateQueries({ queryKey: homeKey }), 3_000);
    });
    return () => {
      if (homeTimer) clearTimeout(homeTimer);
      void off.then((f) => f());
    };
  }, []);
}

export type Correction =
  | { action: "confirm"; service: string }
  | { action: "reject"; service: string }
  | { action: "lookup" }
  | { action: "correct"; title: string | null; year: number | null };

/** The user's decisions about an item's identification. */
export function useCorrection(target: MetaTarget | null) {
  const qc = useQueryClient();
  return useMutation({
    mutationFn: async (c: Correction) => {
      if (!target) return;
      switch (c.action) {
        case "confirm":
          return void (await call("metadata_confirm", { target, service: c.service }));
        case "reject":
          return void (await call("metadata_reject", { target, service: c.service }));
        case "lookup":
          return void (await call("metadata_lookup_again", { target }));
        case "correct":
          return void (await call("metadata_correct", { target, title: c.title, year: c.year }));
      }
    },
    onSettled: () => {
      if (!target) return;
      void qc.invalidateQueries({ queryKey: pageKey(target) });
      void qc.invalidateQueries({ queryKey: homeKey });
    },
  });
}

/** Opens a source's record page (attribution link) in the browser. */
export function openSourcePage(url: string) {
  void call("metadata_open_source", { url }).catch(() => {});
}
