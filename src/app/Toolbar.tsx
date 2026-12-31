import { useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { Activity, ArrowDownToLine, Bell, BellOff, FlaskConical, Info, Settings, UserRound } from "lucide-react";

import { useLibrary, PREVIEW_AVAILABLE } from "@/features/library/libraryStore";
import { useUpdate } from "@/features/update/update";
import { call } from "@/lib/ipc";
import { queryKeys } from "@/lib/queryClient";
import { Button, IconButton } from "@/ui/Button";
import { cn } from "@/ui/cn";
import { Dialog } from "@/ui/Dialog";
import { MenuButton, MenuItem, MenuLabel, MenuSeparator, Popover } from "@/ui/Popover";
import { Badge } from "@/ui/primitives";
import { Tooltip } from "@/ui/Tooltip";
import { GlobalSearch } from "./GlobalSearch";
import { LogoMark } from "./Logo";
import { useNav } from "./navStore";
import { MEDIA_NAV, VIEW_LABEL } from "./Sidebar";
import { WindowControls } from "./WindowControls";

function Notifications() {
  const [anchor, setAnchor] = useState<HTMLButtonElement | null>(null);
  const [open, setOpen] = useState(false);
  return (
    <>
      <IconButton ref={setAnchor} label="Notifications" active={open} onClick={() => setOpen((o) => !o)} aria-expanded={open}>
        <Bell size={17} strokeWidth={1.75} />
      </IconButton>
      <Popover anchor={anchor} open={open} onClose={() => setOpen(false)} placement="bottom-end" width={300} role="dialog" label="Notifications">
        <div className="px-2.5 pt-1.5 pb-2 text-sm font-semibold">Notifications</div>
        <div className="flex flex-col items-center gap-2 px-4 pt-3 pb-5 text-center">
          <BellOff size={20} className="text-ink-4" />
          <p className="text-sm text-ink-2">You’re all caught up</p>
          <p className="text-xs text-ink-4">Import results, recordings and downloads will be reported here.</p>
        </div>
      </Popover>
    </>
  );
}

/** A newer TUNR is out: leads to where it is installed. Nothing to show, nothing shown. */
function UpdateButton() {
  const update = useUpdate();
  const openSettings = useNav((s) => s.openSettings);
  const busy = update.phase === "downloading" || update.phase === "installing";
  if (update.phase !== "available" && !busy) return null;
  return (
    <Button size="sm" variant="primary" icon={<ArrowDownToLine size={14} />} onClick={() => openSettings("about")}>
      {busy ? "Updating…" : "Update"}
    </Button>
  );
}

function ProfileMenu({ onAbout }: { onAbout: () => void }) {
  const openSettings = useNav((s) => s.openSettings);
  return (
    <MenuButton
      placement="bottom-end"
      width={232}
      label="Profile"
      trigger={(props) => (
        <button
          {...props}
          type="button"
          aria-label="Profile menu"
          className={cn(
            "pressable focus-ring grid size-8 place-items-center rounded-full border text-ink-2",
            props["aria-expanded"] ? "border-gold-line text-gold" : "border-line-2 hover:border-[rgb(var(--rgb-ink)/0.22)] hover:text-ink",
            "bg-[linear-gradient(160deg,var(--color-surface-3),var(--color-bg-2))]",
          )}
        >
          <UserRound size={16} strokeWidth={1.75} />
        </button>
      )}
    >
      {(close) => (
        <>
          <div className="flex items-center gap-3 px-2.5 pt-1.5 pb-2.5">
            <span className="grid size-8 place-items-center rounded-full border border-line-2 bg-surface text-ink-2">
              <UserRound size={16} />
            </span>
            <div className="min-w-0">
              <div className="text-sm font-semibold">Local profile</div>
              <div className="text-xs text-ink-4">Stored on this device</div>
            </div>
          </div>
          <MenuSeparator />
          <MenuItem icon={<Settings />} hint="Ctrl ," onSelect={() => { openSettings("general"); close(); }}>
            Settings
          </MenuItem>
          <MenuItem icon={<Activity />} onSelect={() => { openSettings("diagnostics"); close(); }}>
            Diagnostics
          </MenuItem>
          {PREVIEW_AVAILABLE && (
            <MenuItem icon={<FlaskConical />} onSelect={() => { openSettings("preview"); close(); }}>
              Interface preview
            </MenuItem>
          )}
          <MenuSeparator />
          <MenuLabel>TUNR</MenuLabel>
          <MenuItem icon={<Info />} onSelect={() => { onAbout(); close(); }}>
            About TUNR
          </MenuItem>
        </>
      )}
    </MenuButton>
  );
}

function AboutDialog({ open, onClose }: { open: boolean; onClose: () => void }) {
  const diagnostics = useQuery({ queryKey: queryKeys.diagnostics, queryFn: () => call("diagnostics_get"), enabled: open });
  return (
    <Dialog
      open={open}
      onClose={onClose}
      title="About TUNR"
      size="sm"
      footer={
        <Button variant="primary" onClick={onClose}>
          Done
        </Button>
      }
    >
      <div className="flex items-center gap-4 py-2">
        <LogoMark size={52} />
        <div>
          <div className="text-base font-semibold">TUNR</div>
          <div className="text-sm text-ink-3">Version {diagnostics.data?.appVersion ?? "…"}</div>
        </div>
      </div>
      <p className="mt-3 text-sm text-ink-2">
        An IPTV player for playlists and providers you are authorised to use. TUNR does not include any channels,
        subscriptions or media.
      </p>
      {diagnostics.data && (
        <p className="mt-3 text-xs text-ink-4">
          Playback engine: {diagnostics.data.playback.available ? `libmpv (API ${diagnostics.data.playback.clientApi ?? "?"})` : "unavailable"}
        </p>
      )}
    </Dialog>
  );
}

export function Toolbar() {
  const view = useNav((s) => s.view);
  const setView = useNav((s) => s.setView);
  const openSettings = useNav((s) => s.openSettings);
  const preview = useLibrary((s) => s.library.origin === "preview");
  const [about, setAbout] = useState(false);

  return (
    // The bar doubles as the window's title bar: drag its empty parts to move
    // the window, double-click them to maximize.
    <header data-tauri-drag-region className="glass glass-bar absolute inset-x-0 top-0 z-30 flex h-toolbar items-center gap-4 rounded-xl max-[1000px]:gap-2 pr-2.5 pl-4">
      <div data-tauri-drag-region className="flex min-w-[64px] flex-1 items-center gap-2.5">
        <h1 data-tauri-drag-region className="truncate text-base font-semibold">{VIEW_LABEL[view]}</h1>
        {preview && (
          <Tooltip label="Development preview data — not imported media">
            <button type="button" onClick={() => openSettings("preview")} className="focus-ring rounded-[5px]">
              <Badge tone="gold">Preview</Badge>
            </button>
          </Tooltip>
        )}
      </div>
      <div data-tauri-drag-region className="flex min-w-0 flex-[2] justify-center">
        <GlobalSearch />
      </div>
      <div data-tauri-drag-region className="flex flex-1 shrink-0 items-center justify-end gap-1.5">
        <UpdateButton />
        <Notifications />
        <div className="mx-1 h-5 w-px bg-line" />
        <nav aria-label="Media" className="flex items-center gap-0.5">
          {MEDIA_NAV.map((m) => (
            <IconButton
              key={m.view}
              label={m.label}
              active={view === m.view}
              aria-current={view === m.view ? "page" : undefined}
              className="[&>svg]:size-[17px] [&>svg]:stroke-[1.75]"
              onClick={() => setView(m.view)}
            >
              {m.icon}
            </IconButton>
          ))}
        </nav>
        <ProfileMenu onAbout={() => setAbout(true)} />
        <div className="mx-1 h-5 w-px bg-line" />
        <WindowControls />
      </div>
      <AboutDialog open={about} onClose={() => setAbout(false)} />
    </header>
  );
}
