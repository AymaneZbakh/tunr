// New versions of TUNR, as the backend reports them (see src-tauri/src/update.rs).
import { useEffect } from "react";
import { listen } from "@tauri-apps/api/event";
import { create } from "zustand";

import type { UpdateView } from "@/bindings/UpdateView";
import { call, isTauri } from "@/lib/ipc";

const UPDATE_EVENT = "update://changed";
const NONE: UpdateView = { configured: false, phase: "idle", version: null, notes: null, percent: null, error: null };

export const useUpdateStore = create<UpdateView>(() => NONE);

/** The state of updates, kept current while something shows it. */
export function useUpdate(): UpdateView {
  useEffect(() => {
    if (!isTauri()) return;
    const off = listen<UpdateView>(UPDATE_EVENT, (e) => useUpdateStore.setState(e.payload));
    void call("update_state")
      .then((v) => useUpdateStore.setState(v))
      .catch(() => undefined);
    return () => void off.then((f) => f()).catch(() => undefined);
  }, []);
  return useUpdateStore();
}
