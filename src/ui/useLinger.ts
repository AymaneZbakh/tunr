import { useEffect, useState } from "react";

/**
 * Keeps showing something for `ms` after it goes away, so it can animate out.
 * `shown` is the value to render (the last one while leaving, then null);
 * `open` is false while it leaves.
 */
export function useLinger<T>(value: T | null, ms: number): { shown: T | null; open: boolean } {
  const [held, setHeld] = useState(value);
  if (value !== null && value !== held) setHeld(value);
  useEffect(() => {
    if (value !== null || held === null) return;
    const t = setTimeout(() => setHeld(null), ms);
    return () => clearTimeout(t);
  }, [value, held, ms]);
  return { shown: value ?? held, open: value !== null };
}
