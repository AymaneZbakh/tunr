// Which playlist the app shows: one at a time, switched from the main menu.
// The active playlist is the default source (see `Scope::load` in the
// backend); switching makes another one the default and reloads the library.
import { useMutation } from "@tanstack/react-query";
import { ChevronsUpDown, ListVideo, Plus, Settings2 } from "lucide-react";

import type { ProviderView } from "@/bindings/ProviderView";
import { pickPlaylist, useProviders } from "@/features/library/catalog";
import { useSourceDialog } from "@/features/sources/SourceDialog";
import { plural } from "@/lib/format";
import { call } from "@/lib/ipc";
import { queryClient, queryKeys } from "@/lib/queryClient";
import { cn } from "@/ui/cn";
import { MenuButton, MenuItem, MenuLabel, MenuSeparator } from "@/ui/Popover";
import { Tooltip } from "@/ui/Tooltip";
import { useBrowse } from "./browseStore";
import { useNav } from "./navStore";

const KIND: Record<ProviderView["kind"], string> = { m3u: "M3U", xtream: "Xtream", stalker: "Portal" };

function summary(p: ProviderView): string {
  const s = (p.playlists[0]?.stats ?? {}) as { channels?: number; movies?: number; series?: number };
  const parts = [s.channels ? plural(s.channels, "channel") : null, s.movies ? plural(s.movies, "movie") : null].filter(Boolean);
  return [KIND[p.kind], ...parts].join(" · ");
}

export function PlaylistSwitcher({ compact }: { compact: boolean }) {
  const providers = (useProviders().data ?? []).filter((p) => p.enabled && p.playlists.length > 0);
  const active = pickPlaylist(providers)?.provider ?? null;
  const addPlaylist = useSourceDialog((s) => s.show);
  const setView = useNav((s) => s.setView);
  const switchTo = useMutation({
    mutationFn: (id: ProviderView["id"]) => call("provider_set_default", { id }),
    onSuccess: () => {
      // Categories differ between playlists: start each section from "All".
      const b = useBrowse.getState();
      b.setLiveScope({ kind: "all" });
      b.setLivePlaylist(null);
      b.setMovieCategory("all");
      b.setSeriesCategory("all");
      void queryClient.invalidateQueries({ queryKey: queryKeys.providers });
      void queryClient.invalidateQueries({ queryKey: queryKeys.catalog });
    },
  });
  if (!active) return null;

  return (
    <MenuButton
      width={260}
      label="Playlists"
      trigger={(props) => {
        const button = (
          <button
            {...props}
            type="button"
            aria-label={`Playlist: ${active.name}. Switch playlist`}
            className={cn(
              "pressable focus-ring flex w-full items-center rounded-md border border-line text-left overflow-hidden transition-[height,border-color,background-color] duration-[var(--duration-panel)] ease-[var(--ease-out)] hover:bg-[rgb(var(--rgb-ink)/0.05)]",
              // An even fill, not a brighter outline: the see-through outline took the
              // sidebar glass behind it and lit up unevenly (bright right edge, dim left).
              props["aria-expanded"] && "bg-[rgb(var(--rgb-ink)/0.06)]",
              // The icon stays in place while the menu collapses around it.
              "gap-2.5 px-[11px]",
              compact ? "h-9" : "h-11",
            )}
          >
            <span className="grid size-6 shrink-0 place-items-center rounded-sm bg-gold-soft text-gold">
              <ListVideo size={14} />
            </span>
            <span className={cn("flex min-w-0 flex-1 items-center gap-2.5 transition-opacity duration-[var(--duration-slow)]", compact && "opacity-0")}>
              <span className="min-w-0 flex-1">
                <span className="block truncate text-xs font-semibold text-ink">{active.name}</span>
                <span className="block truncate text-2xs text-ink-4">{providers.length > 1 ? `${providers.length} playlists` : KIND[active.kind]}</span>
              </span>
              <ChevronsUpDown size={14} className="shrink-0 text-ink-3" />
            </span>
          </button>
        );
        return (
          <Tooltip label={`Playlist: ${active.name}`} side="right" disabled={!compact}>
            {button}
          </Tooltip>
        );
      }}
    >
      {(close) => (
        <>
          <MenuLabel>Playlists</MenuLabel>
          {providers.map((p) => (
            <MenuItem
              key={p.id}
              checked={p.id === active.id}
              onSelect={() => {
                if (p.id !== active.id) switchTo.mutate(p.id);
                close();
              }}
            >
              <span className="flex min-w-0 flex-col">
                <span className="truncate">{p.name}</span>
                <span className="truncate text-2xs text-ink-4">{summary(p)}</span>
              </span>
            </MenuItem>
          ))}
          <MenuSeparator />
          <MenuItem
            icon={<Plus />}
            onSelect={() => {
              close();
              addPlaylist();
            }}
          >
            Add playlist
          </MenuItem>
          <MenuItem
            icon={<Settings2 />}
            onSelect={() => {
              close();
              setView("library");
            }}
          >
            Manage playlists
          </MenuItem>
        </>
      )}
    </MenuButton>
  );
}
