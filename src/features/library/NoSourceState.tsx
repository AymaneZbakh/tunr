import type { ReactNode } from "react";
import { FlaskConical, LoaderCircle, Plus } from "lucide-react";

import { useNav } from "@/app/navStore";
import { useSourceDialog } from "@/features/sources/SourceDialog";
import { PHASE_LABEL } from "@/features/sources/SourcesPanel";
import { plural } from "@/lib/format";
import { isTauri } from "@/lib/ipc";
import { Button } from "@/ui/Button";
import { EmptyState } from "@/ui/primitives";
import { Tooltip } from "@/ui/Tooltip";
import { isImporting, useActiveLibrary, useImportProgress } from "./catalog";
import { PREVIEW_AVAILABLE } from "./libraryStore";

/** Honest empty state shown wherever the library has no imported content. */
export function NoSourceState({ icon, title, children, compact = false }: { icon: ReactNode; title: string; children: ReactNode; compact?: boolean }) {
  const openSettings = useNav((s) => s.openSettings);
  const addSource = useSourceDialog((s) => s.show);
  const add = (
    <Button variant="primary" icon={<Plus size={15} />} disabled={!isTauri()} onClick={() => addSource()}>
      Add source
    </Button>
  );
  return (
    <EmptyState
      icon={icon}
      title={title}
      compact={compact}
      actions={
        <>
          {isTauri() ? add : <Tooltip label="Sources can be added in the desktop app"><span>{add}</span></Tooltip>}
          {PREVIEW_AVAILABLE && (
            <Button icon={<FlaskConical size={15} />} onClick={() => openSettings("preview")}>
              Interface preview
            </Button>
          )}
        </>
      }
    >
      {children}
    </EmptyState>
  );
}

/**
 * Shown when a source exists but this section has nothing (yet): either the
 * import is still running, or the source simply has no items of this kind.
 */
export function SectionEmptyState({ icon, kind }: { icon: ReactNode; kind: "channels" | "movies" | "series" }) {
  const { playlist } = useActiveLibrary();
  const progress = useImportProgress((s) => (playlist ? s.byPlaylist[playlist.id] : undefined));
  const setView = useNav((s) => s.setView);
  if (isImporting(progress) && progress) {
    return (
      <EmptyState icon={<LoaderCircle className="animate-spin" />} title={`${PHASE_LABEL[progress.phase]}…`}>
        {progress.parsed > 0 ? `${plural(progress.parsed, "entry", "entries")} read so far. ` : ""}
        {kind === "channels" ? "Channels" : kind === "movies" ? "Movies" : "Series"} appear here as soon as they are saved.
      </EmptyState>
    );
  }
  return (
    <EmptyState
      icon={icon}
      title={`No ${kind} in this source`}
      actions={<Button onClick={() => setView("library")}>Manage sources</Button>}
    >
      {playlist?.syncError ?? `The current source does not list any ${kind}.`}
    </EmptyState>
  );
}
