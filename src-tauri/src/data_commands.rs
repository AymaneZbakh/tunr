//! IPC commands for the catalog, provider connections, user data, jobs and
//! database health. Each command is a thin, typed wrapper around a service;
//! no SQL or business rules live here (and none in the frontend).

use serde::Deserialize;
use tauri::State;
use ts_rs::TS;

use crate::catalog::{self, library, query, CategoryRow, ChannelRow, ContentKind, MovieRow, Page, PageQuery, SearchHit, SeriesDetail, SeriesRow};
use crate::connections::{self, ProviderInput, ProviderView};
use crate::db::{self, IntegrityReport};
use crate::error::{AppError, AppResult};
use crate::ids::{JobId, PlaylistId, ProviderId, SeriesId};
use crate::jobs::JobView;
use crate::state::AppState;
use crate::userdata::{self, FavoriteTarget, HistoryPage, Progress, ProgressTarget};

/* -------------------------------------------------------------- providers */

#[tauri::command]
pub async fn providers_list(state: State<'_, AppState>) -> AppResult<Vec<ProviderView>> {
    // Read apart from the writer: Settings and the sidebar never wait for an import.
    state.db.read(connections::list).await
}

#[tauri::command]
pub async fn provider_create(state: State<'_, AppState>, input: ProviderInput) -> AppResult<ProviderView> {
    let vault = state.vault.clone();
    let created = state.db.call(move |c| connections::create(c, vault.as_ref(), &input)).await?;
    // Start the first import right away; the UI follows it through `sources://progress`.
    for p in &created.playlists {
        if let Err(e) = state.sources.enqueue_import(&state.jobs, &p.id).await {
            tracing::warn!("could not queue the first import: {e}");
        }
    }
    Ok(created)
}

#[tauri::command]
pub async fn provider_update(state: State<'_, AppState>, id: ProviderId, input: ProviderInput) -> AppResult<ProviderView> {
    let vault = state.vault.clone();
    state.db.call(move |c| connections::update(c, vault.as_ref(), &id, &input)).await
}

#[tauri::command]
pub async fn provider_remove(state: State<'_, AppState>, id: ProviderId) -> AppResult<()> {
    // Instant: hidden now, its content deleted in the background.
    let vault = state.vault.clone();
    let playlists = state.db.call(move |c| connections::hide_for_removal(c, vault.as_ref(), &id)).await?;
    for playlist in &playlists {
        let _ = state.sources.cancel(&state.jobs, playlist).await;
    }
    connections::spawn_purge(state.db.clone());
    Ok(())
}

#[tauri::command]
pub async fn provider_set_default(state: State<'_, AppState>, id: ProviderId) -> AppResult<()> {
    state.db.call(move |c| connections::set_default(c, &id)).await
}

#[tauri::command]
pub async fn provider_set_enabled(state: State<'_, AppState>, id: ProviderId, enabled: bool) -> AppResult<()> {
    state.db.call(move |c| connections::set_enabled(c, &id, enabled)).await
}

/* ---------------------------------------------------------------- catalog */

#[tauri::command]
pub async fn catalog_categories(state: State<'_, AppState>, playlist_id: PlaylistId, kind: ContentKind) -> AppResult<Vec<CategoryRow>> {
    state.db.read(move |c| query::categories(c, &playlist_id, kind)).await
}

// Catalog reads use the reader pool so browsing never waits behind an import.

#[tauri::command]
pub async fn catalog_channels(state: State<'_, AppState>, query: PageQuery, favorites_only: Option<bool>) -> AppResult<Page<ChannelRow>> {
    let fav = favorites_only.unwrap_or(false);
    state.db.read(move |c| catalog::query::channels_filtered(c, &query, fav)).await
}

#[tauri::command]
pub async fn catalog_movies(state: State<'_, AppState>, query: PageQuery, favorites_only: Option<bool>) -> AppResult<Page<MovieRow>> {
    let fav = favorites_only.unwrap_or(false);
    state.db.read(move |c| catalog::query::movies_filtered(c, &query, fav)).await
}

#[tauri::command]
pub async fn catalog_series(state: State<'_, AppState>, query: PageQuery, favorites_only: Option<bool>) -> AppResult<Page<SeriesRow>> {
    let fav = favorites_only.unwrap_or(false);
    state.db.read(move |c| catalog::query::series_filtered(c, &query, fav)).await
}

#[tauri::command]
pub async fn catalog_series_detail(state: State<'_, AppState>, id: SeriesId) -> AppResult<SeriesDetail> {
    state.db.read(move |c| query::series_detail(c, id)).await
}

#[tauri::command]
pub async fn catalog_movie_detail(
    state: State<'_, AppState>,
    playlist_id: PlaylistId,
    id: crate::ids::MovieId,
) -> AppResult<query::MovieDetail> {
    state.db.read(move |c| query::movie_detail(c, &playlist_id, id)).await
}

/// The variant to play for an episode in a playlist, if that playlist offers it.
#[tauri::command]
pub async fn catalog_episode_variant(
    state: State<'_, AppState>,
    playlist_id: PlaylistId,
    id: crate::ids::EpisodeId,
) -> AppResult<Option<crate::ids::EpisodeVariantId>> {
    state.db.read(move |c| query::episode_variant(c, &playlist_id, id)).await
}

#[tauri::command]
pub async fn catalog_search(
    state: State<'_, AppState>,
    text: String,
    playlist_id: Option<PlaylistId>,
    limit: Option<u32>,
) -> AppResult<Vec<SearchHit>> {
    state.db.read(move |c| query::search(c, playlist_id.as_ref(), &text, limit.unwrap_or(30))).await
}

#[tauri::command]
pub async fn epg_programs(
    state: State<'_, AppState>,
    epg_channel: String,
    from_ms: f64,
    to_ms: f64,
) -> AppResult<Vec<catalog::epg::ProgramRow>> {
    if !(from_ms.is_finite() && to_ms.is_finite()) || to_ms <= from_ms {
        return Err(AppError::InvalidInput("invalid guide window".into()));
    }
    state.db.call(move |c| catalog::epg::programs_between(c, &epg_channel, from_ms as i64, to_ms as i64)).await
}


/* ---------------------------------------------------------------- library */
// The combined library: one row per item across every enabled source, each
// keeping all its provider variants. Reads go through the reader pool.

#[tauri::command]
pub async fn library_channels(state: State<'_, AppState>, query: library::LibraryQuery) -> AppResult<Page<library::LibraryChannel>> {
    state.db.read(move |c| library::channels(c, &query)).await
}

#[tauri::command]
pub async fn library_movies(state: State<'_, AppState>, query: library::LibraryQuery) -> AppResult<Page<library::LibraryMovie>> {
    state.db.read(move |c| library::movies(c, &query)).await
}

#[tauri::command]
pub async fn library_series(state: State<'_, AppState>, query: library::LibraryQuery) -> AppResult<Page<library::LibrarySeries>> {
    state.db.read(move |c| library::series(c, &query)).await
}

#[tauri::command]
pub async fn library_categories(
    state: State<'_, AppState>,
    kind: ContentKind,
    playlist_id: Option<PlaylistId>,
) -> AppResult<Vec<library::LibraryCategory>> {
    state.db.read(move |c| library::categories(c, playlist_id.as_ref(), kind)).await
}

#[tauri::command]
pub async fn library_totals(state: State<'_, AppState>, playlist_id: Option<PlaylistId>) -> AppResult<library::LibraryTotals> {
    state.db.read(move |c| library::totals(c, playlist_id.as_ref())).await
}

/// Every provider version of an item, best first under the user's preferences.
#[tauri::command]
pub async fn library_variants(state: State<'_, AppState>, item: library::ItemRef) -> AppResult<Vec<library::VariantView>> {
    state.db.read(move |c| library::variants(c, item)).await
}

#[tauri::command]
pub async fn library_movie_detail(state: State<'_, AppState>, id: crate::ids::MovieId) -> AppResult<query::MovieDetail> {
    state.db.read(move |c| library::movie_detail(c, id)).await
}

/* --------------------------------------------------- metadata and discover */

use crate::metadata::{self, MetaTarget};

/// Discover's collections, built from the library and the user's viewing.
#[tauri::command]
pub async fn discover_home(state: State<'_, AppState>) -> AppResult<Vec<catalog::discover::Collection>> {
    state.db.read(catalog::discover::discover).await
}

/// More of a genre set's titles than its collection carries.
#[tauri::command]
pub async fn discover_genre(state: State<'_, AppState>, id: String, offset: u32, limit: u32) -> AppResult<catalog::discover::GenrePage> {
    state.db.read(move |c| catalog::discover::genre_page(c, &id, offset, limit)).await
}

/// What TVmaze knows about a guide programme's show (asked from the guide):
/// every show with exactly its title, best first. Only the title is sent,
/// and only with online lookups on.
#[tauri::command]
pub async fn guide_show_info(state: State<'_, AppState>, title: String) -> AppResult<Vec<metadata::matcher::Candidate>> {
    if title.chars().count() > 300 {
        return Err(AppError::InvalidInput("title too long".into()));
    }
    let settings = state.db.read(crate::settings::load).await?;
    if !settings.online_metadata {
        return Err(AppError::InvalidInput("online lookups are off (Settings › Metadata)".into()));
    }
    state.metadata.programme_shows(&title, &tokio_util::sync::CancellationToken::new()).await
}

/// Asks for a playlist file with Windows' Open dialog, over `window`.
/// None when the user cancels.
#[tauri::command]
pub async fn pick_playlist_file(window: tauri::Window) -> AppResult<Option<String>> {
    #[cfg(windows)]
    {
        let owner = window.hwnd().map(|h| h.0 as isize).unwrap_or(0);
        tokio::task::spawn_blocking(move || crate::desktop::open_playlist_dialog(owner))
            .await
            .map_err(|e| AppError::Internal(format!("file dialog: {e}")))
    }
    #[cfg(not(windows))]
    {
        let _ = window;
        Ok(None)
    }
}

/// Opens the folder of licences and notices shipped with TUNR (Settings › About).
#[tauri::command]
pub async fn about_open_licenses(app: tauri::AppHandle) -> AppResult<()> {
    use tauri::Manager;
    let dir = app.path().resource_dir().map_err(|e| AppError::Internal(format!("resource folder: {e}")))?.join("licenses");
    if !dir.is_dir() {
        return Err(AppError::InvalidInput("The licence files are not installed with this build.".into()));
    }
    #[cfg(windows)]
    std::process::Command::new("explorer.exe").arg(&dir).spawn().map_err(|e| AppError::Internal(format!("open folder: {e}")))?;
    Ok(())
}

/// Whether the user added a TMDB API key (never the key itself).
#[tauri::command]
pub async fn metadata_tmdb_configured(state: State<'_, AppState>) -> AppResult<bool> {
    Ok(state.metadata.tmdb_key().is_some())
}

/// Checks the user's TMDB API key with TMDB, then keeps it in the credential
/// store and starts using it. The key is never sent back to the page.
#[tauri::command]
pub async fn metadata_tmdb_set_key(state: State<'_, AppState>, key: String) -> AppResult<()> {
    let key = key.trim().to_owned();
    if !metadata::tmdb::plausible(&key) {
        return Err(AppError::InvalidInput("This is not a TMDB API key (32 characters) or read access token.".into()));
    }
    let tmdb = metadata::tmdb::Tmdb { client: state.metadata.client().clone(), base: state.metadata.endpoints().tmdb.clone(), key: key.clone() };
    match tmdb.check(&tokio_util::sync::CancellationToken::new()).await {
        Ok(()) => {}
        Err(AppError::Unauthorized(_)) => return Err(AppError::InvalidInput("TMDB did not accept this key.".into())),
        Err(_) => return Err(AppError::InvalidInput("TMDB could not be reached to check the key. Try again later.".into())),
    }
    let vault = std::sync::Arc::clone(&state.vault);
    let stored = key.clone();
    tokio::task::spawn_blocking(move || vault.put(metadata::tmdb::VAULT_ACCOUNT, &stored))
        .await
        .map_err(|e| AppError::Internal(format!("credential store: {e}")))??;
    state.metadata.set_tmdb_key(Some(key));
    Ok(())
}

/// Stops using TMDB and removes the key from the credential store.
#[tauri::command]
pub async fn metadata_tmdb_remove_key(state: State<'_, AppState>) -> AppResult<()> {
    let vault = std::sync::Arc::clone(&state.vault);
    tokio::task::spawn_blocking(move || vault.remove(metadata::tmdb::VAULT_ACCOUNT))
        .await
        .map_err(|e| AppError::Internal(format!("credential store: {e}")))??;
    state.metadata.set_tmdb_key(None);
    Ok(())
}

/// Every metadata source with its licence and whether it is in use.
#[tauri::command]
pub async fn metadata_sources(state: State<'_, AppState>) -> AppResult<Vec<metadata::adapters::SourceInfo>> {
    let settings = state.db.read(crate::settings::load).await?;
    Ok(metadata::enrich::describe_sources(state.metadata.client(), state.metadata.endpoints(), &settings, state.metadata.tmdb_key().is_some()))
}

/// Items on screen: identified before the rest of the library.
#[tauri::command]
pub async fn metadata_prioritize(state: State<'_, AppState>, targets: Vec<MetaTarget>) -> AppResult<()> {
    if targets.len() > 200 {
        return Err(AppError::InvalidInput("too many items".into()));
    }
    state.metadata.prioritize(&targets);
    Ok(())
}

#[tauri::command]
pub async fn metadata_confirm(state: State<'_, AppState>, target: MetaTarget, service: String) -> AppResult<()> {
    state.db.call(move |c| metadata::confirm(c, target, &service)).await
}

/// "Not this title": the record is dropped and never proposed again.
#[tauri::command]
pub async fn metadata_reject(state: State<'_, AppState>, target: MetaTarget, service: String) -> AppResult<()> {
    state.db.call(move |c| metadata::reject(c, target, &service)).await
}

/// Corrects an item's title and year (none clears the correction); it is identified again.
#[tauri::command]
pub async fn metadata_correct(state: State<'_, AppState>, target: MetaTarget, title: Option<String>, year: Option<i32>) -> AppResult<()> {
    if title.as_ref().is_some_and(|t| t.len() > 300) || year.is_some_and(|y| !(1870..=2200).contains(&y)) {
        return Err(AppError::InvalidInput("invalid title or year".into()));
    }
    state.db.call(move |c| metadata::correct(c, target, title.as_deref(), year)).await?;
    state.metadata.prioritize(&[target]);
    Ok(())
}

/// Looks an item up again (automatic matches are redone; confirmed ones stay).
#[tauri::command]
pub async fn metadata_lookup_again(state: State<'_, AppState>, target: MetaTarget) -> AppResult<()> {
    state
        .db
        .call(move |c| {
            let (col, id) = match target {
                MetaTarget::Movie(m) => ("movie_id", m.0),
                MetaTarget::Series(s) => ("series_id", s.0),
            };
            c.execute(&format!("DELETE FROM metadata_matches WHERE {col} = ?1 AND status <> 'confirmed'"), [id])?;
            metadata::forget_attempts(c, target)
        })
        .await?;
    state.metadata.prioritize(&[target]);
    Ok(())
}

/// Opens a metadata source’s page (attribution link) in the default browser.
/// Only https pages of the known sources are opened.
#[tauri::command]
pub async fn metadata_open_source(url: String) -> AppResult<()> {
    let url = metadata::source_page(&url).ok_or_else(|| AppError::InvalidInput("not a metadata source page".into()))?;
    #[cfg(windows)]
    {
        std::process::Command::new("explorer.exe").arg(&url).spawn().map_err(|e| AppError::Internal(format!("open browser: {e}")))?;
    }
    #[cfg(not(windows))]
    let _ = url;
    Ok(())
}

/// Everything the movie page shows: details, every version, the resume point.
#[tauri::command]
pub async fn library_movie_page(state: State<'_, AppState>, id: crate::ids::MovieId) -> AppResult<crate::catalog::media::MoviePage> {
    state.db.read(move |c| crate::catalog::media::movie_page(c, id)).await
}

/// Everything the series page shows: details, seasons and episodes, sources, up next.
#[tauri::command]
pub async fn library_series_page(state: State<'_, AppState>, id: crate::ids::SeriesId) -> AppResult<crate::catalog::media::SeriesPage> {
    state.db.read(move |c| crate::catalog::media::series_page(c, id)).await
}

/// The episode after `id` in viewing order, if a source offers one.
#[tauri::command]
pub async fn episode_next(state: State<'_, AppState>, id: crate::ids::EpisodeId) -> AppResult<Option<crate::catalog::media::UpNext>> {
    state.db.read(move |c| crate::catalog::media::next_episode(c, id)).await
}

/// Unfinished movies and episodes still offered, most recent first.
#[tauri::command]
pub async fn library_continue(
    state: State<'_, AppState>,
    kind: Option<library::ItemKind>,
    limit: Option<u32>,
) -> AppResult<Vec<crate::catalog::media::ContinueItem>> {
    state.db.read(move |c| crate::catalog::media::continue_watching(c, kind, limit.unwrap_or(20))).await
}

#[tauri::command]
pub async fn library_search(state: State<'_, AppState>, text: String, limit: Option<u32>) -> AppResult<Vec<SearchHit>> {
    state.db.read(move |c| library::search(c, &text, limit.unwrap_or(30))).await
}

/* -------------------------------------------------------------- user data */

#[tauri::command]
pub async fn favorite_toggle(state: State<'_, AppState>, target: FavoriteTarget) -> AppResult<bool> {
    state.db.call(move |c| userdata::toggle_favorite(c, target)).await
}

#[tauri::command]
pub async fn favorites_list(state: State<'_, AppState>) -> AppResult<Vec<FavoriteTarget>> {
    state.db.call(|c| userdata::favorites(c)).await
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgressInput {
    pub target: ProgressTarget,
    pub position_ms: f64,
    pub duration_ms: Option<f64>,
}

#[tauri::command]
pub async fn progress_set(state: State<'_, AppState>, input: ProgressInput) -> AppResult<Progress> {
    if !input.position_ms.is_finite() || input.duration_ms.is_some_and(|d| !d.is_finite()) {
        return Err(AppError::InvalidInput("invalid playback position".into()));
    }
    state
        .db
        .call(move |c| userdata::set_progress(c, input.target, input.position_ms as i64, input.duration_ms.map(|d| d as i64)))
        .await
}

#[tauri::command]
pub async fn continue_watching(state: State<'_, AppState>, limit: Option<u32>) -> AppResult<Vec<Progress>> {
    state.db.call(move |c| userdata::continue_watching(c, limit.unwrap_or(20))).await
}

#[tauri::command]
pub async fn history_list(state: State<'_, AppState>, cursor: Option<String>, limit: Option<u32>) -> AppResult<HistoryPage> {
    state.db.call(move |c| userdata::history(c, cursor.as_deref(), limit.unwrap_or(50))).await
}

#[tauri::command]
pub async fn history_clear(state: State<'_, AppState>) -> AppResult<u32> {
    state.db.call(|c| userdata::clear_history(c)).await
}

/* ------------------------------------------------------------------- jobs */

/// Jobs the UI may start by hand (provider syncs arrive with the provider engine).
#[derive(Debug, Clone, Copy, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum MaintenanceJob {
    IntegrityCheck,
    CachePurge,
    EpgPrune,
    RebuildSearch,
}

impl MaintenanceJob {
    pub fn kind(self) -> &'static str {
        match self {
            Self::IntegrityCheck => "maintenance.integrity_check",
            Self::CachePurge => "maintenance.cache_purge",
            Self::EpgPrune => "maintenance.epg_prune",
            Self::RebuildSearch => "maintenance.rebuild_search",
        }
    }
}

#[tauri::command]
pub async fn jobs_list(state: State<'_, AppState>, limit: Option<u32>) -> AppResult<Vec<JobView>> {
    state.jobs.list(limit.unwrap_or(50)).await
}

#[tauri::command]
pub async fn job_run(state: State<'_, AppState>, job: MaintenanceJob) -> AppResult<JobId> {
    state.jobs.enqueue(job.kind(), serde_json::Value::Null, 0).await
}

#[tauri::command]
pub async fn job_cancel(state: State<'_, AppState>, id: JobId) -> AppResult<bool> {
    state.jobs.cancel(&id).await
}

/* --------------------------------------------------------------- database */

#[tauri::command]
pub async fn db_integrity_check(state: State<'_, AppState>) -> AppResult<IntegrityReport> {
    state.db.call(|c| db::integrity_check(c)).await
}

/* ---------------------------------------------------------------- sources */

/// Checks a connection (new, or an existing one being edited) without importing.
#[tauri::command]
pub async fn source_test(
    state: State<'_, AppState>,
    input: ProviderInput,
    existing_id: Option<ProviderId>,
) -> AppResult<crate::sources::service::SourceTest> {
    state.sources.test(&input, existing_id.as_ref()).await
}

/// Queues an import of a playlist (first load or refresh).
#[tauri::command]
pub async fn source_refresh(state: State<'_, AppState>, playlist_id: PlaylistId) -> AppResult<JobId> {
    state.sources.enqueue_import(&state.jobs, &playlist_id).await
}

#[tauri::command]
pub async fn source_cancel(state: State<'_, AppState>, playlist_id: PlaylistId) -> AppResult<bool> {
    state.sources.cancel(&state.jobs, &playlist_id).await
}

/// Latest import progress per playlist (also pushed as `sources://progress`).
/// Re-imports a playlist's guide now.
#[tauri::command]
pub async fn guide_refresh(state: State<'_, AppState>, playlist_id: PlaylistId) -> AppResult<JobId> {
    state.sources.enqueue_guide(&state.jobs, &playlist_id).await
}

#[tauri::command]
pub async fn guide_cancel(state: State<'_, AppState>, playlist_id: PlaylistId) -> AppResult<bool> {
    state.sources.cancel_guide(&state.jobs, &playlist_id).await
}

#[tauri::command]
pub async fn guide_progress(state: State<'_, AppState>) -> AppResult<Vec<crate::sources::guide::GuideProgress>> {
    Ok(state.sources.guide_progress())
}

#[tauri::command]
pub async fn source_progress(state: State<'_, AppState>) -> AppResult<Vec<crate::sources::import::ImportProgress>> {
    Ok(state.sources.progress())
}

/// Loads a series' episodes from its Xtream sources if not loaded yet.
#[tauri::command]
pub async fn series_load_episodes(state: State<'_, AppState>, id: SeriesId) -> AppResult<u32> {
    state.sources.load_episodes(id).await
}

/// Loads a movie's details (plot, runtime) from its Xtream source.
#[tauri::command]
pub async fn movie_load_info(state: State<'_, AppState>, id: crate::ids::MovieId) -> AppResult<bool> {
    state.sources.load_movie_info(id.0).await
}

/* --------------------------------------------------------------- live TV */
// Guide grid and now/next for the visible channels, programme details,
// reminders, guides the user added, time correction and channel mapping.

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

fn whole_ms(v: f64, what: &str) -> AppResult<i64> {
    if !v.is_finite() {
        return Err(AppError::InvalidInput(format!("invalid {what}")));
    }
    Ok(v as i64)
}

#[tauri::command]
pub async fn guide_grid(state: State<'_, AppState>, channel_ids: Vec<i64>, from_ms: f64, to_ms: f64) -> AppResult<Vec<catalog::guide::GuideRow>> {
    let (from, to) = (whole_ms(from_ms, "guide window")?, whole_ms(to_ms, "guide window")?);
    state.db.read(move |c| catalog::guide::grid(c, &channel_ids, from, to, now_ms())).await
}

#[tauri::command]
pub async fn guide_now_next(state: State<'_, AppState>, channel_ids: Vec<i64>) -> AppResult<Vec<catalog::guide::NowNext>> {
    state.db.read(move |c| catalog::guide::now_next(c, &channel_ids, now_ms())).await
}

#[tauri::command]
pub async fn guide_program(state: State<'_, AppState>, channel_id: i64, program_id: i64) -> AppResult<Option<catalog::guide::ProgramDetail>> {
    state.db.read(move |c| catalog::guide::program_detail(c, channel_id, program_id, now_ms())).await
}

#[tauri::command]
pub async fn reminder_toggle(state: State<'_, AppState>, channel_id: i64, program_id: i64) -> AppResult<bool> {
    state.db.call(move |c| catalog::guide::toggle_reminder(c, channel_id, program_id, now_ms())).await
}

#[tauri::command]
pub async fn reminders_list(state: State<'_, AppState>) -> AppResult<Vec<catalog::guide::Reminder>> {
    state.db.call(|c| catalog::guide::reminders(c, now_ms())).await
}

#[tauri::command]
pub async fn reminder_remove(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.db.call(move |c| catalog::guide::remove_reminder(c, id)).await
}

#[tauri::command]
pub async fn library_recent_channels(state: State<'_, AppState>, limit: Option<u32>) -> AppResult<Vec<library::LibraryChannel>> {
    state.db.read(move |c| library::recent_channels(c, limit.unwrap_or(30))).await
}

#[tauri::command]
pub async fn library_channels_by_id(state: State<'_, AppState>, ids: Vec<i64>) -> AppResult<Vec<library::LibraryChannel>> {
    if ids.len() > 500 {
        return Err(AppError::InvalidInput("too many channels".into()));
    }
    state.db.read(move |c| library::channels_by_id(c, &ids)).await
}

#[tauri::command]
pub async fn favorites_reorder(state: State<'_, AppState>, channel_ids: Vec<i64>) -> AppResult<()> {
    state.db.call(move |c| catalog::guide::reorder_favorite_channels(c, &channel_ids)).await
}

#[tauri::command]
pub async fn guide_sources_list(state: State<'_, AppState>) -> AppResult<Vec<catalog::guide::GuideSourceView>> {
    state.db.read(catalog::guide::guide_sources).await
}

/// Adds a guide by address and imports it right away.
#[tauri::command]
pub async fn guide_source_add(state: State<'_, AppState>, name: String, url: String) -> AppResult<i64> {
    let id = state.db.call(move |c| catalog::guide::add_guide_source(c, &name, &url)).await?;
    state.sources.enqueue_custom_guide(&state.jobs, id).await?;
    Ok(id)
}

#[tauri::command]
pub async fn guide_source_update(state: State<'_, AppState>, id: i64, patch: catalog::guide::GuideSourcePatch) -> AppResult<()> {
    let enabling = patch.enabled == Some(true);
    state.db.call(move |c| catalog::guide::update_guide_source(c, id, &patch)).await?;
    if enabling {
        let never: bool = state.db.read(move |c| Ok(c.query_row("SELECT synced_at IS NULL FROM guide_sources WHERE id = ?1", [id], |r| r.get(0))?)).await?;
        if never {
            state.sources.enqueue_custom_guide(&state.jobs, id).await?;
        }
    }
    Ok(())
}

#[tauri::command]
pub async fn guide_source_remove(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.db.call(move |c| catalog::guide::remove_guide_source(c, id)).await
}

#[tauri::command]
pub async fn guide_source_refresh(state: State<'_, AppState>, id: i64) -> AppResult<JobId> {
    state.sources.enqueue_custom_guide(&state.jobs, id).await
}

#[tauri::command]
pub async fn playlist_set_guide_offset(state: State<'_, AppState>, playlist_id: PlaylistId, minutes: i32) -> AppResult<()> {
    state.db.call(move |c| catalog::guide::set_playlist_offset(c, &playlist_id, minutes)).await
}

#[tauri::command]
pub async fn guide_channels_search(state: State<'_, AppState>, text: String, limit: Option<u32>) -> AppResult<Vec<catalog::guide::GuideChannelView>> {
    state.db.read(move |c| catalog::guide::search_guide_channels(c, &text, limit.unwrap_or(30))).await
}

/// Channels no guide lists, with a suggested guide entry where one is clear.
#[tauri::command]
pub async fn guide_unmatched(state: State<'_, AppState>, limit: Option<u32>) -> AppResult<catalog::guide::UnmatchedChannels> {
    state.db.read(move |c| catalog::guide::unmatched_channels(c, limit.unwrap_or(200))).await
}

/// Points a channel at a guide entry (or back to the provider's with `null`)
/// and refreshes the guides that carry the entry, so its programmes appear.
#[tauri::command]
pub async fn epg_mapping_set(state: State<'_, AppState>, channel_id: i64, epg_channel: Option<String>) -> AppResult<()> {
    let (playlists, guides) =
        state.db.call(move |c| catalog::guide::set_mapping(c, crate::ids::ChannelId(channel_id), epg_channel.as_deref())).await?;
    for p in playlists {
        state.sources.enqueue_guide(&state.jobs, &p).await?;
    }
    for g in guides {
        state.sources.enqueue_custom_guide(&state.jobs, g).await?;
    }
    Ok(())
}
