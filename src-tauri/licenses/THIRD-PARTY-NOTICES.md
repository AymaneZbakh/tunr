# Third-party software in TUNR

## mpv and FFmpeg (GNU LGPL 2.1 or later)

TUNR plays video with **mpv** (https://mpv.io) and **FFmpeg** (https://ffmpeg.org), used
under the GNU Lesser General Public License, version 2.1 or later (LGPL-2.1.txt in this
folder). They are built into `libmpv-2.dll`, in TUNR's installation folder, as a separate
library: you may replace it with your own build of libmpv (client API 2.x).

- mpv v0.42.0 — source: https://github.com/mpv-player/mpv/tree/v0.42.0
- FFmpeg n9.1 — source: https://github.com/FFmpeg/FFmpeg/tree/n9.1, with one change:
  `ffmpeg-http-unknown-length-eof.patch` (in this folder; a backport from FFmpeg's own
  development version)
- How the library was built, exactly: `libmpv-build.md` (in this folder)

Neither is built with GPL components (mpv `-Dgpl=false`; FFmpeg without `--enable-gpl`).
The complete corresponding source, as built, is also available from the TUNR developer
on request, for at least three years from the date you received TUNR.

## Libraries built into libmpv-2.dll or shipped beside it

| Component | Licence |
|---|---|
| libplacebo | LGPL-2.1-or-later |
| FriBidi | LGPL-2.1-or-later |
| libiconv | LGPL-2.1-or-later |
| libass | ISC |
| dav1d | BSD-2-Clause |
| FreeType | FreeType License (FTL) |
| HarfBuzz | MIT |
| libunibreak | zlib |
| Little CMS (lcms2) | MIT |
| libjpeg-turbo | IJG and BSD-3-Clause |
| zlib | zlib |
| uchardet | MPL-1.1 |
| shaderc, SPIRV-Cross, glslang, SPIRV-Tools, Vulkan loader | Apache-2.0 (glslang: BSD-3-Clause and others) |
| GCC runtime (libgcc, libstdc++) | GPL-3.0 with the GCC Runtime Library Exception |
| winpthreads | MIT and ZPL-2.1 |

## Application

TUNR is built with Tauri (MIT or Apache-2.0), React (MIT), TanStack Query (MIT),
Tailwind CSS (MIT), lucide icons (ISC), rusqlite / SQLite (MIT / public domain),
reqwest (MIT or Apache-2.0), tokio (MIT) and other open-source Rust and JavaScript
libraries under MIT, Apache-2.0, BSD or ISC licences.

## Data

- Series data and images from TVmaze, CC BY-SA 4.0 (https://www.tvmaze.com).
- Identification data from Wikidata, CC0.
- With the user's own key: this product uses the TMDB API but is not endorsed or certified
  by TMDB (https://www.themoviedb.org).
