# TUNR

Windows-first IPTV desktop player for your own sources: M3U playlists (address or file), Xtream Codes accounts and
Stalker portals, with a TV guide, library, search, catch-up, recordings, downloads and multi-view.
TUNR ships no subscriptions or media.

## Stack

| Layer        | Choice                                                                      |
| ------------ | --------------------------------------------------------------------------- |
| Shell        | Tauri 2 (Rust), WebView2                                                    |
| UI           | React 19, TypeScript (strict), Vite, Tailwind 4                             |
| State / data | Zustand, TanStack Query, TanStack Virtual for large lists                   |
| Database     | SQLite via `rusqlite` (bundled, WAL, FTS5), versioned and frozen migrations |
| Network      | `reqwest` with rustls; one shared client (`net.rs`)                         |
| Playback     | libmpv 2.x loaded at runtime, rendering natively (gpu-next / D3D11)         |
| IPC types    | Rust → TypeScript via `ts-rs` (`src/bindings`, generated)                   |

## Layout

```
src/                           React frontend
  app/                         shell, sidebar, toolbar, navigation store
  features/                    one folder per area: home, live, movies, series, discover, library,
                               favorites, history, media (recordings, downloads, multi-view),
                               player, sources, onboarding, settings, status
  ui/                          design-system components (see below)
  lib/ipc.ts                   typed command map + IpcCallError
  bindings/                    GENERATED from Rust (npm run bindings)
src-tauri/
  migrations/                  NNNN_name.sql, embedded at compile time; each one's hash is frozen in db.rs
  examples/                    benchmarks and playback checks (see Tools)
  src/lib.rs                   startup sequence, protocols, command registration
  src/commands.rs              core IPC commands (playback, settings, diagnostics)
  src/data_commands.rs         catalog, connections, user data, jobs, guide commands
  src/personal_commands.rs     Home, search, favourites, folders, storage, backups, parental lock
  src/media_commands.rs        recordings, downloads, catch-up, multi-view
  src/catalog/                 the only code that reads or writes catalog tables
  src/sources/                 M3U / Xtream / Stalker / XMLTV → catalog (streaming import pipeline)
    import/                    import job: tracker, writer, one file per source type
  src/playback/                engine trait, libmpv engine, request resolution, recovery,
                               overlay window, native surface (native.rs: one API per platform)
  src/media/                   recordings, downloads, catch-up, multi-view, connection broker
  src/metadata/                external metadata matches and user overrides
```

## Backend services

Each service owns its tables; IPC commands are thin typed wrappers, and React only calls those commands.

| Module           | Owns                                                                                                                                    |
| ---------------- | --------------------------------------------------------------------------------------------------------------------------------------- |
| `connections.rs` | provider connections, playlists, default/enabled rules; secrets → OS vault only (`secrets.rs`)                                          |
| `catalog/`       | categories, channels/movies/series/seasons/episodes and their variants; generation-based imports, keyset pagination, FTS5 search, guide |
| `sources/`       | reading sources: streaming download → parser → batched writer; unchanged refreshes are skipped by content fingerprint                   |
| `userdata.rs`    | favourites, folders, watch progress, playback history                                                                                   |
| `metadata/`      | metadata matches and user overrides (overrides win in listings)                                                                         |
| `media/`         | downloads and recordings with explicit state machines; connection limits per source (`broker.rs`)                                       |
| `parental.rs`    | PIN lock that hides locked categories everywhere, including search                                                                      |
| `backup.rs`      | consistent copies of the library database; restore is checked, staged and applied at the next start                                     |
| `images.rs`      | artwork cache served through the `img` protocol (the CSP allows no remote images)                                                       |
| `jobs.rs`        | persisted job queue: scheduling, recurring jobs, concurrency limit, cancellation                                                        |
| `cache.rs`       | namespaced key/value cache with expiry                                                                                                  |
| `db.rs`          | migrations (backup before upgrade, FK check per migration, frozen hashes), integrity check, search rebuild                              |
| `logging.rs`     | daily log file; credentials, tokens and authenticated URLs are redacted                                                                 |
| `ids.rs`         | typed row ids, UUID ids, normalized identity keys, quality detection                                                                    |

**Identity model.** Normalized rows (`channels`, `movies`, `series`, `seasons`, `episodes`) are
TUNR's own identities, deduplicated across providers by `identity_key` ("FR: TF1 HD" and "TF1 4K"
are one channel). `*_variants` / `series_sources` rows keep each provider's original `source_id`,
raw record and a playback locator. Favourites, progress, history and overrides attach to the
normalized identity, so refreshes never erase personal data.

**Imports.** A first import is progressive (each committed batch is visible). A refresh is staged
in a new generation and published atomically, section by section; a failed section keeps its
previous content.

## Design system

- **Palette (exact):** `#0B0C10` background · `#1C1E24` surfaces · `#EDEAE3` text · `#C9A56A` accent.
  Every other colour in `src/index.css` is a mix of these four or a transparency of them.
- **Tokens:** `@theme` in `src/index.css`: colours, Manrope type scale, radii, shadows, motion, component sizes.
- **Materials:** `glass` (+ `glass-bar`, `glass-menu`, `glass-dialog`) for floating surfaces only:
  sidebar, toolbar, menus, dialogs, tooltips, tabs, player controls. `panel` (opaque) for lists and reading areas.
- **Components:** `src/ui/`: Button, IconButton, Tooltip, Popover, MenuButton/MenuItem, ContextMenu, Select,
  Dialog, SegmentedTabs (primary tabs), ChipBar/FilterChip (secondary filters), SearchField, Kbd,
  PageHeader/Section/Rail, EmptyState, Badge, ProgressBar, Switch, FieldRow, Card, LiveDot,
  PosterArt/PosterCard/ContinueCard/ChannelLogo, PosterGrid (virtualized).
- **Interface preview (dev only):** Settings › Interface preview fills the library with fictional sample
  content so layouts can be reviewed at density. It is never saved, is marked "Preview" wherever it shows,
  and is excluded from production builds.

## Setup

Prerequisites: Node 20+, Rust (MSVC toolchain), VS 2022 Build Tools (C++), WebView2, 7-Zip.

```powershell
npm install
npm run build:libmpv      # builds the LGPL libmpv-2.dll (MSYS2) into src-tauri/vendor/mpv (not committed); see scripts/libmpv-lgpl/
npm run tauri dev
```

In debug builds, `TUNR_DATA_DIR` points the app at another data folder (for example an empty one for
testing); release builds always use the normal app data folder.

**Wikidata contact:** Wikimedia requires automated clients to name a contact in their User-Agent.
TUNR sends the app's support page, set when building (never a personal address):
`$env:TUNR_CONTACT_URL = "https://…"` before `npx tauri build`. Without it, Wikidata lookups are off
and only TVmaze is used.

**Long paths:** if the checkout path is very long, MSVC's linker fails with
`LNK1104` (MAX_PATH). Point Cargo at a short target dir:
`$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\tunr-target"`.

## Checks and tests

```powershell
npm run check        # tsc, Vitest, clippy -D warnings, Rust tests (release); run before every commit
npm run test:app     # the running app: where the picture really is on screen (about five minutes)
npm run bindings     # regenerate src/bindings after changing an exported Rust type
```

**Run `npm run test:app` after changing anything about the player, adding a source, Home, Movies, Series, Favorites or History.** The picture is a Windows window that
Vitest cannot see. It builds a test copy with a temporary library and its own logins (`TUNR_VAULT=memory`,
debug builds only), plays a generated clip, and checks the picture against real window positions: docked, full
screen, fill, pop-out, corner player, multi-view, resizing and reloading. It also goes through the first run and
Home with a made-up provider (`app-tests/provider.mjs`): wrong details, one source, several, none left. Leave its window alone while it runs. What a
failed check saw is saved in `app-tests/results/`. `-- --no-build` skips the build; `-- --only multi` (or `first`, `home`, `titles`, `large`, `player`, `glass`) runs one part; `-- --rounds 30` repeats
the switch between Live TV and the corner player, to catch a fault that shows up rarely.

Formatting: Prettier with `.prettierrc.json` (print width 150).

Tests never contact a real provider: sources, streams and guides are served by a local test
server (`src-tauri/src/testkit.rs`). Six tests are `#[ignore]`d and run by hand:

```powershell
cargo test --manifest-path src-tauri/Cargo.toml --release --lib -- --ignored --nocapture
```

They use the Windows credential store, contact public TLS test hosts (badssl.com), run the large
imports, and one needs a copy of a database.

## Tools

`src-tauri/examples/` (run with `cargo run --release --example <name>` from `src-tauri`):

| Example           | Purpose                                                                                       |
| ----------------- | --------------------------------------------------------------------------------------------- |
| `bench_import`    | import / query benchmark on synthetic data, e.g. `-- m3u-file 1000000`                        |
| `bench_target`    | combined library and guide import at the target dataset size                                  |
| `mpv_smoke`       | libmpv smoke test: test pattern into a native window, resize, hardware decode, screenshots    |
| `player_check`    | drives the app's real playback engine through opening, transport, tracks and picture settings |
| `playback_matrix` | playback compatibility matrix across formats and protocols                                    |
| `backdrop_probe`  | checks that the blurred dock backdrop sees the video                                          |

## Playback architecture

- libmpv renders into a Win32 child window of the Tauri window (`wid`), positioned by the frontend
  (`player_set_bounds`, physical pixels); when the player fills the window, the backend follows the
  window size itself.
- **Overlays:** a transparent WebView2 does _not_ reveal a native child window beneath it, so the
  video surface sits above the main WebView, and the player controls are drawn in a separate
  transparent, owned window (`player-overlay`) that the backend keeps aligned over the video.
- Everything above `PlaybackEngine` is engine-agnostic, and the native window pieces sit behind
  `playback/native.rs`; other platforms currently get a stand-in that reports playback as unavailable.
- Streams, recordings, downloads and multi-view tiles each count against their source's connection limit
  (`media/broker.rs`): a full source refuses a new one (downloads give way) instead of exceeding it.
