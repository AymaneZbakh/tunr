// Channels no guide lists: accept a suggested guide entry in one click, or
// pick one by hand (the same dialog as on the Live TV page).
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ArrowRight } from "lucide-react";

import type { UnmatchedChannel } from "@/bindings/UnmatchedChannel";
import { MatchGuideDialog } from "@/features/live/MatchGuideDialog";
import { useMapGuide } from "@/features/live/liveData";
import { call, isTauri } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { ChannelLogo } from "@/ui/media";
import { Card } from "@/ui/primitives";

/** Rows shown at once; the rest follow as these get matched. */
const LIMIT = 200;

export function UnmatchedGuide() {
  const unmatched = useQuery({
    // Under the catalog key: mapping a channel (or reading a guide) refreshes it.
    queryKey: [...queryKeys.catalog, "guide-unmatched"],
    enabled: isTauri(),
    queryFn: () => call("guide_unmatched", { limit: LIMIT }),
  });
  const [choosing, setChoosing] = useState<UnmatchedChannel | null>(null);
  const data = unmatched.data;
  if (!data) return null;

  return (
    <section>
      <h2 className="text-lg font-semibold">Channels without a guide</h2>
      <p className="mt-0.5 text-sm text-ink-3">
        {data.guideChannels === 0
          ? "No guide has been read yet. Channels can be matched once a guide is read."
          : data.total === 0
            ? "Every channel is listed in a guide."
            : `${data.total.toLocaleString()} ${data.total === 1 ? "channel is" : "channels are"} not listed in any guide. Use a suggestion or choose the entry yourself.`}
      </p>
      {data.guideChannels > 0 && data.items.length > 0 && (
        <Card className="mt-3 max-h-[480px] overflow-y-auto px-5 py-1">
          <ul aria-label="Channels without a guide">
            {data.items.map((c) => (
              <UnmatchedRow key={c.channelId} channel={c} onChoose={() => setChoosing(c)} />
            ))}
          </ul>
          {data.total > data.items.length && (
            <p className="py-3 text-2xs text-ink-4">
              Showing {data.items.length.toLocaleString()} of {data.total.toLocaleString()}. More appear as these are matched.
            </p>
          )}
        </Card>
      )}
      <MatchGuideDialog
        channel={choosing && { name: choosing.name, ref: { channelId: choosing.channelId, epgId: choosing.epgId, variants: 0 } }}
        mapped={!!choosing?.mapped}
        onClose={() => setChoosing(null)}
      />
    </section>
  );
}

function UnmatchedRow({ channel: c, onChoose }: { channel: UnmatchedChannel; onChoose: () => void }) {
  const map = useMapGuide();
  const s = c.suggestion;
  return (
    <li className="flex items-center gap-3 border-b border-line py-2.5 last:border-0">
      <ChannelLogo name={c.name} url={c.logo ?? undefined} size={30} />
      <div className="min-w-0 flex-1">
        <div className="truncate text-sm text-ink">{c.name}</div>
        <div className="truncate text-2xs text-ink-4">
          {c.epgId ? `${c.mapped ? "Chosen entry" : "Guide id"} ${c.epgId} is in no guide` : "No guide id"}
          {s && (
            <>
              {" "}
              <ArrowRight size={10} className="inline" aria-hidden /> <span className="text-ink-3">{s.displayName ?? s.epgChannel}</span> ·{" "}
              {s.epgChannel} · {s.guide}
            </>
          )}
        </div>
      </div>
      {s && (
        <Button size="sm" disabled={map.isPending} onClick={() => map.mutate({ channelId: c.channelId, epgChannel: s.epgChannel })}>
          Use suggestion
        </Button>
      )}
      <Button size="sm" variant="ghost" onClick={onChoose}>
        Choose…
      </Button>
    </li>
  );
}
