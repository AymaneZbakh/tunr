// Parental lock: a PIN hides chosen categories everywhere in TUNR (library,
// search, home, favourites, history, playback) until it is entered again.
// The backend does the hiding; this tab sets the PIN and picks categories.
import { useMemo, useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";

import type { CategoryLock } from "@/bindings/CategoryLock";
import type { LockableCategory } from "@/bindings/LockableCategory";
import { call, IpcCallError, isTauri } from "@/lib/ipc";
import { queryClient } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { FieldRow, Switch } from "@/ui/primitives";
import { SearchField } from "@/ui/SearchField";
import { SettingsGroup } from "./SettingsPage";

export const PARENTAL_KEY = ["parental"] as const;
const CATEGORIES_KEY = ["parental", "categories"] as const;

const INPUT =
  "focus-ring h-control w-28 min-w-0 rounded-md border border-line bg-[rgb(var(--rgb-bg)/0.5)] px-3 text-sm tabular-nums tracking-[0.3em] placeholder:tracking-normal placeholder:text-ink-4 hover:border-line-2 focus:border-gold-line";

const errorText = (e: unknown) => (e instanceof IpcCallError ? e.message : e instanceof Error ? e.message : String(e));
const KIND_LABEL: Record<string, string> = { live: "Live TV", movie: "Movies", series: "Series" };

function PinInput({ value, onChange, label, onEnter }: { value: string; onChange: (v: string) => void; label: string; onEnter?: () => void }) {
  return (
    <input
      className={INPUT}
      type="password"
      inputMode="numeric"
      autoComplete="off"
      maxLength={8}
      aria-label={label}
      placeholder={label}
      value={value}
      onChange={(e) => onChange(e.target.value.replace(/\D/g, ""))}
      onKeyDown={(e) => e.key === "Enter" && onEnter?.()}
    />
  );
}

/** Runs a PIN action; on success clears the fields and refreshes everything the lock touches. */
function usePinAction(run: () => Promise<unknown>, reset: () => void) {
  return useMutation({
    mutationFn: run,
    onSuccess: () => {
      reset();
      // What every list shows depends on the lock.
      void queryClient.invalidateQueries();
    },
  });
}

export function ParentalSettings() {
  const status = useQuery({ queryKey: PARENTAL_KEY, queryFn: () => call("parental_status"), enabled: isTauri() });
  const s = status.data;
  return (
    <SettingsGroup
      title="Parental lock"
      description="Locked categories disappear from the library, search, home, favourites and history, and cannot be played, until the PIN is entered. TUNR locks again at every start."
    >
      {!isTauri() || !s ? (
        <p className="py-3.5 text-sm text-ink-3">{!isTauri() ? "Available in the TUNR app." : status.isError ? `Could not read the lock: ${errorText(status.error)}` : "Loading…"}</p>
      ) : !s.pinSet ? (
        <SetPinRow />
      ) : s.engaged ? (
        <UnlockRow />
      ) : (
        <>
          <LockNowRow />
          <ChangePinRow />
        </>
      )}
      {s && !s.engaged && <CategoryLocks />}
    </SettingsGroup>
  );
}

function SetPinRow() {
  const [pin, setPin] = useState("");
  const [again, setAgain] = useState("");
  const mismatch = again.length > 0 && pin !== again;
  const action = usePinAction(
    () => call("parental_set_pin", { current: null, pin }),
    () => (setPin(""), setAgain("")),
  );
  const ready = pin.length >= 4 && pin === again && !action.isPending;
  return (
    <FieldRow label="Set a PIN" description="4 to 8 digits. Setting it locks the categories chosen below right away.">
      {(action.isError || mismatch) && (
        <span role="status" className="text-xs text-ink-2">
          {mismatch ? "The PINs differ" : errorText(action.error)}
        </span>
      )}
      <PinInput value={pin} onChange={setPin} label="PIN" />
      <PinInput value={again} onChange={setAgain} label="Repeat" onEnter={() => ready && action.mutate()} />
      <Button size="sm" disabled={!ready} onClick={() => action.mutate()}>
        Set PIN
      </Button>
    </FieldRow>
  );
}

function UnlockRow() {
  const [pin, setPin] = useState("");
  const action = usePinAction(
    () => call("parental_unlock", { pin }),
    () => setPin(""),
  );
  const ready = pin.length >= 4 && !action.isPending;
  return (
    <FieldRow label="Locked" description="Enter the PIN to show locked categories and manage the lock.">
      {action.isError && (
        <span role="status" className="text-xs text-ink-2">
          {errorText(action.error)}
        </span>
      )}
      <PinInput value={pin} onChange={setPin} label="PIN" onEnter={() => ready && action.mutate()} />
      <Button size="sm" disabled={!ready} onClick={() => action.mutate()}>
        Unlock
      </Button>
    </FieldRow>
  );
}

function LockNowRow() {
  const action = usePinAction(
    () => call("parental_lock"),
    () => undefined,
  );
  return (
    <FieldRow label="Unlocked" description="Locked categories are visible until you lock again or restart TUNR.">
      <Button size="sm" disabled={action.isPending} onClick={() => action.mutate()}>
        Lock now
      </Button>
    </FieldRow>
  );
}

function ChangePinRow() {
  const [current, setCurrent] = useState("");
  const [pin, setPin] = useState("");
  const reset = () => (setCurrent(""), setPin(""));
  const change = usePinAction(() => call("parental_set_pin", { current, pin }), reset);
  const remove = usePinAction(() => call("parental_remove_pin", { current }), reset);
  const error = change.error ?? remove.error;
  const busy = change.isPending || remove.isPending;
  return (
    <FieldRow label="Change or remove the PIN" description="Removing it turns the lock off; the chosen categories are kept.">
      {error && (
        <span role="status" className="text-xs text-ink-2">
          {errorText(error)}
        </span>
      )}
      <PinInput value={current} onChange={setCurrent} label="Current" />
      <PinInput value={pin} onChange={setPin} label="New PIN" />
      <Button size="sm" variant="ghost" disabled={busy || current.length < 4} onClick={() => remove.mutate()}>
        Remove
      </Button>
      <Button size="sm" disabled={busy || current.length < 4 || pin.length < 4} onClick={() => change.mutate()}>
        Change
      </Button>
    </FieldRow>
  );
}

function CategoryLocks() {
  const cats = useQuery({ queryKey: CATEGORIES_KEY, queryFn: () => call("parental_categories"), enabled: isTauri() });
  const [filter, setFilter] = useState("");
  const toggle = useMutation({
    mutationFn: (change: CategoryLock) => call("parental_set_categories", { changes: [change] }),
    onSettled: () => {
      void queryClient.invalidateQueries({ queryKey: CATEGORIES_KEY });
      void queryClient.invalidateQueries({ queryKey: PARENTAL_KEY });
    },
  });
  const shown = useMemo(() => {
    const f = filter.trim().toLowerCase();
    const all = cats.data ?? [];
    // Locked first, so what is locked stays in view in a long list.
    return all.filter((c) => !f || c.name.toLowerCase().includes(f)).sort((a, b) => Number(b.locked) - Number(a.locked));
  }, [cats.data, filter]);
  const sources = new Set((cats.data ?? []).map((c) => c.source)).size;
  const key = (c: LockableCategory) => `${c.playlistId}|${c.kind}|${c.sourceId}`;
  return (
    <div className="py-3.5">
      <div className="flex items-center justify-between gap-4">
        <div className="min-w-0">
          <div className="text-sm font-medium">Locked categories</div>
          <div className="mt-0.5 text-xs text-ink-3">
            {cats.isError ? `Could not list categories: ${errorText(cats.error)}` : `${(cats.data ?? []).filter((c) => c.locked).length} locked`}
          </div>
        </div>
        <div className="w-60">
          <SearchField value={filter} onValueChange={setFilter} placeholder="Filter categories" size="sm" />
        </div>
      </div>
      <ul className="mt-3 max-h-80 overflow-y-auto rounded-md border border-line" aria-label="Categories">
        {shown.length === 0 && <li className="px-3 py-3 text-sm text-ink-3">{cats.isPending ? "Loading…" : "No categories"}</li>}
        {shown.map((c) => (
          <li key={key(c)} className="flex items-center justify-between gap-4 px-3 py-2 not-last:border-b not-last:border-line">
            <span className="min-w-0 truncate text-sm">
              {c.name}
              <span className="ml-2 text-xs text-ink-4">
                {KIND_LABEL[c.kind] ?? c.kind}
                {sources > 1 && ` · ${c.source}`}
              </span>
            </span>
            <Switch
              checked={c.locked}
              label={`Lock ${c.name}`}
              disabled={toggle.isPending}
              onChange={(locked) => toggle.mutate({ playlistId: c.playlistId, kind: c.kind, sourceId: c.sourceId, locked })}
            />
          </li>
        ))}
      </ul>
    </div>
  );
}
