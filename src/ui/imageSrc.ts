// Remote artwork goes through the app's local image cache (the `img` protocol
// in src-tauri/src/lib.rs): posters show offline once seen, and the page never
// contacts provider hosts itself, so the CSP can refuse remote images.
import { convertFileSrc } from "@tauri-apps/api/core";

import { isTauri } from "@/lib/ipc";

const REMOTE = /^https?:\/\//i;
const CACHED = /^(?:https?:\/\/img\.localhost\/|img:\/\/localhost\/)/i;

/** The address to load `url` from; non-remote and already mapped addresses are returned as they are. */
export function imageSrc(url: string): string;
export function imageSrc(url: string | null | undefined): string | undefined;
export function imageSrc(url: string | null | undefined): string | undefined {
  if (!url) return undefined;
  if (!isTauri() || !REMOTE.test(url) || CACHED.test(url)) return url;
  try {
    return convertFileSrc(url, "img");
  } catch {
    // A runtime without the converter (test doubles): load it directly.
    return url;
  }
}
