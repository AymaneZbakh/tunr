// Choose a channel's guide entry by hand, from every guide TUNR has read
// (sources' own guides and guides you added).
import { useEffect, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Check, Link2Off } from "lucide-react";

import { useDebounced } from "@/features/library/catalog";
import type { Channel } from "@/features/library/types";
import { call } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { cn } from "@/ui/cn";
import { ChannelLogo } from "@/ui/media";
import { SearchField } from "@/ui/SearchField";
import { useMapGuide } from "./liveData";

export function MatchGuideDialog({ channel, mapped, onClose }: { channel: Pick<Channel, "name" | "ref"> | null; mapped: boolean; onClose: () => void }) {
  const [text, setText] = useState("");
  useEffect(() => setText(channel?.name ?? ""), [channel]);
  const search = useDebounced(text, 150);
  const results = useQuery({
    queryKey: [...queryKeys.catalog, "guide-channels", search],
    enabled: !!channel && search.trim().length > 0,
    queryFn: () => call("guide_channels_search", { text: search, limit: 40 }),
    placeholderData: (prev) => prev,
  });
  const map = useMapGuide();
  const current = channel?.ref?.epgId ?? null;
  const choose = (epgChannel: string | null) => {
    if (!channel?.ref) return;
    map.mutate({ channelId: channel.ref.channelId, epgChannel }, { onSuccess: onClose });
  };

  return (
    <Dialog
      open={!!channel}
      onClose={onClose}
      title={`Guide for ${channel?.name ?? ""}`}
      description="Pick the guide entry that matches this channel. The guides that list it refresh in the background."
      footer={
        mapped ? (
          <Button variant="ghost" icon={<Link2Off size={14} />} onClick={() => choose(null)} disabled={map.isPending}>
            Use the source's guide id
          </Button>
        ) : undefined
      }
    >
      <SearchField value={text} onValueChange={setText} placeholder="Search guide channels" aria-label="Search guide channels" autoFocus />
      <div className="mt-3 flex max-h-[360px] flex-col gap-0.5 overflow-y-auto" role="listbox" aria-label="Guide channels">
        {(results.data ?? []).map((g) => {
          const selected = current !== null && current.toLowerCase() === g.epgChannel.toLowerCase();
          return (
            <button
              key={`${g.guide}:${g.epgChannel}`}
              type="button"
              role="option"
              aria-selected={selected}
              disabled={map.isPending}
              onClick={() => choose(g.epgChannel)}
              className={cn("focus-ring flex items-center gap-3 rounded-md px-2.5 py-2 text-left hover:bg-surface-3", selected && "bg-surface-2")}
            >
              <ChannelLogo name={g.displayName ?? g.epgChannel} url={g.icon ?? undefined} size={30} />
              <div className="min-w-0 flex-1">
                <div className="truncate text-sm text-ink">{g.displayName ?? g.epgChannel}</div>
                <div className="truncate text-2xs text-ink-4">
                  {g.epgChannel} · {g.guide}
                </div>
              </div>
              {selected && <Check size={14} className="text-gold" />}
            </button>
          );
        })}
        {search.trim() !== "" && results.data?.length === 0 && (
          <p className="px-2.5 py-6 text-center text-sm text-ink-4">No guide lists a channel by that name. Guides appear here after they have been read once.</p>
        )}
        {map.error && <p className="px-2.5 py-2 text-xs text-danger">{String((map.error as Error).message ?? map.error)}</p>}
      </div>
    </Dialog>
  );
}
