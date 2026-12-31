// First screen when no playlist is connected: what TUNR is, and the form to
// connect one. The rest of the app unlocks as soon as a playlist is added.
import { useState, type ReactNode } from "react";
import { CircleDot, Film, FlaskConical, LoaderCircle, Lock, Plus, PlugZap, Settings, Tv } from "lucide-react";

import { Logo } from "@/app/Logo";
import { useNav } from "@/app/navStore";
import { WindowControls } from "@/app/WindowControls";
import { PREVIEW_AVAILABLE } from "@/features/library/libraryStore";
import { SourceFields, useSourceForm } from "@/features/sources/SourceDialog";
import { isTauri } from "@/lib/ipc";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { SegmentedTabs } from "@/ui/Tabs";

type Tab = "xtream" | "m3u" | "stalker";

const TABS: { value: Tab; label: string }[] = [
  { value: "xtream", label: "Xtream Codes" },
  { value: "m3u", label: "M3U playlist" },
  { value: "stalker", label: "Stalker portal" },
];

export function WelcomePage() {
  const openSettings = useNav((s) => s.openSettings);
  return (
    <div className="relative flex h-full flex-col overflow-hidden bg-bg">
      {/* Warm light from the top left, the brand's gold kept faint. */}
      <div
        aria-hidden
        className="pointer-events-none absolute inset-0 [background:radial-gradient(620px_520px_at_6%_18%,rgb(var(--rgb-gold)/0.13),transparent_70%),radial-gradient(900px_600px_at_100%_110%,rgb(var(--rgb-surface)/0.9),transparent_70%)]"
      />
      <header data-tauri-drag-region className="relative z-10 flex h-14 shrink-0 items-center gap-4 border-b border-line pr-2.5 pl-5">
        <div data-tauri-drag-region className="flex flex-1 items-center">
          <Logo />
        </div>
        <div data-tauri-drag-region className="flex flex-1 items-center justify-end gap-1.5">
          <IconButton label="Settings" onClick={() => openSettings("general")}>
            <Settings size={16} />
          </IconButton>
          <div className="mx-1 h-5 w-px bg-line" />
          <WindowControls />
        </div>
      </header>

      <main className="relative z-10 grid min-h-0 flex-1 grid-cols-[minmax(0,1fr)_minmax(0,1fr)] items-center gap-10 overflow-y-auto px-[clamp(1.5rem,5vw,5rem)] py-10 max-[1000px]:grid-cols-1">
        <Pitch />
        <div className="flex justify-center max-[1000px]:justify-start">
          <ConnectCard />
        </div>
      </main>
    </div>
  );
}

function Pitch() {
  return (
    <section aria-labelledby="welcome-title" className="max-w-[440px]">
      <h1 id="welcome-title" className="text-[34px] leading-tight font-bold tracking-tight text-ink">
        Let’s get you watching
      </h1>
      <p className="mt-3 text-sm leading-relaxed text-ink-2">
        TUNR is a player — it doesn’t include any channels. Connect the playlist from your IPTV provider and your Live TV, Movies and Series appear
        here.
      </p>
      <ul className="mt-8 flex flex-col gap-5">
        <Feature icon={<Tv />} title="Live TV">
          Every channel in your subscription, with a full programme guide.
        </Feature>
        <Feature icon={<Film />} title="Movies & Series">
          Organised like a streaming app, with posters, details and resume.
        </Feature>
        <Feature icon={<CircleDot />} title="Recordings & favourites">
          Record programmes, build favourite lists, watch several channels at once.
        </Feature>
      </ul>
      <p className="mt-8 flex items-center gap-2 text-xs text-ink-4">
        <Lock size={12} />
        No channels included — you bring your own subscription.
      </p>
    </section>
  );
}

function Feature({ icon, title, children }: { icon: ReactNode; title: string; children: ReactNode }) {
  return (
    <li className="flex items-start gap-3.5">
      <span className="grid size-9 shrink-0 place-items-center rounded-lg border border-gold-line bg-gold-soft text-gold [&>svg]:size-[17px] [&>svg]:stroke-[1.75]">
        {icon}
      </span>
      <div>
        <div className="text-sm font-semibold text-ink">{title}</div>
        <div className="mt-0.5 text-xs leading-relaxed text-ink-3">{children}</div>
      </div>
    </li>
  );
}

function ConnectCard() {
  const form = useSourceForm(null, () => undefined, "xtream");
  const { f, setMode, problem, test, save, submit } = form;
  const tab: Tab = f.mode === "xtream" || f.mode === "stalker" ? f.mode : "m3u";
  const [explain, setExplain] = useState(false);
  const openSettings = useNav((s) => s.openSettings);

  return (
    <section aria-labelledby="connect-title" className="glass w-full max-w-[460px] rounded-2xl p-6 [--glass-alpha:0.72]">
      <h2 id="connect-title" className="text-lg font-semibold text-ink">
        Connect your playlist
      </h2>
      <p className="mt-0.5 text-xs text-ink-3">Takes about a minute. Use only playlists and accounts you are authorised to use.</p>

      <div role="tablist" aria-label="Playlist type" className="mt-5 flex gap-5 border-b border-line">
        {TABS.map((t) => {
          const on = tab === t.value;
          return (
            <button
              key={t.value}
              type="button"
              role="tab"
              aria-selected={on}
              onClick={() => setMode(t.value === "m3u" ? "url" : t.value)}
              className={cn(
                "focus-ring relative -mb-px h-9 rounded-sm text-sm font-medium transition-colors",
                on ? "text-ink" : "text-ink-3 hover:text-ink-2",
              )}
            >
              {t.label}
              {on && <span className="absolute inset-x-0 bottom-0 h-0.5 rounded-full bg-gold" />}
            </button>
          );
        })}
      </div>

      <div className="mt-4">
        <SourceFields
          form={form}
          nameHint="Optional. Shown in your playlists."
          tabs={
            tab === "m3u" ? (
              <SegmentedTabs
                size="sm"
                label="Playlist location"
                value={f.mode === "file" ? "file" : "url"}
                onChange={(m) => setMode(m)}
                items={[
                  { value: "url", label: "Link" },
                  { value: "file", label: "File on this computer" },
                ]}
              />
            ) : null
          }
        />
      </div>

      <div className="mt-5 flex items-center gap-2">
        <Button
          variant="primary"
          icon={save.isPending ? <LoaderCircle size={14} className="animate-spin" /> : <Plus size={15} />}
          disabled={!!problem || save.isPending || !isTauri()}
          onClick={submit}
        >
          Add playlist
        </Button>
        <Button
          icon={test.isPending ? <LoaderCircle size={14} className="animate-spin" /> : <PlugZap size={14} />}
          disabled={!!problem || test.isPending || !isTauri()}
          onClick={() => test.mutate()}
        >
          Test connection
        </Button>
      </div>

      <div className="mt-5 flex flex-wrap items-center justify-center gap-x-5 gap-y-1 border-t border-line pt-4 text-xs">
        <button
          type="button"
          aria-expanded={explain}
          onClick={() => setExplain((e) => !e)}
          className="focus-ring rounded-sm text-gold hover:underline"
        >
          What’s a playlist?
        </button>
        {PREVIEW_AVAILABLE && (
          <button
            type="button"
            onClick={() => openSettings("preview")}
            className="focus-ring inline-flex items-center gap-1 rounded-sm text-ink-3 hover:text-ink"
          >
            <FlaskConical size={12} />
            Interface preview
          </button>
        )}
      </div>
      {explain && (
        <p className="mt-3 text-xs leading-relaxed text-ink-3">
          Your IPTV provider gives you an Xtream Codes login (server address, user name and password), an M3U playlist link or file, or a Stalker
          portal address with the MAC address registered for you. TUNR reads it and lists the channels, movies and series it contains. Passwords, MAC
          addresses and links with credentials are kept in Windows Credential Manager.
        </p>
      )}
    </section>
  );
}
