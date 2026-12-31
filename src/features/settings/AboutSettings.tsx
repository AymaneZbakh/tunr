// Settings › About: the version, and the open-source software TUNR is made
// with, under which licence. The LGPL notice for mpv and FFmpeg (the video
// engine, in libmpv-2.dll) is required to be shown and kept with the app.
import { useQuery, useMutation } from "@tanstack/react-query";
import { getVersion } from "@tauri-apps/api/app";

import { openSourcePage } from "@/features/discover/metadata";
import { UpdateSettings } from "@/features/update/UpdateSettings";
import { call, IpcCallError, isTauri } from "@/lib/ipc";
import { Button } from "@/ui/Button";
import { FieldRow } from "@/ui/primitives";
import { SettingsGroup } from "./SettingsPage";

/** The video engine's libraries and where their licence and source live. */
const ENGINE: { name: string; licence: string; page: string }[] = [
  { name: "mpv 0.42", licence: "LGPL 2.1 or later", page: "https://mpv.io/" },
  { name: "FFmpeg 9.1", licence: "LGPL 2.1 or later", page: "https://ffmpeg.org/legal.html" },
];

/** The other open-source parts, briefly; the full list ships in the licences folder. */
const OTHERS: [string, string][] = [
  ["libplacebo, FriBidi, libiconv", "LGPL 2.1 or later"],
  ["libass, dav1d, FreeType, HarfBuzz, lcms2, libjpeg-turbo, zlib, uchardet", "ISC, BSD, FTL, MIT, zlib, MPL"],
  ["shaderc, SPIRV-Cross, Vulkan loader", "Apache 2.0"],
  ["GCC runtime, winpthreads", "GPL 3 with runtime exception, MIT"],
  ["Tauri, React, TanStack Query, Tailwind CSS, lucide", "MIT, Apache 2.0, ISC"],
];

const errorText = (e: unknown) => (e instanceof IpcCallError ? e.message : e instanceof Error ? e.message : String(e)).replace(/^invalid input: /, "");

export function AboutSettings() {
  const version = useQuery({ queryKey: ["app", "version"], queryFn: getVersion, enabled: isTauri(), staleTime: Infinity });
  const open = useMutation({ mutationFn: () => call("about_open_licenses") });
  return (
    <div className="flex flex-col gap-8">
      <SettingsGroup title="TUNR">
        <FieldRow label="Version" description="Your IPTV player for the playlists and accounts you already have.">
          <span className="text-sm text-ink-2 tabular-nums">{version.data ?? "—"}</span>
        </FieldRow>
        <UpdateSettings />
      </SettingsGroup>

      <SettingsGroup
        title="Open-source software"
        description="TUNR’s video engine is mpv and FFmpeg, used under the GNU Lesser General Public License 2.1. They are in libmpv-2.dll in TUNR’s folder, which you may replace with your own build. Where to get their source code, the one change made to FFmpeg and the exact build recipe are in TUNR’s licences folder; the complete source is also available from us on request."
      >
        {ENGINE.map((e) => (
          <FieldRow key={e.name} label={e.name} description={e.licence}>
            <Button variant="ghost" size="sm" onClick={() => openSourcePage(e.page)}>
              Website
            </Button>
          </FieldRow>
        ))}
        {OTHERS.map(([name, licence]) => (
          <FieldRow key={name} label={name} description={licence}>
            <span />
          </FieldRow>
        ))}
        <FieldRow label="Licences and notices" description="The full texts, the complete list and how the video engine was built.">
          <div className="flex flex-col items-end gap-1">
            <Button variant="secondary" size="sm" disabled={!isTauri() || open.isPending} onClick={() => open.mutate()}>
              Open licences folder
            </Button>
            <button type="button" className="focus-ring rounded-xs text-2xs text-ink-4 hover:text-gold hover:underline" onClick={() => openSourcePage("https://www.gnu.org/licenses/old-licenses/lgpl-2.1.html")}>
              GNU LGPL 2.1
            </button>
          </div>
        </FieldRow>
        {open.isError && (
          <p role="alert" className="pb-3 text-sm text-ink-2">
            {errorText(open.error)}
          </p>
        )}
      </SettingsGroup>

      <SettingsGroup title="Data">
        <FieldRow label="TVmaze" description="Series data and images from TVmaze, CC BY-SA 4.0.">
          <span />
        </FieldRow>
        <FieldRow label="Wikidata" description="Identification data from Wikidata, CC0.">
          <span />
        </FieldRow>
        <FieldRow label="TMDB" description="With your own key: this product uses the TMDB API but is not endorsed or certified by TMDB.">
          <span />
        </FieldRow>
      </SettingsGroup>
    </div>
  );
}
