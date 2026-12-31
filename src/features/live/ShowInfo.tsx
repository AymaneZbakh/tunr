// "About this show" in the guide's programme details: what TVmaze knows of the
// show a programme belongs to. Asked only when the user presses the button,
// and only with online lookups on (Settings › Metadata); only the title is
// sent. Several shows can share a name (remakes, other countries' versions):
// each can be seen, in TVmaze's order, and none is presented as certain.
import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { ChevronLeft, ChevronRight, Info } from "lucide-react";

import type { Candidate } from "@/bindings/Candidate";
import { openSourcePage } from "@/features/discover/metadata";
import { RatingLine } from "@/features/library/Identification";
import { call, IpcCallError, isTauri } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { loadSettings } from "@/lib/settings";
import { Button, IconButton } from "@/ui/Button";
import { Artwork } from "@/ui/media";
import { Badge } from "@/ui/primitives";

export function ShowInfo({ title }: { title: string }) {
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings, enabled: isTauri() });
  const [open, setOpen] = useState(false);
  const [index, setIndex] = useState(0);
  const shows = useQuery({
    queryKey: ["tvmaze", "show", title],
    queryFn: () => call("guide_show_info", { title }),
    enabled: open,
    staleTime: Infinity,
    retry: false,
  });
  if (!settings.data?.onlineMetadata) return null;
  if (!open) {
    return (
      <Button size="sm" icon={<Info size={14} />} onClick={() => setOpen(true)} className="mt-2">
        About this show
      </Button>
    );
  }
  const list = shows.data ?? [];
  const show = list[Math.min(index, list.length - 1)];
  return (
    <section aria-label="About this show" className="mt-3 rounded-lg border border-line bg-surface-2/40 p-3">
      {shows.isPending ? (
        <p className="text-sm text-ink-3">Looking it up on TVmaze…</p>
      ) : shows.isError ? (
        <p className="text-sm text-ink-3">{failure(shows.error)}</p>
      ) : !show ? (
        <p className="text-sm text-ink-3">TVmaze has no show called “{title}”.</p>
      ) : (
        <>
          {list.length > 1 && (
            <div className="mb-2 flex items-center gap-1 text-2xs text-ink-4">
              <span className="mr-auto">
                {list.length} shows have this name · {index + 1} of {list.length}
              </span>
              <IconButton size="sm" label="Previous show with this name" disabled={index === 0} onClick={() => setIndex(index - 1)}>
                <ChevronLeft size={14} />
              </IconButton>
              <IconButton size="sm" label="Next show with this name" disabled={index >= list.length - 1} onClick={() => setIndex(index + 1)}>
                <ChevronRight size={14} />
              </IconButton>
            </div>
          )}
          <ShowCard show={show} />
        </>
      )}
    </section>
  );
}

/** Why the lookup failed: unreachable is only said when it is so. */
function failure(error: unknown): string {
  if (error instanceof IpcCallError && (error.kind === "network" || error.kind === "provider"))
    return "TVmaze could not be reached. Try again later.";
  return `Could not look it up: ${error instanceof Error ? error.message : String(error)}`;
}

function ShowCard({ show }: { show: Candidate }) {
  return (
    <div className="flex gap-3">
      {show.poster && (
        <div className="relative aspect-[2/3] w-20 shrink-0 overflow-hidden rounded-md bg-surface-2">
          <Artwork src={show.poster} seed={show.externalId} title={show.title} />
        </div>
      )}
      <div className="min-w-0 flex-1">
        <div className="text-sm font-semibold">
          {show.title}
          {show.year != null && <span className="font-normal text-ink-3"> ({show.year})</span>}
        </div>
        <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs">
          {show.rating && <RatingLine rating={{ ...show.rating, source: "TVmaze", url: show.url }} />}
          {show.genres.map((g) => (
            <Badge key={g} tone="outline">
              {g}
            </Badge>
          ))}
        </div>
        {show.overview && <p className="mt-1.5 line-clamp-5 text-xs leading-relaxed text-ink-2">{show.overview}</p>}
        <p className="mt-1.5 text-2xs text-ink-4">
          From{" "}
          {show.url ? (
            <button
              type="button"
              className="focus-ring rounded-xs underline-offset-2 hover:text-gold hover:underline"
              onClick={() => openSourcePage(show.url ?? "")}
            >
              TVmaze
            </button>
          ) : (
            "TVmaze"
          )}{" "}
          (CC BY-SA)
        </p>
      </div>
    </div>
  );
}
