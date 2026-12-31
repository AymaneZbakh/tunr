// Settings › Sources: what an M3U group holds. TUNR guesses from names and
// links; a wrong guess is put right here for the whole group.
import { useMemo, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { RefreshCw } from "lucide-react";

import type { ContentKind } from "@/bindings/ContentKind";
import type { PlaylistGroup } from "@/bindings/PlaylistGroup";
import { call, IpcCallError, isTauri } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { SearchField } from "@/ui/SearchField";
import { Select } from "@/ui/Select";
import { useImportCard } from "./ImportCard";

// Under the provider list's key: read again whenever an import finishes.
const GROUPS_KEY = [...queryKeys.providers, "groups"] as const;

const KIND_LABEL: Record<ContentKind, string> = { live: "Live TV", movie: "Movies", series: "Series" };
const CHOICES: { value: ContentKind | "auto"; label: string }[] = [
  { value: "auto", label: "Automatic" },
  { value: "live", label: KIND_LABEL.live },
  { value: "movie", label: KIND_LABEL.movie },
  { value: "series", label: KIND_LABEL.series },
];

const errorText = (e: unknown) => (e instanceof IpcCallError ? e.message : e instanceof Error ? e.message : String(e));

/** The choice is not in the library yet: the playlist has to be read again. */
function pending(g: PlaylistGroup): boolean {
  return g.chosen !== null && g.kinds.length > 0 && (g.kinds.length > 1 || g.kinds[0] !== g.chosen);
}

export function GroupKinds() {
  const groups = useQuery({ queryKey: GROUPS_KEY, queryFn: () => call("group_kinds_list"), enabled: isTauri() });
  const [filter, setFilter] = useState("");
  /** Playlists changed here (a choice undone leaves no other trace). */
  const [touched, setTouched] = useState<ReadonlySet<string>>(new Set());
  const set = useMutation({
    mutationFn: (v: { group: PlaylistGroup; kind: ContentKind | null }) =>
      call("group_kind_set", { playlistId: v.group.playlistId, name: v.group.name, kind: v.kind }),
    onSuccess: (_, v) => setTouched((t) => new Set(t).add(v.group.playlistId)),
    onSettled: () => void queryClient.invalidateQueries({ queryKey: GROUPS_KEY }),
  });
  const all = useMemo(() => groups.data ?? [], [groups.data]);
  const shown = useMemo(() => {
    const f = filter.trim().toLowerCase();
    // Corrected groups first, so they stay in view in a long list.
    return all.filter((g) => !f || g.name.toLowerCase().includes(f)).sort((a, b) => Number(b.chosen !== null) - Number(a.chosen !== null));
  }, [all, filter]);
  const toRefresh = [...new Set([...touched, ...all.filter(pending).map((g) => g.playlistId)])];
  const refresh = useMutation({
    mutationFn: async (ids: string[]) => {
      for (const playlistId of ids) await call("source_refresh", { playlistId });
      return ids;
    },
    onSuccess: (ids) => {
      setTouched(new Set());
      if (ids[0]) useImportCard.getState().show(ids[0]);
    },
  });
  // Only playlists read as M3U have groups that had to be guessed.
  if (all.length === 0) return null;
  const sources = new Set(all.map((g) => g.source)).size;
  const error = groups.error ?? set.error ?? refresh.error;

  return (
    <div className="py-3.5">
      <div className="flex items-center justify-between gap-4">
        <p className="min-w-0 text-xs text-ink-3">{all.filter((g) => g.chosen !== null).length} corrected</p>
        <div className="w-60">
          <SearchField value={filter} onValueChange={setFilter} placeholder="Filter groups" size="sm" />
        </div>
      </div>
      <ul className="mt-3 max-h-80 overflow-y-auto rounded-md border border-line" aria-label="Playlist groups">
        {shown.length === 0 && <li className="px-3 py-3 text-sm text-ink-3">No groups match.</li>}
        {shown.map((g) => (
          <li
            key={`${g.playlistId}|${g.name}`}
            className="flex min-h-11 items-center justify-between gap-4 px-3 py-1.5 [contain-intrinsic-size:auto_44px] [content-visibility:auto] not-last:border-b not-last:border-line"
          >
            <span className="min-w-0 truncate text-sm">
              {g.name}
              <span className="ml-2 text-xs text-ink-4">
                {g.kinds.length > 0 ? g.kinds.map((k) => KIND_LABEL[k]).join(" and ") : "Not in the playlist now"}
                {sources > 1 && ` · ${g.source}`}
              </span>
            </span>
            <Select
              label={`Type of ${g.name}`}
              labelClassName="sr-only"
              value={g.chosen ?? "auto"}
              options={CHOICES}
              onChange={(v) => set.mutate({ group: g, kind: v === "auto" ? null : v })}
            />
          </li>
        ))}
      </ul>
      {error && <p className="mt-2 text-xs text-danger">{errorText(error)}</p>}
      {toRefresh.length > 0 && (
        <div className="mt-3 flex items-center justify-between gap-4">
          <p className="text-xs text-ink-3">Changes show once the playlist is read again.</p>
          <Button size="sm" icon={<RefreshCw size={13} />} disabled={refresh.isPending} onClick={() => refresh.mutate(toRefresh)}>
            Refresh now
          </Button>
        </div>
      )}
    </div>
  );
}

/** Whether there is anything to correct (the section is hidden otherwise). */
export function useHasGroups(): boolean {
  return (useQuery({ queryKey: GROUPS_KEY, queryFn: () => call("group_kinds_list"), enabled: isTauri() }).data ?? []).length > 0;
}
