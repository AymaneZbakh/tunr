import { QueryClient } from "@tanstack/react-query";

import { IpcCallError } from "./ipc";

export function createQueryClient(): QueryClient {
  return new QueryClient({
    defaultOptions: {
      queries: {
        // Local IPC: no point refetching on focus, and validation errors never heal by retrying.
        refetchOnWindowFocus: false,
        retry: (count, error) => !(error instanceof IpcCallError && error.kind === "invalid_input") && count < 2,
        staleTime: 30_000,
      },
    },
  });
}

/** The app's one client, so event handlers outside React can invalidate queries. */
export const queryClient = createQueryClient();

export const queryKeys = {
  settings: ["settings"] as const,
  diagnostics: ["diagnostics"] as const,
  providers: ["providers"] as const,
  /** Prefix of every catalog listing / detail query. */
  catalog: ["catalog"] as const,
};

/** Past this many loaded pages, a list is not re-read in the background. */
const DEEP_PAGES = 2;

function isDeepList(data: unknown): boolean {
  const pages = (data as { pages?: unknown } | undefined)?.pages;
  return Array.isArray(pages) && pages.length > DEEP_PAGES;
}

/**
 * Light catalog refresh: every catalog query is marked stale, but only the
 * active ones that are cheap to re-read refetch now. A list scrolled through
 * many pages would otherwise re-read every page (one call each) while the
 * user scrolls it; it refreshes the next time it is opened instead.
 */
export async function refreshCatalog(): Promise<void> {
  await queryClient.invalidateQueries({ queryKey: queryKeys.catalog, refetchType: "none" });
  await queryClient.refetchQueries({ queryKey: queryKeys.catalog, type: "active", predicate: (q) => !isDeepList(q.state.data) });
}
