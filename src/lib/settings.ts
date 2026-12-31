import type { AppSettings } from "@/bindings/AppSettings";
import { call } from "@/lib/ipc";

/** Mirrors `AppSettings::default()` in src-tauri/src/settings.rs. */
export const DEFAULT_SETTINGS: AppSettings = {
  theme: "system",
  hardwareDecoding: true,
  defaultVolume: 80,
  motion: "full",
  preferredLanguage: null,
  preferredQuality: "auto",
  backgroundRefresh: true,
  refreshHours: 12,
  bufferProfile: "automatic",
  subtitleStyle: { size: "medium", color: "white", background: "outline", raised: false },
  subtitlesAlways: false,
  subtitleLanguage: null,
  deinterlace: "auto",
  toneMapping: "auto",
  dynamicPeak: true,
  autoNextEpisode: true,
  onlineMetadata: false,
  checkUpdates: true,
};

/**
 * Fills anything the backend did not send (an older backend build, or a
 * partial response) with defaults, so the settings UI never reads undefined.
 */
export function withSettingDefaults(s: Partial<AppSettings> | null | undefined): AppSettings {
  return {
    ...DEFAULT_SETTINGS,
    ...s,
    subtitleStyle: { ...DEFAULT_SETTINGS.subtitleStyle, ...s?.subtitleStyle },
  };
}

/** Only what is to change: the rest keeps the value saved now. */
export type SettingsChanges = Partial<Omit<AppSettings, "subtitleStyle">> & { subtitleStyle?: Partial<AppSettings["subtitleStyle"]> };

/** What `edited` changes in `from`. */
export function changedSettings(from: AppSettings, edited: AppSettings): SettingsChanges {
  const differing = <T extends object>(a: T, b: T) =>
    Object.fromEntries(Object.entries(b).filter(([k, v]) => JSON.stringify(a[k as keyof T]) !== JSON.stringify(v))) as Partial<T>;
  const { subtitleStyle, ...rest } = differing(from, edited);
  return subtitleStyle ? { ...rest, subtitleStyle: differing(from.subtitleStyle, subtitleStyle) } : rest;
}

export async function loadSettings(): Promise<AppSettings> {
  return withSettingDefaults(await call("settings_get"));
}
