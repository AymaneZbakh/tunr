import { useEffect, useState, type FormEvent } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import { Activity, Cable, CalendarRange, Check, CircleDot, Database, FlaskConical, Info, Keyboard, MonitorPlay, ScanSearch, ShieldCheck, SlidersHorizontal } from "lucide-react";

import { useNav, type SettingsTab } from "@/app/navStore";
import type { AppSettings } from "@/bindings/AppSettings";
import type { Motion } from "@/bindings/Motion";
import type { PreferredQuality } from "@/bindings/PreferredQuality";
import { applyMotion, systemReducesMotion } from "@/lib/motion";
import { applyTheme, themeName, THEMES } from "@/lib/theme";
import { PREVIEW_AVAILABLE, useLibrary } from "@/features/library/libraryStore";
import { BUFFER_PROFILES, DEINTERLACE, SUB_BACKGROUNDS, SUB_COLORS, SUB_SIZES, TONE_MAPPING } from "@/features/player/labels";
import { PlayerPocPage } from "@/features/player/PlayerPocPage";
import { DiagnosticsPanel } from "@/features/status/StatusPage";
import { PrivacySettings, SourcesSettings, StorageSettings } from "./DataSettings";
import { GuideSettings } from "./GuideSettings";
import { MediaSettings } from "@/features/media/MediaSettings";
import { MetadataSettings } from "./MetadataSettings";
import { AboutSettings } from "./AboutSettings";
import { call, IpcCallError } from "@/lib/ipc";
import { changedSettings, loadSettings, type SettingsChanges } from "@/lib/settings";
import { queryKeys } from "@/lib/queryClient";
import { Button } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Card, FieldRow, Switch } from "@/ui/primitives";
import { Kbd } from "@/ui/SearchField";
import { Select, type SelectOption } from "@/ui/Select";
import { SegmentedTabs, type TabItem } from "@/ui/Tabs";

const TABS: TabItem<SettingsTab>[] = [
  { value: "general", label: "General", icon: <Keyboard /> },
  { value: "sources", label: "Sources", icon: <Cable /> },
  { value: "playback", label: "Playback", icon: <SlidersHorizontal /> },
  { value: "guide", label: "TV guide", icon: <CalendarRange /> },
  { value: "recordings", label: "Recordings", icon: <CircleDot /> },
  { value: "metadata", label: "Metadata", icon: <ScanSearch /> },
  { value: "privacy", label: "Privacy", icon: <ShieldCheck /> },
  { value: "storage", label: "Storage", icon: <Database /> },
  { value: "diagnostics", label: "Diagnostics", icon: <Activity /> },
  { value: "lab", label: "Playback lab", icon: <MonitorPlay /> },
  { value: "about", label: "About", icon: <Info /> },
  ...(PREVIEW_AVAILABLE ? [{ value: "preview" as const, label: "Interface preview", icon: <FlaskConical /> }] : []),
];

export function SettingsPage() {
  const { settingsTab: stored, openSettings } = useNav();
  // A tab restored from an older session may not exist in this build.
  const settingsTab = TABS.some((t) => t.value === stored) ? stored : "general";
  return (
    <div className="flex items-start gap-7">
      {/* Stays in view while a long section scrolls. */}
      <SegmentedTabs
        vertical
        label="Settings sections"
        items={TABS}
        value={settingsTab}
        onChange={openSettings}
        className="sticky top-[var(--page-top)] w-[180px] shrink-0"
      />
      <div key={settingsTab} className="min-w-0 flex-1 animate-view-in">
        {settingsTab === "general" && <GeneralSettings />}
        {settingsTab === "sources" && <SourcesSettings />}
        {settingsTab === "privacy" && <PrivacySettings />}
        {settingsTab === "storage" && <StorageSettings />}
        {settingsTab === "playback" && <PlaybackSettings />}
        {settingsTab === "metadata" && <MetadataSettings />}
        {settingsTab === "guide" && <GuideSettings />}
        {settingsTab === "recordings" && <MediaSettings />}
        {settingsTab === "diagnostics" && <DiagnosticsPanel />}
        {settingsTab === "lab" && (
          <div className="h-[min(680px,calc(100vh-190px))] min-h-[440px]">
            <PlayerPocPage />
          </div>
        )}
        {settingsTab === "about" && <AboutSettings />}
        {settingsTab === "preview" && <PreviewSettings />}
      </div>
    </div>
  );
}

export function SettingsGroup({ title, description, children }: { title: string; description?: string; children: React.ReactNode }) {
  return (
    <section className="max-w-[760px]">
      <h2 className="text-lg font-semibold">{title}</h2>
      {description && <p className="mt-0.5 text-sm text-ink-3">{description}</p>}
      <Card className="mt-3 px-5 py-1">{children}</Card>
    </section>
  );
}

const SHORTCUTS: [string, string][] = [
  ["Search library", "Ctrl K"],
  ["Search: filter by type (all, channels … guide)", "Alt 0–5"],
  ["Open settings", "Ctrl ,"],
  ["Move through channels", "↑ ↓"],
  ["Play selected channel", "Enter"],
  ["Add or remove a favorite channel", "F"],
  ["Move a favorite (My order)", "Alt ↑ ↓"],
  ["Guide: move between programmes", "← →"],
  ["Guide: back to now", "Home"],
  ["Guide: remind me", "R"],
  ["Close menus, dialogs, fullscreen", "Esc"],
  ["Player: play / pause", "Space"],
  ["Player: back / forward 10 s (films, episodes)", "← →"],
  ["Player: volume", "↑ ↓"],
  ["Player: mute", "M"],
  ["Player: full screen", "F"],
];

function GeneralSettings() {
  return (
    <div className="flex flex-col gap-8">
      <SettingsGroup title="Appearance">
        <ThemeSetting />
        <MotionSetting />
      </SettingsGroup>
      <SettingsGroup title="Keyboard shortcuts">
        {SHORTCUTS.map(([label, keys]) => (
          <FieldRow key={label} label={label}>
            <Kbd>{keys}</Kbd>
          </FieldRow>
        ))}
      </SettingsGroup>
    </div>
  );
}

const MOTION_OPTIONS: TabItem<Motion>[] = [
  { value: "system", label: "Match Windows" },
  { value: "full", label: "Always animate" },
  { value: "reduced", label: "Reduce motion" },
];

/** The themes as small pictures of the app. Saved immediately. */
export function ThemeSetting() {
  const queryClient = useQueryClient();
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings });
  const save = useMutation({
    mutationFn: (changes: SettingsChanges) => call("settings_update", { changes }),
    onSuccess: (saved) => queryClient.setQueryData(queryKeys.settings, saved),
    // Not saved: back to the one that is.
    onError: () => settings.data && applyTheme(settings.data.theme),
  });
  // The one just picked, until it is saved.
  const current = themeName(save.isPending ? save.variables.theme : settings.data?.theme);
  return (
    <div className="border-b border-line py-3.5">
      <div className="text-sm font-medium">Theme</div>
      <div className="mt-0.5 text-xs text-ink-3">Films and channels always play on black, whichever you choose.</div>
      <div role="radiogroup" aria-label="Theme" className="mt-3 grid grid-cols-[repeat(auto-fill,minmax(124px,1fr))] gap-2.5">
        {THEMES.map((t) => (
          <button
            key={t.value}
            type="button"
            role="radio"
            aria-checked={t.value === current}
            disabled={!settings.data}
            onClick={() => {
              if (!settings.data || t.value === current) return;
              applyTheme(t.value);
              save.mutate({ theme: t.value });
            }}
            className={cn(
              "pressable focus-ring rounded-lg border p-1.5 text-left",
              t.value === current ? "border-gold bg-gold-soft" : "border-line hover:border-line-2",
            )}
          >
            <span data-theme={t.value} aria-hidden className="flex h-[68px] gap-1.5 overflow-hidden rounded-md border border-line-2 bg-bg p-1.5">
              <span className="flex w-1/4 flex-col gap-1 rounded-xs bg-surface p-1">
                <span className="h-1 w-full rounded-full bg-gold" />
                <span className="h-1 w-3/4 rounded-full bg-ink-4" />
                <span className="h-1 w-3/4 rounded-full bg-ink-4" />
              </span>
              <span className="flex min-w-0 flex-1 flex-col gap-1">
                <span className="h-1.5 w-2/3 rounded-full bg-ink" />
                <span className="flex min-h-0 flex-1 flex-col justify-end rounded-xs bg-surface p-1">
                  <span className="h-2 w-1/2 rounded-full bg-gold" />
                </span>
              </span>
            </span>
            <span className="mt-1.5 flex items-center justify-between px-0.5 text-xs font-medium">
              {t.label}
              {t.value === current && <Check size={13} className="text-gold" aria-hidden />}
            </span>
          </button>
        ))}
      </div>
      {save.error && (
        <p role="alert" className="mt-2 text-xs text-danger">
          The theme could not be saved.
        </p>
      )}
    </div>
  );
}

/** Saved immediately: it's a preference you want to see take effect as you pick it. */
export function MotionSetting() {
  const queryClient = useQueryClient();
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings });
  const save = useMutation({
    mutationFn: (changes: SettingsChanges) => call("settings_update", { changes }),
    onSuccess: (saved) => {
      queryClient.setQueryData(queryKeys.settings, saved);
      applyMotion(saved.motion);
    },
  });
  const motion = settings.data?.motion ?? "full";
  const windowsOff = systemReducesMotion();
  const description =
    motion === "system" && windowsOff
      ? "Windows animation effects are off, so TUNR isn’t animating. Choose Always animate to turn on smooth scrolling and sliding highlights."
      : "Smooth scrolling, sliding highlights and transitions.";

  return (
    <FieldRow label="Motion" description={description}>
      <SegmentedTabs
        label="Motion"
        size="sm"
        items={MOTION_OPTIONS}
        value={motion}
        onChange={(m) => {
          if (!settings.data) return;
          applyMotion(m);
          save.mutate({ motion: m });
        }}
      />
    </FieldRow>
  );
}

const LANGUAGE_OPTIONS: SelectOption<string>[] = [
  { value: "none", label: "No preference" },
  { value: "en", label: "English" },
  { value: "fr", label: "French" },
  { value: "de", label: "German" },
  { value: "es", label: "Spanish" },
  { value: "it", label: "Italian" },
  { value: "pt", label: "Portuguese" },
  { value: "nl", label: "Dutch" },
  { value: "ar", label: "Arabic" },
  { value: "tr", label: "Turkish" },
  { value: "pl", label: "Polish" },
];

const QUALITY_OPTIONS: SelectOption<PreferredQuality>[] = [
  { value: "auto", label: "Automatic" },
  { value: "best", label: "Highest" },
  { value: "fhd", label: "Full HD" },
  { value: "hd", label: "HD" },
  { value: "sd", label: "SD (saves data)" },
];

const REFRESH_OPTIONS: SelectOption<string>[] = [
  { value: "6", label: "6 hours" },
  { value: "12", label: "12 hours" },
  { value: "24", label: "1 day" },
  { value: "72", label: "3 days" },
  { value: "168", label: "1 week" },
];

const withHints = <T extends string>(list: { value: T; label: string; hint?: string }[]): SelectOption<T>[] =>
  list.map((o) => ({ value: o.value, label: o.hint ? `${o.label} · ${o.hint}` : o.label }));

export function PlaybackSettings() {
  const queryClient = useQueryClient();
  // Always refetch: choices made in the player menus are saved by the backend.
  const settings = useQuery({ queryKey: queryKeys.settings, queryFn: loadSettings, refetchOnMount: "always" });
  const [draft, setDraft] = useState<AppSettings | null>(null);

  useEffect(() => {
    if (settings.data) setDraft(settings.data);
  }, [settings.data]);

  const save = useMutation({
    mutationFn: (changes: SettingsChanges) => call("settings_update", { changes }),
    onSuccess: (saved) => queryClient.setQueryData(queryKeys.settings, saved),
  });

  if (!draft) {
    return <p className="text-sm text-ink-3">{settings.error ? `Could not load settings: ${String(settings.error)}` : "Loading settings…"}</p>;
  }

  const dirty = JSON.stringify(draft) !== JSON.stringify(settings.data);
  const onSubmit = (e: FormEvent) => {
    e.preventDefault();
    if (settings.data) save.mutate(changedSettings(settings.data, draft));
  };

  return (
    <form onSubmit={onSubmit} className="flex flex-col gap-4">
      <SettingsGroup title="Playback" description="Saved settings also apply to what is playing now. The player menus change the same settings.">
        <FieldRow label="Hardware decoding" description="Use the GPU to decode video when it is safe to (d3d11va).">
          <Switch label="Hardware decoding" checked={draft.hardwareDecoding} onChange={(v) => setDraft({ ...draft, hardwareDecoding: v })} />
        </FieldRow>
        <FieldRow label="Default volume" description="Starting volume for new playback sessions.">
          <input
            type="range"
            min={0}
            max={100}
            aria-label="Default volume"
            value={draft.defaultVolume}
            onChange={(e) => setDraft({ ...draft, defaultVolume: Number(e.target.value) })}
            style={{ "--fill": `${draft.defaultVolume}%` } as React.CSSProperties}
            className="w-44"
          />
          <span className="w-8 text-right text-sm text-ink-2 tabular-nums">{draft.defaultVolume}</span>
        </FieldRow>
        <FieldRow label="Buffering" description="Automatic buffers little for live MPEG-TS (fast zapping), more for live HLS, and deeply for films and episodes.">
          <Select label="Buffering" value={draft.bufferProfile} options={withHints(BUFFER_PROFILES)} onChange={(v) => setDraft({ ...draft, bufferProfile: v })} />
        </FieldRow>
        <FieldRow label="Deinterlacing" description="Automatic deinterlaces only video that is marked as interlaced (common on live TV).">
          <Select label="Deinterlacing" value={draft.deinterlace} options={withHints(DEINTERLACE)} onChange={(v) => setDraft({ ...draft, deinterlace: v })} />
        </FieldRow>
        <FieldRow label="HDR tone mapping" description="How HDR video is fitted to an SDR display. Used only when the video is HDR.">
          <Select label="Tone mapping" value={draft.toneMapping} options={withHints(TONE_MAPPING)} onChange={(v) => setDraft({ ...draft, toneMapping: v })} />
        </FieldRow>
        <FieldRow label="Scene brightness analysis" description="Measure each HDR scene for tone mapping. Uses a little more GPU.">
          <Switch label="Scene brightness analysis" checked={draft.dynamicPeak} onChange={(v) => setDraft({ ...draft, dynamicPeak: v })} />
        </FieldRow>
        <FieldRow label="Play next episode automatically" description="When an episode ends, the next one in the series starts, if one of your sources offers it.">
          <Switch label="Play next episode automatically" checked={draft.autoNextEpisode} onChange={(v) => setDraft({ ...draft, autoNextEpisode: v })} />
        </FieldRow>
      </SettingsGroup>
      <SettingsGroup title="Subtitles" description="Applies to text subtitles (SRT, ASS without its own styling). Picture-based subtitles keep their look.">
        <FieldRow label="Size">
          <Select label="Size" value={draft.subtitleStyle.size} options={SUB_SIZES} onChange={(v) => setDraft({ ...draft, subtitleStyle: { ...draft.subtitleStyle, size: v } })} />
        </FieldRow>
        <FieldRow label="Colour">
          <Select label="Colour" value={draft.subtitleStyle.color} options={SUB_COLORS.map(({ value, label }) => ({ value, label }))} onChange={(v) => setDraft({ ...draft, subtitleStyle: { ...draft.subtitleStyle, color: v } })} />
        </FieldRow>
        <FieldRow label="Background">
          <Select label="Background" value={draft.subtitleStyle.background} options={SUB_BACKGROUNDS} onChange={(v) => setDraft({ ...draft, subtitleStyle: { ...draft.subtitleStyle, background: v } })} />
        </FieldRow>
        <FieldRow label="Raise above the bottom edge" description="Keeps subtitles clear of the player controls and letterbox bars.">
          <Switch label="Raise subtitles" checked={draft.subtitleStyle.raised} onChange={(v) => setDraft({ ...draft, subtitleStyle: { ...draft.subtitleStyle, raised: v } })} />
        </FieldRow>
      </SettingsGroup>
      <SettingsGroup
        title="Versions & sources"
        description="When several sources (or one source) offer the same channel or title, TUNR shows it once and plays the version that best matches these preferences. Every version stays available."
      >
        <FieldRow label="Preferred language" description="Versions in this language play first; multi-language versions come next.">
          <Select
            label="Language"
            value={draft.preferredLanguage ?? "none"}
            options={LANGUAGE_OPTIONS}
            onChange={(v) => setDraft({ ...draft, preferredLanguage: v === "none" ? null : v })}
          />
        </FieldRow>
        <FieldRow label="Preferred quality" description="Automatic prefers Full HD, then HD, then 4K, so playback starts reliably.">
          <Select
            label="Quality"
            value={draft.preferredQuality}
            options={QUALITY_OPTIONS}
            onChange={(v) => setDraft({ ...draft, preferredQuality: v })}
          />
        </FieldRow>
        <FieldRow label="Refresh sources in the background" description="TUNR opens with your saved library and refreshes older sources and guides while you watch.">
          <Switch label="Refresh sources in the background" checked={draft.backgroundRefresh} onChange={(v) => setDraft({ ...draft, backgroundRefresh: v })} />
        </FieldRow>
        <FieldRow label="Refresh after" description="How old a source's catalog and guide may get before a background refresh.">
          <Select
            label="Every"
            value={String(draft.refreshHours)}
            options={REFRESH_OPTIONS}
            onChange={(v) => setDraft({ ...draft, refreshHours: Number(v) })}
          />
        </FieldRow>
      </SettingsGroup>
      <div className="flex max-w-[760px] items-center justify-end gap-3">
        {save.isSuccess && !dirty && <span className="text-sm text-gold">Saved</span>}
        {save.error && (
          <span role="alert" className="text-sm text-ink-2">
            {save.error instanceof IpcCallError ? `${save.error.kind}: ${save.error.message}` : String(save.error)}
          </span>
        )}
        <Button onClick={() => void queryClient.invalidateQueries({ queryKey: queryKeys.settings })}>Reload from database</Button>
        <Button type="submit" variant="primary" disabled={!dirty || save.isPending}>
          {save.isPending ? "Saving…" : "Save"}
        </Button>
      </div>
    </form>
  );
}

function PreviewSettings() {
  const { previewEnabled, setPreview } = useLibrary();
  return (
    <SettingsGroup
      title="Interface preview"
      description="Development builds only. Fills the library with fictional sample channels, movies and series so layouts can be reviewed at realistic density."
    >
      <FieldRow
        label="Show preview data"
        description="Generated in memory, never saved, never shown in release builds. Every screen that shows it is marked Preview."
      >
        <Switch label="Show preview data" checked={previewEnabled} onChange={(v) => void setPreview(v)} />
      </FieldRow>
    </SettingsGroup>
  );
}
