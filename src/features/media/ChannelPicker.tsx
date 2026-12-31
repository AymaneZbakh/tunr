// Picks a channel from the library by name (multi-view tiles, manual recordings).
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";

import type { LibraryChannel } from "@/bindings/LibraryChannel";
import { useDebounced } from "@/features/library/catalog";
import { call, isTauri } from "@/lib/ipc";
import { ChannelLogo } from "@/ui/media";
import { SearchField } from "@/ui/SearchField";

export function ChannelSearch({ onPick, autoFocus = true }: { onPick: (c: LibraryChannel) => void; autoFocus?: boolean }) {
  const [text, setText] = useState("");
  const search = useDebounced(text.trim(), 200);
  const found = useQuery({
    queryKey: ["media", "channel-search", search],
    queryFn: () => call("library_channels", { query: { search: search || null, limit: 40, favoritesOnly: !search } }),
    enabled: isTauri(),
  });
  const items = found.data?.items ?? [];
  return (
    <div className="flex flex-col gap-3">
      <SearchField value={text} onValueChange={setText} placeholder="Search channels" aria-label="Search channels" autoFocus={autoFocus} />
      <p className="text-2xs font-semibold text-ink-4">{search ? "Channels" : "Favorite channels"}</p>
      <ul className="-mx-2 flex max-h-[320px] flex-col overflow-y-auto" aria-label="Channels">
        {items.map((c) => (
          <li key={c.channelId}>
            <button
              type="button"
              onClick={() => onPick(c)}
              className="pressable focus-ring flex w-full items-center gap-3 rounded-md px-2 py-1.5 text-left hover:bg-[rgb(var(--rgb-ink)/0.06)]"
            >
              <ChannelLogo name={c.name} url={c.logo ?? undefined} size={28} />
              <span className="min-w-0 flex-1 truncate text-sm">{c.name}</span>
              {c.number != null && <span className="text-xs text-ink-4 tabular-nums">{c.number}</span>}
            </button>
          </li>
        ))}
        {!found.isPending && items.length === 0 && (
          <li className="px-2 py-3 text-sm text-ink-3">{search ? "No channel matches." : "No favorite channels yet: search by name."}</li>
        )}
      </ul>
    </div>
  );
}
