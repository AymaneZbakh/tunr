// Settings › About: whether a newer TUNR is out, and installing it.
import { useState } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";

import type { CloseWarning } from "@/bindings/CloseWarning";
import type { UpdateView } from "@/bindings/UpdateView";
import { closeText } from "@/app/CloseGuard";
import { call } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { loadSettings } from "@/lib/settings";
import { Button } from "@/ui/Button";
import { Dialog } from "@/ui/Dialog";
import { FieldRow, ProgressBar, Switch } from "@/ui/primitives";
import { useUpdate, useUpdateStore } from "./update";

export function updateText(u: UpdateView): string {
  if (!u.configured) return "This version of TUNR does not receive updates yet.";
  if (u.error) return u.error;
  switch (u.phase) {
    case "checking":
      return "Looking for a newer version…";
    case "upToDate":
      return "You have the latest version.";
    case "available":
      return `TUNR ${u.version ?? ""} is available. TUNR closes to install it, then opens again.`;
    case "downloading":
      return u.percent === null ? "Downloading the update…" : `Downloading the update… ${u.percent}%`;
    case "installing":
      return "Installing. TUNR will open again in a moment.";
    default:
      return "Checks TUNR’s website for a newer version. Nothing about you or your library is sent.";
  }
}

export function UpdateSettings() {
  const qc = useQueryClient();
  const u = useUpdate();
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings });
  const [warning, setWarning] = useState<CloseWarning | null>(null);
  const check = useMutation({ mutationFn: () => call("update_check"), onSuccess: (v) => useUpdateStore.setState(v) });
  const install = useMutation({ mutationFn: (confirmed: boolean) => call("update_install", { confirmed }), onSuccess: setWarning });
  const save = useMutation({
    mutationFn: (checkUpdates: boolean) => call("settings_update", { changes: { checkUpdates } }),
    onSuccess: (saved) => qc.setQueryData(queryKeys.settings, saved),
  });
  const busy = u.phase === "checking" || u.phase === "downloading" || u.phase === "installing";
  const text = warning && closeText(warning);

  return (
    <>
      <FieldRow label="Updates" description={updateText(u)}>
        {u.phase === "downloading" ? (
          <ProgressBar value={(u.percent ?? 0) / 100} className="w-32" />
        ) : u.version !== null && (u.phase === "available" || u.phase === "installing") ? (
          <Button variant="primary" size="sm" disabled={busy || install.isPending} onClick={() => install.mutate(false)}>
            Update now
          </Button>
        ) : (
          <Button variant="secondary" size="sm" disabled={!u.configured || busy} onClick={() => check.mutate()}>
            Check now
          </Button>
        )}
      </FieldRow>
      {u.phase === "available" && u.notes && (
        <div className="pb-4">
          <p className="text-xs font-semibold text-ink-3">What’s new</p>
          <p className="mt-1 max-h-48 overflow-y-auto text-sm whitespace-pre-line text-ink-2">{u.notes}</p>
        </div>
      )}
      {u.configured && (
        <FieldRow label="Check for updates automatically" description="Twice a day while TUNR is open. An update is installed only when you choose to.">
          <Switch
            label="Check for updates automatically"
            checked={settings.data?.checkUpdates ?? true}
            onChange={(v) => save.mutate(v)}
          />
        </FieldRow>
      )}
      {text && (
        <Dialog
          open
          onClose={() => setWarning(null)}
          title={warning.recording.length > 0 ? "Stop recording and update?" : "Update before your recording?"}
          size="sm"
          footer={
            <>
              <Button
                onClick={() => {
                  setWarning(null);
                  install.mutate(true);
                }}
              >
                {warning.recording.length > 0 ? "Stop and update" : "Update anyway"}
              </Button>
              <Button variant="primary" onClick={() => setWarning(null)}>
                Not now
              </Button>
            </>
          }
        >
          <div className="flex flex-col gap-2 text-sm text-ink-2">
            {text.lines.map((l) => (
              <p key={l}>{l}</p>
            ))}
          </div>
        </Dialog>
      )}
    </>
  );
}
