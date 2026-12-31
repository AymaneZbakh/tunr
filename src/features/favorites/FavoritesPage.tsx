import { useMemo, useState, type FormEvent, type MouseEvent } from "react";
import { ArrowLeft, ArrowRight, Folder, FolderPlus, Heart, HeartOff, MoreHorizontal, Pencil, Trash2 } from "lucide-react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import type { FavoriteFolder } from "@/bindings/FavoriteFolder";
import type { FavoriteTarget } from "@/bindings/FavoriteTarget";
import { useNav } from "@/app/navStore";
import { favoriteTarget, useActiveLibrary, useChannelList, useFavorites, useMovieList, useSeriesList, type PagedList } from "@/features/library/catalog";
import type { Channel } from "@/features/library/types";
import { BLOCK, useNowNext } from "@/features/live/liveData";
import { useNow } from "@/features/live/useNow";
import { plural } from "@/lib/format";
import { call, IpcCallError } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { Button, IconButton } from "@/ui/Button";
import { ChipBar, FilterChip } from "@/ui/ChipBar";
import { cn } from "@/ui/cn";
import { Dialog } from "@/ui/Dialog";
import { ChannelLogo, PosterCard } from "@/ui/media";
import { ContextMenu, MenuButton, MenuItem, MenuLabel, MenuSeparator, useContextMenu } from "@/ui/Popover";
import { EmptyState } from "@/ui/primitives";
import { PageHeader, Section } from "@/ui/Section";
import { SegmentedTabs } from "@/ui/Tabs";

type Tab = "all" | "channels" | "movies" | "series";

/** "120" or "200+" when more pages exist. */
const countOf = (l: PagedList<unknown>) => l.items.length + (l.hasMore ? 1 : 0);
const labelOf = (l: PagedList<unknown>) => `${l.items.length.toLocaleString()}${l.hasMore ? "+" : ""}`;
const keyOf = (t: FavoriteTarget) => `${t.kind}:${t.id}`;

const INPUT =
  "focus-ring h-control w-full min-w-0 rounded-md border border-line bg-[rgb(var(--rgb-bg)/0.5)] px-3 text-sm placeholder:text-ink-4 hover:border-line-2 focus:border-gold-line";

const foldersKey = [...queryKeys.catalog, "folders"] as const;

function useFolders(enabled: boolean) {
  return useQuery({ queryKey: foldersKey, enabled, queryFn: () => call("folders_list") });
}

/** Item with a favourite target (database items only). */
type Favable = Parameters<typeof favoriteTarget>[0];

/** Name a new folder or rename one. */
function FolderNameDialog({
  open,
  folder,
  onClose,
  onCreated,
}: {
  open: boolean;
  folder: FavoriteFolder | null;
  onClose: () => void;
  onCreated?: (f: FavoriteFolder) => void;
}) {
  const qc = useQueryClient();
  const [name, setName] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [seen, setSeen] = useState<boolean>(false);
  // Reset the field each time the dialog opens.
  if (open !== seen) {
    setSeen(open);
    if (open) {
      setName(folder?.name ?? "");
      setError(null);
    }
  }
  const save = useMutation({
    mutationFn: async (n: string) => {
      if (folder) {
        await call("folder_rename", { id: folder.id, name: n });
        return null;
      }
      return call("folder_create", { name: n });
    },
    onSuccess: (created) => {
      void qc.invalidateQueries({ queryKey: foldersKey });
      if (created) onCreated?.(created);
      onClose();
    },
    onError: (e) => setError(e instanceof IpcCallError ? e.message : String(e)),
  });
  const submit = (e: FormEvent) => {
    e.preventDefault();
    const n = name.trim();
    if (!n) return setError("Give the folder a name.");
    save.mutate(n);
  };
  return (
    <Dialog
      open={open}
      onClose={onClose}
      size="sm"
      title={folder ? "Rename folder" : "New folder"}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" type="submit" form="folder-name" disabled={save.isPending}>
            {folder ? "Rename" : "Create"}
          </Button>
        </>
      }
    >
      <form id="folder-name" onSubmit={submit} className="flex flex-col gap-2">
        <input
          className={INPUT}
          value={name}
          maxLength={60}
          onChange={(e) => (setName(e.target.value), setError(null))}
          placeholder="Weekend movies"
          aria-label="Folder name"
          aria-invalid={error !== null}
        />
        {error && <p className="text-xs text-danger">{error}</p>}
      </form>
    </Dialog>
  );
}

/** Right-click menu of a favourite: file it in folders, or unfavourite it. */
function ItemMenu({
  item,
  at,
  onClose,
  folders,
  onNewFolder,
}: {
  item: Favable | null;
  at: { x: number; y: number } | null;
  onClose: () => void;
  folders: FavoriteFolder[];
  onNewFolder: (target: FavoriteTarget) => void;
}) {
  const qc = useQueryClient();
  const fav = useFavorites();
  const target = item ? favoriteTarget(item) : null;
  const memberOf = useQuery({
    queryKey: [...foldersKey, "of", target ? keyOf(target) : ""],
    enabled: target !== null && at !== null,
    queryFn: () => call("favorite_folders_of", { target: target! }),
  });
  const set = useMutation({
    mutationFn: ({ folder, member }: { folder: number; member: boolean }) => call("folder_set", { folder, target: target!, member }),
    onSettled: () => void qc.invalidateQueries({ queryKey: foldersKey }),
  });
  const inFolder = new Set(memberOf.data ?? []);
  return (
    <ContextMenu at={at} onClose={onClose} label="Favorite options">
      {target && (
        <>
          <MenuLabel>Folders</MenuLabel>
          {folders.map((f) => (
            <MenuItem key={f.id} checked={inFolder.has(f.id)} onSelect={() => set.mutate({ folder: f.id, member: !inFolder.has(f.id) })}>
              {f.name}
            </MenuItem>
          ))}
          <MenuItem icon={<FolderPlus />} onSelect={() => (onClose(), onNewFolder(target))}>
            New folder…
          </MenuItem>
          <MenuSeparator />
        </>
      )}
      {item && (
        <MenuItem icon={<HeartOff />} onSelect={() => (onClose(), fav.toggle(item))}>
          Remove from favorites
        </MenuItem>
      )}
    </ContextMenu>
  );
}

export function FavoritesPage() {
  const reveal = useNav((s) => s.reveal);
  const { mode } = useActiveLibrary();
  const db = mode === "db";
  const qc = useQueryClient();
  const fav = useFavorites();
  const now = useNow();
  const [tab, setTab] = useState<Tab>("all");
  const [folderId, setFolderId] = useState<number | null>(null);
  const [naming, setNaming] = useState<{ folder: FavoriteFolder | null; fileTarget?: FavoriteTarget } | null>(null);
  const [deleting, setDeleting] = useState<FavoriteFolder | null>(null);
  const menu = useContextMenu();
  const [menuItem, setMenuItem] = useState<Favable | null>(null);

  const folders = useFolders(db);
  const folderList = folders.data ?? [];
  const folder = folderList.find((f) => f.id === folderId) ?? null;
  const members = useQuery({
    queryKey: [...foldersKey, "items", folderId],
    enabled: db && folderId !== null,
    queryFn: () => call("folder_items", { folder: folderId! }),
  });
  const memberKeys = useMemo(() => (members.data ? new Set(members.data.map(keyOf)) : null), [members.data]);
  const inView = (i: Favable) => {
    if (!fav.isFavorite(i)) return false;
    if (folderId === null) return true;
    const t = favoriteTarget(i);
    return t !== null && memberKeys !== null && memberKeys.has(keyOf(t));
  };

  const channelList = useChannelList({ category: "favorites", search: "", sort: "title" }, fav.isFavorite);
  const movieList = useMovieList({ category: "all", search: "", sort: "title", favoritesOnly: true });
  const seriesList = useSeriesList({ category: "all", search: "", sort: "title", favoritesOnly: true });
  // Unfavourited items disappear right away, before the lists refetch.
  const channels = channelList.items.filter(inView);
  const movies = movieList.items.filter(inView);
  const series = seriesList.items.filter(inView);
  const total = channels.length + movies.length + series.length;
  const anyFavorite = channelList.items.length + movieList.items.length + seriesList.items.length > 0;
  const more = folderId === null && (channelList.hasMore || movieList.hasMore || seriesList.hasMore);
  const show = (t: Tab) => tab === "all" || tab === t;

  const blocks = useMemo(() => Array.from({ length: Math.ceil(channels.length / BLOCK) }, (_, i) => i), [channels.length]);
  const nowNext = useNowNext(channels, blocks, now);

  const fileIn = useMutation({
    mutationFn: ({ folder: f, target }: { folder: number; target: FavoriteTarget }) => call("folder_set", { folder: f, target, member: true }),
    onSettled: () => void qc.invalidateQueries({ queryKey: foldersKey }),
  });
  const remove = useMutation({
    mutationFn: (id: number) => call("folder_delete", { id }),
    onSettled: () => void qc.invalidateQueries({ queryKey: foldersKey }),
  });
  const reorder = useMutation({
    mutationFn: (ids: number[]) => call("folders_reorder", { ids }),
    onSettled: () => void qc.invalidateQueries({ queryKey: foldersKey }),
  });
  const move = (dir: -1 | 1) => {
    const ids = folderList.map((f) => f.id);
    const i = ids.indexOf(folderId ?? -1);
    const j = i + dir;
    if (i < 0 || j < 0 || j >= ids.length) return;
    [ids[i], ids[j]] = [ids[j]!, ids[i]!];
    // Show the new order at once; the server confirms it.
    qc.setQueryData<FavoriteFolder[]>(foldersKey, ids.map((id) => folderList.find((f) => f.id === id)!));
    reorder.mutate(ids);
  };

  const openMenu = (item: Favable) => (e: MouseEvent) => {
    setMenuItem(item);
    menu.onContextMenu(e);
  };
  const openChannel = (c: Channel) =>
    reveal(c.ref ? { kind: "channel", id: `c${c.ref.channelId}`, title: c.name } : { kind: "channel", id: c.id });

  const folderIndex = folderList.findIndex((f) => f.id === folderId);

  return (
    <div className="flex flex-col gap-6">
      <PageHeader
        subtitle={
          folder
            ? `${plural(total, "item")} in ${folder.name}`
            : total
              ? `${total.toLocaleString()}${more ? "+" : ""} ${total === 1 && !more ? "item" : "items"} saved`
              : "Channels, movies and series you save"
        }
        actions={
          anyFavorite && (
            <SegmentedTabs
              label="Favorite type"
              size="sm"
              value={tab}
              onChange={setTab}
              items={[
                { value: "all", label: "All", count: folderId === null ? countOf(channelList) + countOf(movieList) + countOf(seriesList) : total },
                { value: "channels", label: "Channels", count: channels.length },
                { value: "movies", label: "Movies", count: movies.length },
                { value: "series", label: "Series", count: series.length },
              ]}
            />
          )
        }
      />

      {db && anyFavorite && (
        <div className="flex items-center gap-2">
          <ChipBar label="Folders" className="min-w-0 flex-1">
            <FilterChip selected={folderId === null} onClick={() => setFolderId(null)} icon={<Heart />}>
              All favorites
            </FilterChip>
            {folderList.map((f) => (
              <FilterChip key={f.id} selected={f.id === folderId} onClick={() => setFolderId(f.id)} count={f.count} icon={<Folder />}>
                {f.name}
              </FilterChip>
            ))}
          </ChipBar>
          {folder && (
            <MenuButton
              label={`${folder.name} options`}
              placement="bottom-end"
              trigger={(p) => (
                <IconButton {...p} label="Folder options" size="sm" tooltip={false}>
                  <MoreHorizontal size={16} />
                </IconButton>
              )}
            >
              {(close) => (
                <>
                  <MenuItem icon={<Pencil />} onSelect={() => (close(), setNaming({ folder }))}>
                    Rename…
                  </MenuItem>
                  <MenuItem icon={<ArrowLeft />} disabled={folderIndex <= 0} onSelect={() => (close(), move(-1))}>
                    Move left
                  </MenuItem>
                  <MenuItem icon={<ArrowRight />} disabled={folderIndex >= folderList.length - 1} onSelect={() => (close(), move(1))}>
                    Move right
                  </MenuItem>
                  <MenuSeparator />
                  <MenuItem icon={<Trash2 />} onSelect={() => (close(), setDeleting(folder))}>
                    Delete folder…
                  </MenuItem>
                </>
              )}
            </MenuButton>
          )}
          <Button size="sm" variant="ghost" icon={<FolderPlus size={14} />} onClick={() => setNaming({ folder: null })}>
            New folder
          </Button>
        </div>
      )}

      {!anyFavorite ? (
        <EmptyState icon={<Heart />} title="No favorites yet">
          Use the heart on any channel, movie or series to keep it here.
        </EmptyState>
      ) : total === 0 ? (
        <EmptyState icon={<Folder />} title={folder ? `${folder.name} is empty` : "Nothing here"} compact>
          {folder ? "Right-click a favorite and tick this folder to add it." : "No favorites of this type."}
        </EmptyState>
      ) : (
        <>
          {show("channels") && channels.length > 0 && (
            <Section title="Channels" subtitle={folderId === null && channelList.hasMore ? `First ${labelOf(channelList)}` : plural(channels.length, "channel")}>
              <div className="relative grid grid-cols-[repeat(auto-fill,minmax(240px,1fr))] gap-3">
                {channels.map((c) => (
                  <button
                    key={c.id}
                    type="button"
                    onClick={() => openChannel(c)}
                    onContextMenu={db ? openMenu(c) : undefined}
                    data-card
                    className={cn("panel pressable focus-ring flex items-center gap-3 rounded-lg p-3 text-left hover:-translate-y-0.5 hover:border-line-2")}
                  >
                    <ChannelLogo name={c.name} url={c.logoUrl} size={40} />
                    <div className="min-w-0">
                      <div className="truncate text-sm font-semibold">{c.name}</div>
                      <div className="truncate text-xs text-ink-3">{nowNext(c).now?.title ?? (c.number ? `Ch ${c.number}` : "No guide data")}</div>
                    </div>
                  </button>
                ))}
              </div>
            </Section>
          )}
          {[
            { key: "movies" as const, title: "Movies", items: movies },
            { key: "series" as const, title: "Series", items: series },
          ].map(
            (g) =>
              show(g.key) &&
              g.items.length > 0 && (
                <Section key={g.key} title={g.title}>
                  <div role="list" className="relative grid grid-cols-[repeat(auto-fill,minmax(150px,1fr))] gap-x-[18px] gap-y-5">
                    {g.items.map((m) => (
                      <PosterCard
                        key={m.id}
                        id={m.id}
                        title={m.title}
                        imageUrl={m.posterUrl}
                        meta={[m.year, m.genres[0]].filter(Boolean).join(" · ")}
                        rating={m.rating}
                        favorite
                        onOpen={() => reveal({ kind: g.key === "movies" ? "movie" : "series", id: m.id })}
                        {...(db ? { onContextMenu: openMenu(m) } : {})}
                      />
                    ))}
                  </div>
                </Section>
              ),
          )}
          {db && <p className="text-2xs text-ink-4">Right-click a favorite to file it in folders.</p>}
        </>
      )}

      <ItemMenu
        item={menuItem}
        at={menu.at}
        onClose={menu.close}
        folders={folderList}
        onNewFolder={(target) => setNaming({ folder: null, fileTarget: target })}
      />
      <FolderNameDialog
        open={naming !== null}
        folder={naming?.folder ?? null}
        onClose={() => setNaming(null)}
        onCreated={(f) => {
          if (naming?.fileTarget) fileIn.mutate({ folder: f.id, target: naming.fileTarget });
          else setFolderId(f.id);
        }}
      />
      <Dialog
        open={deleting !== null}
        onClose={() => setDeleting(null)}
        size="sm"
        title={`Delete “${deleting?.name ?? ""}”?`}
        description="The folder goes away; its items stay in your favorites."
        footer={
          <>
            <Button variant="ghost" onClick={() => setDeleting(null)}>
              Cancel
            </Button>
            <Button
              variant="primary"
              onClick={() => {
                if (deleting) remove.mutate(deleting.id);
                if (deleting?.id === folderId) setFolderId(null);
                setDeleting(null);
              }}
            >
              Delete folder
            </Button>
          </>
        }
      >
        {null}
      </Dialog>
    </div>
  );
}
