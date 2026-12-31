import type { ReactNode } from "react";
import {
  CircleDot,
  Clapperboard,
  Download,
  Film,
  HardDrive,
  Heart,
  History,
  House,
  LayoutGrid,
  PanelLeftClose,
  PanelLeftOpen,
  Settings,
  Tv,
} from "lucide-react";

import { isImporting, useActiveLibrary, useImportProgress } from "@/features/library/catalog";
import { ImportProgressBar } from "@/features/sources/ImportProgressBar";
import { cn } from "@/ui/cn";
import { HoverSlide } from "@/ui/HoverSlide";
import { Tooltip } from "@/ui/Tooltip";
import { useLinger } from "@/ui/useLinger";
import { useBrowse } from "./browseStore";
import { IconButton } from "@/ui/Button";
import { CATEGORY_VIEWS, CategorySection, type CategoryView } from "./CategoryPanel";
import { Logo } from "./Logo";
import { useNav, type View } from "./navStore";
import { PlaylistSwitcher } from "./PlaylistSwitcher";

interface NavEntry {
  view: View;
  label: string;
  icon: ReactNode;
}

/** Glass pane that springs onto the hovered item (the menu's "focus window"). */
function NavHover() {
  return <HoverSlide selector="[data-slide]" className="focus-window" />;
}

/** Selection pane with the gold marker; it glides to the newly selected section. */
function NavSelection({ view }: { view: View }) {
  return (
    <HoverSlide mode="active" activeSelector='[aria-current="page"]' activeKey={view} className="nav-selected">
      <span className="absolute top-1/2 left-0 h-4 w-[3px] -translate-y-1/2 rounded-r-full bg-gold shadow-[0_0_8px_rgb(var(--rgb-gold)/0.55)]" />
    </HoverSlide>
  );
}

export const MAIN_NAV: NavEntry[] = [
  { view: "home", label: "Home", icon: <House /> },
  { view: "live", label: "Live TV", icon: <Tv /> },
  { view: "movies", label: "Movies", icon: <Film /> },
  { view: "series", label: "Series", icon: <Clapperboard /> },
  { view: "favorites", label: "Favorites", icon: <Heart /> },
  { view: "history", label: "History", icon: <History /> },
];

/** Beside the profile in the top bar. */
export const MEDIA_NAV: NavEntry[] = [
  { view: "multiview", label: "Multi-view", icon: <LayoutGrid /> },
  { view: "recordings", label: "Recordings", icon: <CircleDot /> },
  { view: "downloads", label: "Downloads", icon: <Download /> },
];

export const VIEW_LABEL: Record<View, string> = {
  ...(Object.fromEntries([...MAIN_NAV, ...MEDIA_NAV].map((n) => [n.view, n.label])) as Record<View, string>),
  library: "On this device",
  settings: "Settings",
};

const fade = (compact: boolean) => cn("transition-opacity duration-[var(--duration-slow)]", compact && "opacity-0");
const PANEL = "duration-[var(--duration-panel)] ease-[var(--ease-out)]";

function NavItem({
  entry,
  active,
  compact,
  meta,
  onSelect,
}: {
  entry: Pick<NavEntry, "label" | "icon">;
  active: boolean;
  compact: boolean;
  meta?: string | number | undefined;
  onSelect: () => void;
}) {
  // The same elements in both layouts: the icon stays where it is and the
  // label fades while the menu's edge slides over it.
  const button = (
    <button
      type="button"
      onClick={onSelect}
      aria-current={active ? "page" : undefined}
      aria-label={compact ? entry.label : undefined}
      data-slide
      className={cn(
        "pressable focus-ring group relative flex h-9 w-full items-center gap-3 overflow-hidden rounded-md px-[15px] text-sm font-medium short:h-8",
        "transition-colors duration-[var(--duration-base)]",
        active ? "text-ink" : "text-ink-3 hover:text-ink",
      )}
    >
      <span
        className={cn(
          "grid shrink-0 place-items-center transition-colors duration-[var(--duration-base)] [&>svg]:size-[18px] [&>svg]:stroke-[1.75]",
          active ? "text-gold" : "text-ink-3 group-hover:text-ink",
        )}
      >
        {entry.icon}
      </span>
      <span className={cn("flex min-w-0 flex-1 items-center gap-3 overflow-hidden whitespace-nowrap", fade(compact))}>
        <span className="flex-1 text-left">{entry.label}</span>
        {meta !== undefined && <span className="text-xs text-ink-4 tabular-nums">{meta}</span>}
      </span>
    </button>
  );
  return (
    <Tooltip label={entry.label} side="right" disabled={!compact}>
      {button}
    </Tooltip>
  );
}

/** A small line of text that folds away with the menu. */
function Collapse({ compact, className, children }: { compact: boolean; className?: string; children: ReactNode }) {
  return (
    <div
      aria-hidden={compact}
      className={cn("grid transition-[grid-template-rows,opacity]", PANEL, compact ? "grid-rows-[0fr] opacity-0" : "grid-rows-[1fr]")}
    >
      <div className="min-h-0 overflow-hidden whitespace-nowrap">
        <div className={cn("text-2xs text-ink-4", className)}>{children}</div>
      </div>
    </div>
  );
}

export function Sidebar({ compact }: { compact: boolean }) {
  const { view, setView } = useNav();
  const setNavCollapsed = useBrowse((s) => s.setNavCollapsed);
  const { mode, totals, playlist } = useActiveLibrary();
  const importing = useImportProgress((s) => (playlist ? isImporting(s.byPlaylist[playlist.id]) : false));
  const counts: Partial<Record<View, number>> =
    mode === "empty" || !totals ? {} : { live: totals.channels, movies: totals.movies, series: totals.series };
  // Below Browse; as icons only, the menu has no room and they get a column of their own.
  // They fade out here while that column slides out.
  const categories = useLinger<CategoryView>(!compact && mode !== "empty" && CATEGORY_VIEWS.has(view) ? (view as CategoryView) : null, 200);
  const sourceStatus =
    mode === "preview" ? "Preview data" : mode === "db" ? (importing ? "Importing…" : (playlist?.name ?? "Source connected")) : "No sources yet";

  return (
    <aside
      aria-label="Primary"
      className={cn(
        "glass flex min-h-0 shrink-0 flex-col rounded-2xl px-3 py-4 transition-[width] short:py-3",
        PANEL,
        compact ? "w-sidebar-compact" : "w-sidebar",
      )}
    >
      <div className={cn("relative mb-6 shrink-0 overflow-hidden transition-[height] short:mb-4", PANEL, compact ? "h-[70px]" : "h-8")}>
        <div className="absolute top-1 left-[17px]">
          <Logo compact={compact} />
        </div>
        <IconButton
          size="sm"
          label={compact ? "Expand menu (Ctrl+B)" : "Collapse menu (Ctrl+B)"}
          onClick={() => setNavCollapsed(!compact)}
          // Slides from the menu's edge to below the mark (no `pressable` transition of its own).
          className={cn(
            "!absolute text-ink-3 !transition-[left,top,color,background-color] !duration-[var(--duration-panel)] !ease-[var(--ease-out)]",
            compact ? "top-[42px] left-[9px]" : "top-0.5 left-[calc(100%-28px)]",
          )}
        >
          <PanelLeftClose size={17} strokeWidth={1.75} className={cn("col-start-1 row-start-1", fade(compact))} />
          <PanelLeftOpen size={17} strokeWidth={1.75} className={cn("col-start-1 row-start-1", fade(!compact))} />
        </IconButton>
      </div>

      <div className="-mt-2 mb-5 short:mb-3">
        <PlaylistSwitcher compact={compact} />
      </div>

      <nav aria-label="Library" className="relative flex flex-col gap-0.5">
        <NavSelection view={view} />
        <NavHover />
        <Collapse compact={compact} className="px-[15px] pb-1.5 font-semibold">
          Browse
        </Collapse>
        {MAIN_NAV.map((entry) => (
          <NavItem
            key={entry.view}
            entry={entry}
            compact={compact}
            active={view === entry.view}
            meta={counts[entry.view]}
            onSelect={() => setView(entry.view)}
          />
        ))}
      </nav>

      {categories.shown ? <CategorySection view={categories.shown} leaving={!categories.open} /> : <div className="mt-auto" />}
      <ImportProgressBar compact={compact} />
      <div className="relative flex flex-col gap-0.5 border-t border-line pt-3">
        <NavSelection view={view} />
        <NavHover />
        <NavItem
          entry={{ label: "On this device", icon: <HardDrive /> }}
          compact={compact}
          active={view === "library"}
          onSelect={() => setView("library")}
        />
        <Collapse compact={compact} className="flex items-center gap-2 pb-1 pl-[45px] short:hidden">
          <span className={cn("size-1.5 shrink-0 rounded-full", mode === "empty" ? "bg-ink-4" : "bg-gold")} />
          <span className="truncate">{sourceStatus}</span>
        </Collapse>
        <NavItem
          entry={{ label: "Settings", icon: <Settings /> }}
          compact={compact}
          active={view === "settings"}
          onSelect={() => setView("settings")}
        />
      </div>
    </aside>
  );
}
