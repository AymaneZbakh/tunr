// Typed bridge to the Rust backend. Argument and result types come from
// `src/bindings` (generated from Rust by ts-rs: `npm run bindings`), so a
// renamed Rust field breaks the TypeScript build instead of failing at runtime.
import { invoke } from "@tauri-apps/api/core";

import type { SettingsChanges } from "@/lib/settings";
import type { UpdateView } from "@/bindings/UpdateView";
import type { CloseWarning } from "@/bindings/CloseWarning";
import type { PlaylistGroup } from "@/bindings/PlaylistGroup";
import type { FavoriteFolder } from "@/bindings/FavoriteFolder";
import type { HistoryKind } from "@/bindings/HistoryKind";
import type { HomeView } from "@/bindings/HomeView";
import type { PlayTarget } from "@/bindings/PlayTarget";
import type { SearchRequest } from "@/bindings/SearchRequest";
import type { SearchResults } from "@/bindings/SearchResults";
import type { StorageInfo } from "@/bindings/StorageInfo";
import type { BackupInfo } from "@/bindings/BackupInfo";
import type { Candidate } from "@/bindings/Candidate";
import type { CategoryLock } from "@/bindings/CategoryLock";
import type { LockableCategory } from "@/bindings/LockableCategory";
import type { ParentalStatus } from "@/bindings/ParentalStatus";
import type { UiState } from "@/bindings/UiState";
import type { WatchedPage } from "@/bindings/WatchedPage";
import type { ProgressTarget } from "@/bindings/ProgressTarget";
import type { AppSettings } from "@/bindings/AppSettings";
import type { Diagnostics } from "@/bindings/Diagnostics";
import type { ErrorKind } from "@/bindings/ErrorKind";
import type { PingRequest } from "@/bindings/PingRequest";
import type { PingResponse } from "@/bindings/PingResponse";
import type { PlayerCommand } from "@/bindings/PlayerCommand";
import type { PlayerInfo } from "@/bindings/PlayerInfo";
import type { PlayerState } from "@/bindings/PlayerState";
import type { CloseAnswer } from "@/bindings/CloseAnswer";
import type { CastCommand } from "@/bindings/CastCommand";
import type { CastDevice } from "@/bindings/CastDevice";
import type { CastState } from "@/bindings/CastState";
import type { SurfaceRect } from "@/bindings/SurfaceRect";
import type { DockRect } from "@/bindings/DockRect";
import type { CategoryRow } from "@/bindings/CategoryRow";
import type { ChannelRow } from "@/bindings/ChannelRow";
import type { ContentKind } from "@/bindings/ContentKind";
import type { FavoriteTarget } from "@/bindings/FavoriteTarget";
import type { HistoryPage } from "@/bindings/HistoryPage";
import type { IntegrityReport } from "@/bindings/IntegrityReport";
import type { JobId } from "@/bindings/JobId";
import type { JobView } from "@/bindings/JobView";
import type { MaintenanceJob } from "@/bindings/MaintenanceJob";
import type { MovieRow } from "@/bindings/MovieRow";
import type { Page } from "@/bindings/Page";
import type { PageQuery } from "@/bindings/PageQuery";
import type { PlaylistId } from "@/bindings/PlaylistId";
import type { ProgramRow } from "@/bindings/ProgramRow";
import type { Progress } from "@/bindings/Progress";
import type { ProgressInput } from "@/bindings/ProgressInput";
import type { ProviderId } from "@/bindings/ProviderId";
import type { ProviderInput } from "@/bindings/ProviderInput";
import type { ProviderView } from "@/bindings/ProviderView";
import type { SearchHit } from "@/bindings/SearchHit";
import type { SeriesDetail } from "@/bindings/SeriesDetail";
import type { SeriesId } from "@/bindings/SeriesId";
import type { SeriesRow } from "@/bindings/SeriesRow";
import type { Diagnosis } from "@/bindings/Diagnosis";
import type { EpisodeId } from "@/bindings/EpisodeId";
import type { EpisodeVariantId } from "@/bindings/EpisodeVariantId";
import type { ImportProgress } from "@/bindings/ImportProgress";
import type { MovieDetail } from "@/bindings/MovieDetail";
import type { MovieId } from "@/bindings/MovieId";
import type { PlayableRef } from "@/bindings/PlayableRef";
import type { PlayStarted } from "@/bindings/PlayStarted";
import type { SourceTest } from "@/bindings/SourceTest";
import type { GuideProgress } from "@/bindings/GuideProgress";
import type { ItemRef } from "@/bindings/ItemRef";
import type { LibraryCategory } from "@/bindings/LibraryCategory";
import type { LibraryChannel } from "@/bindings/LibraryChannel";
import type { LibraryMovie } from "@/bindings/LibraryMovie";
import type { LibraryQuery } from "@/bindings/LibraryQuery";
import type { LibrarySeries } from "@/bindings/LibrarySeries";
import type { LibraryTotals } from "@/bindings/LibraryTotals";
import type { VariantView } from "@/bindings/VariantView";
import type { ContinueItem } from "@/bindings/ContinueItem";
import type { ItemKind } from "@/bindings/ItemKind";
import type { MoviePage } from "@/bindings/MoviePage";
import type { SeriesPage } from "@/bindings/SeriesPage";
import type { UpNext } from "@/bindings/UpNext";
import type { GuideChannelView } from "@/bindings/GuideChannelView";
import type { UnmatchedChannels } from "@/bindings/UnmatchedChannels";
import type { GuideRow } from "@/bindings/GuideRow";
import type { GuideSourcePatch } from "@/bindings/GuideSourcePatch";
import type { GuideSourceView } from "@/bindings/GuideSourceView";
import type { NowNext } from "@/bindings/NowNext";
import type { ProgramDetail } from "@/bindings/ProgramDetail";
import type { Reminder } from "@/bindings/Reminder";
import type { Collection } from "@/bindings/Collection";
import type { GenrePage } from "@/bindings/GenrePage";
import type { MetaTarget } from "@/bindings/MetaTarget";
import type { SourceInfo } from "@/bindings/SourceInfo";
import type { ConnectionUsage } from "@/bindings/ConnectionUsage";
import type { DownloadView } from "@/bindings/DownloadView";
import type { MediaSettings } from "@/bindings/MediaSettings";
import type { MediaSettingsView } from "@/bindings/MediaSettingsView";
import type { RecordingRequest } from "@/bindings/RecordingRequest";
import type { RecordingView } from "@/bindings/RecordingView";
import type { ReplayStarted } from "@/bindings/ReplayStarted";
import type { SavedKind } from "@/bindings/SavedKind";
import type { SourceSaving } from "@/bindings/SourceSaving";
import type { TileRect } from "@/bindings/TileRect";
import type { TileView } from "@/bindings/TileView";

type NoArgs = Record<string, never>;

/** Mirror of the handler list in `src-tauri/src/lib.rs`. */
export interface Commands {
  app_ping: { args: { request: PingRequest }; result: PingResponse };
  settings_get: { args: NoArgs; result: AppSettings };
  settings_update: { args: { changes: SettingsChanges }; result: AppSettings };
  metadata_tmdb_configured: { args: NoArgs; result: boolean };
  about_open_licenses: { args: NoArgs; result: null };
  update_state: { args: NoArgs; result: UpdateView };
  update_check: { args: NoArgs; result: UpdateView };
  update_install: { args: { confirmed: boolean }; result: CloseWarning | null };
  pick_playlist_file: { args: NoArgs; result: string | null };
  metadata_tmdb_set_key: { args: { key: string }; result: null };
  metadata_tmdb_remove_key: { args: NoArgs; result: null };
  diagnostics_get: { args: NoArgs; result: Diagnostics };
  // Database & jobs
  db_integrity_check: { args: NoArgs; result: IntegrityReport };
  jobs_list: { args: { limit?: number }; result: JobView[] };
  job_run: { args: { job: MaintenanceJob }; result: JobId };
  job_cancel: { args: { id: JobId }; result: boolean };
  // Provider connections
  providers_list: { args: NoArgs; result: ProviderView[] };
  provider_create: { args: { input: ProviderInput }; result: ProviderView };
  provider_update: { args: { id: ProviderId; input: ProviderInput }; result: ProviderView };
  provider_remove: { args: { id: ProviderId }; result: null };
  provider_set_default: { args: { id: ProviderId }; result: null };
  provider_set_enabled: { args: { id: ProviderId; enabled: boolean }; result: null };
  // Sources (import, refresh, on-demand details)
  source_test: { args: { input: ProviderInput; existingId?: ProviderId | null }; result: SourceTest };
  source_refresh: { args: { playlistId: PlaylistId }; result: JobId };
  source_cancel: { args: { playlistId: PlaylistId }; result: boolean };
  source_progress: { args: NoArgs; result: ImportProgress[] };
  guide_refresh: { args: { playlistId: PlaylistId }; result: JobId };
  guide_cancel: { args: { playlistId: PlaylistId }; result: boolean };
  guide_progress: { args: NoArgs; result: GuideProgress[] };
  series_load_episodes: { args: { id: SeriesId }; result: number };
  movie_load_info: { args: { id: MovieId }; result: boolean };
  // Catalog
  catalog_categories: { args: { playlistId: PlaylistId; kind: ContentKind }; result: CategoryRow[] };
  catalog_channels: { args: { query: PageQuery; favoritesOnly?: boolean }; result: Page<ChannelRow> };
  catalog_movies: { args: { query: PageQuery; favoritesOnly?: boolean }; result: Page<MovieRow> };
  catalog_series: { args: { query: PageQuery; favoritesOnly?: boolean }; result: Page<SeriesRow> };
  catalog_series_detail: { args: { id: SeriesId }; result: SeriesDetail };
  catalog_movie_detail: { args: { playlistId: PlaylistId; id: MovieId }; result: MovieDetail };
  catalog_episode_variant: { args: { playlistId: PlaylistId; id: EpisodeId }; result: EpisodeVariantId | null };
  catalog_search: { args: { text: string; playlistId?: PlaylistId | null; limit?: number }; result: SearchHit[] };
  // Combined library: every enabled source, one row per item.
  library_channels: { args: { query: Partial<LibraryQuery> }; result: Page<LibraryChannel> };
  library_movies: { args: { query: Partial<LibraryQuery> }; result: Page<LibraryMovie> };
  library_series: { args: { query: Partial<LibraryQuery> }; result: Page<LibrarySeries> };
  library_categories: { args: { kind: ContentKind; playlistId?: PlaylistId | null }; result: LibraryCategory[] };
  library_totals: { args: { playlistId?: PlaylistId | null }; result: LibraryTotals };
  library_variants: { args: { item: ItemRef }; result: VariantView[] };
  library_movie_detail: { args: { id: MovieId }; result: MovieDetail };
  library_movie_page: { args: { id: MovieId }; result: MoviePage };
  library_series_page: { args: { id: SeriesId }; result: SeriesPage };
  episode_next: { args: { id: EpisodeId }; result: UpNext | null };
  library_continue: { args: { kind?: ItemKind | null; limit?: number }; result: ContinueItem[] };
  library_search: { args: { text: string; limit?: number }; result: SearchHit[] };
  epg_programs: { args: { epgChannel: string; fromMs: number; toMs: number }; result: ProgramRow[] };
  // Live TV
  guide_grid: { args: { channelIds: number[]; fromMs: number; toMs: number }; result: GuideRow[] };
  guide_now_next: { args: { channelIds: number[] }; result: NowNext[] };
  guide_program: { args: { channelId: number; programId: number }; result: ProgramDetail | null };
  guide_show_info: { args: { title: string }; result: Candidate[] };
  reminder_toggle: { args: { channelId: number; programId: number }; result: boolean };
  reminders_list: { args: NoArgs; result: Reminder[] };
  reminder_remove: { args: { id: number }; result: null };
  library_recent_channels: { args: { limit?: number }; result: LibraryChannel[] };
  library_channels_by_id: { args: { ids: number[] }; result: LibraryChannel[] };
  favorites_reorder: { args: { channelIds: number[] }; result: null };
  guide_sources_list: { args: NoArgs; result: GuideSourceView[] };
  guide_source_add: { args: { name: string; url: string }; result: number };
  guide_source_update: { args: { id: number; patch: GuideSourcePatch }; result: null };
  guide_source_remove: { args: { id: number }; result: null };
  guide_source_refresh: { args: { id: number }; result: JobId };
  playlist_set_guide_offset: { args: { playlistId: PlaylistId; minutes: number }; result: null };
  guide_channels_search: { args: { text: string; limit?: number }; result: GuideChannelView[] };
  guide_unmatched: { args: { limit?: number }; result: UnmatchedChannels };
  epg_mapping_set: { args: { channelId: number; epgChannel: string | null }; result: null };
  // Metadata & Discover
  discover_home: { args: NoArgs; result: Collection[] };
  discover_genre: { args: { id: string; offset: number; limit: number }; result: GenrePage };
  metadata_sources: { args: NoArgs; result: SourceInfo[] };
  metadata_prioritize: { args: { targets: MetaTarget[] }; result: null };
  metadata_confirm: { args: { target: MetaTarget; service: string }; result: null };
  metadata_reject: { args: { target: MetaTarget; service: string }; result: null };
  metadata_correct: { args: { target: MetaTarget; title: string | null; year: number | null }; result: null };
  metadata_lookup_again: { args: { target: MetaTarget }; result: null };
  metadata_open_source: { args: { url: string }; result: null };
  // User data
  favorite_toggle: { args: { target: FavoriteTarget }; result: boolean };
  favorites_list: { args: NoArgs; result: FavoriteTarget[] };
  progress_set: { args: { input: ProgressInput }; result: Progress };
  continue_watching: { args: { limit?: number }; result: Progress[] };
  history_list: { args: { cursor?: string | null; limit?: number }; result: HistoryPage };
  history_clear: { args: NoArgs; result: number };
  // Personal library (Stage 09)
  home_view: { args: NoArgs; result: HomeView };
  search_all: { args: { request: SearchRequest }; result: SearchResults };
  search_recent: { args: NoArgs; result: string[] };
  search_remember: { args: { text: string }; result: null };
  search_forget: { args: { text: string | null }; result: number };
  folders_list: { args: NoArgs; result: FavoriteFolder[] };
  folder_create: { args: { name: string }; result: FavoriteFolder };
  folder_rename: { args: { id: number; name: string }; result: null };
  folder_delete: { args: { id: number }; result: null };
  folders_reorder: { args: { ids: number[] }; result: null };
  folder_set: { args: { folder: number; target: FavoriteTarget; member: boolean }; result: null };
  folder_items: { args: { folder: number }; result: FavoriteTarget[] };
  favorite_folders_of: { args: { target: FavoriteTarget }; result: number[] };
  watched_list: { args: { kind: HistoryKind | null; offset?: number; limit?: number }; result: WatchedPage };
  history_forget: { args: { target: PlayTarget }; result: number };
  history_clear_kind: { args: { kind: HistoryKind | null }; result: number };
  progress_mark: { args: { target: ProgressTarget; watched: boolean }; result: null };
  progress_clear: { args: NoArgs; result: number };
  ui_state_get: { args: NoArgs; result: UiState };
  ui_state_set: { args: { ui: UiState }; result: null };
  storage_info: { args: NoArgs; result: StorageInfo };
  storage_clear_cache: { args: NoArgs; result: number };
  storage_clear_images: { args: NoArgs; result: number };
  storage_compact: { args: NoArgs; result: StorageInfo };
  backup_list: { args: NoArgs; result: BackupInfo[] };
  backup_create: { args: NoArgs; result: BackupInfo };
  backup_delete: { args: { name: string }; result: null };
  backup_restore: { args: { name: string }; result: null };
  parental_status: { args: NoArgs; result: ParentalStatus };
  parental_set_pin: { args: { current: string | null; pin: string }; result: null };
  parental_remove_pin: { args: { current: string }; result: null };
  parental_unlock: { args: { pin: string }; result: null };
  parental_lock: { args: NoArgs; result: null };
  group_kinds_list: { args: NoArgs; result: PlaylistGroup[] };
  group_kind_set: { args: { playlistId: PlaylistId; name: string; kind: ContentKind | null }; result: null };
  parental_categories: { args: NoArgs; result: LockableCategory[] };
  parental_set_categories: { args: { changes: CategoryLock[] }; result: null };
  search_rebuild: { args: NoArgs; result: null };
  player_attach: { args: NoArgs; result: PlayerInfo };
  player_set_bounds: { args: { rect: SurfaceRect | null; seq?: number; radius?: number; viewport?: [number, number] }; result: null };
  cast_discover: { args: NoArgs; result: CastDevice[] };
  cast_start: { args: { device: string }; result: CastState };
  cast_command: { args: { command: CastCommand }; result: null };
  cast_state: { args: NoArgs; result: CastState };
  cast_wireless_display: { args: NoArgs; result: null };
  player_set_fill: { args: { on: boolean; glide?: boolean }; result: null };
  player_add_subtitle: { args: { name: string; bytes: number[] }; result: null };
  player_add_subtitle_url: { args: { url: string }; result: null };
  player_ease: { args: { seq: number }; result: null };
  player_set_pip: { args: { on: boolean; focus?: boolean }; result: boolean };
  player_pip_drag: { args: { edge?: string }; result: null };
  app_close_answer: { args: { answer: CloseAnswer }; result: null };
  app_rendered: { args: { view: string }; result: null };
  player_set_dock: { args: { docks: DockRect[]; covered: number; seq?: number }; result: boolean };
  player_load: { args: { source: string }; result: null };
  player_load_test_pattern: { args: NoArgs; result: null };
  player_command: { args: { command: PlayerCommand }; result: null };
  player_state: { args: NoArgs; result: PlayerState };
  player_play: { args: { item: PlayableRef }; result: PlayStarted };
  player_play_item: { args: { item: ItemRef; variant?: number | null; fromStart?: boolean }; result: PlayStarted };
  player_diagnose: { args: NoArgs; result: Diagnosis };
  // Recordings, downloads, catch-up and multi-view (Stage 10)
  media_settings_get: { args: NoArgs; result: MediaSettingsView };
  media_settings_set: { args: { settings: MediaSettings }; result: MediaSettingsView };
  media_sources: { args: NoArgs; result: SourceSaving[] };
  media_source_set: { args: { providerId: string; allowSaving: boolean; maxConnections: number | null }; result: SourceSaving[] };
  media_connections: { args: NoArgs; result: ConnectionUsage[] };
  downloads_list: { args: NoArgs; result: DownloadView[] };
  download_add: { args: { item: ItemRef }; result: DownloadView };
  download_of: { args: { item: ItemRef }; result: DownloadView | null };
  download_pause: { args: { id: number }; result: null };
  download_resume: { args: { id: number }; result: null };
  download_cancel: { args: { id: number }; result: null };
  download_remove: { args: { id: number; deleteFile: boolean }; result: null };
  recordings_list: { args: NoArgs; result: RecordingView[] };
  recordings_planned: { args: { channels: number[]; from: number; to: number }; result: RecordingView[] };
  recording_schedule: { args: { request: RecordingRequest }; result: RecordingView };
  recording_now: { args: { channelId: number }; result: RecordingView };
  recording_stop: { args: { id: number }; result: null };
  recording_remove: { args: { id: number; deleteFile: boolean }; result: null };
  media_play_file: { args: { kind: SavedKind; id: number }; result: string };
  media_reveal: { args: { kind: SavedKind; id: number }; result: null };
  catchup_play: { args: { channelId: number; programId: number }; result: ReplayStarted };
  multiview_state: { args: NoArgs; result: TileView[] };
  multiview_set: { args: { slot: number; channelId: number }; result: TileView[] };
  multiview_bounds: { args: { rects: TileRect[]; seq?: number }; result: null };
  multiview_audio: { args: { slot: number }; result: TileView[] };
  multiview_clear: { args: { slot: number }; result: TileView[] };
  multiview_close: { args: NoArgs; result: null };
}

export type CommandName = keyof Commands;
type ArgsFor<K extends CommandName> = Commands[K]["args"] extends NoArgs ? [] : [Commands[K]["args"]];

export class IpcCallError extends Error {
  readonly kind: ErrorKind;
  readonly command: CommandName;

  constructor(command: CommandName, kind: ErrorKind, message: string) {
    super(message);
    this.name = "IpcCallError";
    this.command = command;
    this.kind = kind;
  }
}

function isIpcError(value: unknown): value is { kind: ErrorKind; message: string } {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as { kind?: unknown }).kind === "string" &&
    typeof (value as { message?: unknown }).message === "string"
  );
}

/** Normalises anything `invoke` can reject with into an {@link IpcCallError}. */
export function toIpcCallError(command: CommandName, error: unknown): IpcCallError {
  if (error instanceof IpcCallError) return error;
  if (isIpcError(error)) return new IpcCallError(command, error.kind, error.message);
  if (typeof error === "string") return new IpcCallError(command, "internal", error);
  if (error instanceof Error) return new IpcCallError(command, "internal", error.message);
  return new IpcCallError(command, "internal", "Unknown error");
}

export async function call<K extends CommandName>(command: K, ...args: ArgsFor<K>): Promise<Commands[K]["result"]> {
  try {
    return await invoke<Commands[K]["result"]>(command, args[0]);
  } catch (error) {
    throw toIpcCallError(command, error);
  }
}

export function isTauri(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}
