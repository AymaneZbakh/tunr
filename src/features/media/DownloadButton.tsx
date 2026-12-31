// Download action for a movie or an episode: shows where its download stands
// and leads to the Downloads page once it exists.
import { useState } from "react";
import { Check, Download, LoaderCircle } from "lucide-react";

import { useNav } from "@/app/navStore";
import type { ItemRef } from "@/bindings/ItemRef";
import { isTauri } from "@/lib/ipc";
import { Button } from "@/ui/Button";
import { DOWNLOAD_STATE, downloadItem, useDownloadOf } from "./mediaData";

export function DownloadButton({ item, title, small = false }: { item: ItemRef; title: string; small?: boolean }) {
  const size = small ? "sm" : "md";
  const existing = useDownloadOf(item).data;
  const setView = useNav((s) => s.setView);
  const [busy, setBusy] = useState(false);
  if (!isTauri()) return null;
  if (existing && existing.state !== "cancelled") {
    const done = existing.state === "completed";
    const pct = existing.bytesTotal ? Math.floor((existing.bytesDone / existing.bytesTotal) * 100) : null;
    return (
      <Button
        size={size}
        icon={done ? <Check size={small ? 12 : 14} /> : <LoaderCircle size={small ? 12 : 14} className={existing.state === "downloading" ? "animate-spin" : ""} />}
        onClick={() => setView("downloads")}
        title="Open Downloads"
      >
        {done ? "Downloaded" : existing.state === "downloading" && pct != null ? `Downloading ${pct}%` : DOWNLOAD_STATE[existing.state]}
      </Button>
    );
  }
  return (
    <Button
      size={size}
      icon={<Download size={small ? 12 : 14} />}
      disabled={busy}
      onClick={() => {
        setBusy(true);
        void downloadItem(item, title).finally(() => setBusy(false));
      }}
    >
      Download
    </Button>
  );
}
