//! IPC commands for the personal library: Home, global search, favourite
//! folders, watch history, saved interface state and storage. Thin wrappers
//! around the services; the rules live in `catalog`, `userdata` and `settings`.

use serde::Serialize;
use tauri::State;
use ts_rs::TS;

use crate::catalog::home::{self, HomeView};
use crate::catalog::search::{self, SearchRequest, SearchResults};
use crate::error::AppResult;
use crate::settings::{self, UiState};
use crate::state::AppState;
use crate::userdata::{self, FavoriteFolder, FavoriteTarget, HistoryKind, PlayTarget, ProgressTarget, WatchedPage};

fn now_s() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/* ------------------------------------------------------------------- home */

#[tauri::command]
pub async fn home_view(state: State<'_, AppState>) -> AppResult<HomeView> {
    state.db.read(home::home).await
}

/* ----------------------------------------------------------------- search */

#[tauri::command]
pub async fn search_all(state: State<'_, AppState>, request: SearchRequest) -> AppResult<SearchResults> {
    let now_ms = now_s() * 1000;
    state.db.read(move |c| search::search(c, &request, now_ms)).await
}

#[tauri::command]
pub async fn search_recent(state: State<'_, AppState>) -> AppResult<Vec<String>> {
    state.db.read(search::recent).await
}

#[tauri::command]
pub async fn search_remember(state: State<'_, AppState>, text: String) -> AppResult<()> {
    let now = now_s();
    state.db.call(move |c| search::remember(c, &text, now)).await
}

/// Forgets one recent search (`text`), or all of them.
#[tauri::command]
pub async fn search_forget(state: State<'_, AppState>, text: Option<String>) -> AppResult<u32> {
    state.db.call(move |c| search::forget(c, text.as_deref())).await
}

/* -------------------------------------------------------- favorite folders */

#[tauri::command]
pub async fn folders_list(state: State<'_, AppState>) -> AppResult<Vec<FavoriteFolder>> {
    state.db.read(userdata::folders).await
}

#[tauri::command]
pub async fn folder_create(state: State<'_, AppState>, name: String) -> AppResult<FavoriteFolder> {
    state.db.call(move |c| userdata::create_folder(c, &name)).await
}

#[tauri::command]
pub async fn folder_rename(state: State<'_, AppState>, id: i64, name: String) -> AppResult<()> {
    state.db.call(move |c| userdata::rename_folder(c, id, &name)).await
}

#[tauri::command]
pub async fn folder_delete(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.db.call(move |c| userdata::delete_folder(c, id)).await
}

#[tauri::command]
pub async fn folders_reorder(state: State<'_, AppState>, ids: Vec<i64>) -> AppResult<()> {
    if ids.len() > 500 {
        return Err(crate::error::AppError::InvalidInput("too many folders".into()));
    }
    state.db.call(move |c| userdata::reorder_folders(c, &ids)).await
}

#[tauri::command]
pub async fn folder_set(state: State<'_, AppState>, folder: i64, target: FavoriteTarget, member: bool) -> AppResult<()> {
    state.db.call(move |c| userdata::set_in_folder(c, folder, target, member)).await
}

#[tauri::command]
pub async fn folder_items(state: State<'_, AppState>, folder: i64) -> AppResult<Vec<FavoriteTarget>> {
    state.db.read(move |c| userdata::folder_items(c, folder)).await
}

#[tauri::command]
pub async fn favorite_folders_of(state: State<'_, AppState>, target: FavoriteTarget) -> AppResult<Vec<i64>> {
    state.db.read(move |c| userdata::folders_of(c, target)).await
}

/* ---------------------------------------------------------------- history */

#[tauri::command]
pub async fn watched_list(state: State<'_, AppState>, kind: Option<HistoryKind>, offset: Option<u32>, limit: Option<u32>) -> AppResult<WatchedPage> {
    state.db.read(move |c| userdata::watched(c, kind, offset.unwrap_or(0), limit.unwrap_or(50))).await
}

#[tauri::command]
pub async fn history_forget(state: State<'_, AppState>, target: PlayTarget) -> AppResult<u32> {
    state.db.call(move |c| userdata::forget_played(c, target)).await
}

/// Clears the history of one kind of item, or all of it.
#[tauri::command]
pub async fn history_clear_kind(state: State<'_, AppState>, kind: Option<HistoryKind>) -> AppResult<u32> {
    state.db.call(move |c| userdata::clear_history_of(c, kind)).await
}

#[tauri::command]
pub async fn progress_mark(state: State<'_, AppState>, target: ProgressTarget, watched: bool) -> AppResult<()> {
    state.db.call(move |c| userdata::mark_watched(c, target, watched)).await
}

#[tauri::command]
pub async fn progress_clear(state: State<'_, AppState>) -> AppResult<u32> {
    state.db.call(|c| userdata::clear_progress(c)).await
}

/* --------------------------------------------------------------- UI state */

#[tauri::command]
pub async fn ui_state_get(state: State<'_, AppState>) -> AppResult<UiState> {
    state.db.read(settings::load_ui_state).await
}

#[tauri::command]
pub async fn ui_state_set(state: State<'_, AppState>, ui: UiState) -> AppResult<()> {
    state.db.call(move |c| settings::save_ui_state(c, &ui)).await
}

/* ---------------------------------------------------------------- storage */

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StorageInfo {
    #[ts(type = "number")]
    pub database_bytes: i64,
    /// Space SQLite could give back by compacting.
    #[ts(type = "number")]
    pub reclaimable_bytes: i64,
    #[ts(type = "number")]
    pub cache_entries: i64,
    /// Posters and logos kept on disk.
    #[ts(type = "number")]
    pub image_bytes: u64,
    #[ts(type = "number")]
    pub channels: i64,
    #[ts(type = "number")]
    pub movies: i64,
    #[ts(type = "number")]
    pub series: i64,
    #[ts(type = "number")]
    pub episodes: i64,
    #[ts(type = "number")]
    pub programs: i64,
    #[ts(type = "number")]
    pub history_entries: i64,
    #[ts(type = "number")]
    pub resume_points: i64,
}

fn storage(conn: &rusqlite::Connection) -> AppResult<StorageInfo> {
    let n = |sql: &str| -> AppResult<i64> { Ok(conn.query_row(sql, [], |r| r.get(0))?) };
    let page = n("SELECT page_size FROM pragma_page_size")?;
    Ok(StorageInfo {
        database_bytes: n("SELECT page_count FROM pragma_page_count")? * page,
        reclaimable_bytes: n("SELECT freelist_count FROM pragma_freelist_count")? * page,
        cache_entries: n("SELECT count(*) FROM cache")?,
        image_bytes: 0,
        channels: n("SELECT count(*) FROM channels")?,
        movies: n("SELECT count(*) FROM movies")?,
        series: n("SELECT count(*) FROM series")?,
        episodes: n("SELECT count(*) FROM episodes")?,
        programs: n("SELECT count(*) FROM epg_programs")?,
        history_entries: n("SELECT count(*) FROM playback_history")?,
        resume_points: n("SELECT count(*) FROM watch_progress")?,
    })
}

#[tauri::command]
pub async fn storage_info(state: State<'_, AppState>) -> AppResult<StorageInfo> {
    let mut info = state.db.read(storage).await?;
    let images = std::sync::Arc::clone(&state.images);
    info.image_bytes = tokio::task::spawn_blocking(move || images.size()).await.unwrap_or(0);
    Ok(info)
}

/// Removes the posters and logos kept on disk (fetched again when shown).
#[tauri::command]
pub async fn storage_clear_images(state: State<'_, AppState>) -> AppResult<u32> {
    let images = std::sync::Arc::clone(&state.images);
    tokio::task::spawn_blocking(move || images.clear()).await.map_err(|e| crate::error::AppError::Internal(e.to_string()))
}

/// Empties the cache of provider responses (refetched when needed).
#[tauri::command]
pub async fn storage_clear_cache(state: State<'_, AppState>) -> AppResult<u32> {
    state.db.call(|c| Ok(c.execute("DELETE FROM cache", [])? as u32)).await
}

/// Gives free pages back to the disk.
#[tauri::command]
pub async fn storage_compact(state: State<'_, AppState>) -> AppResult<StorageInfo> {
    state.db.call(|c| c.execute_batch("VACUUM").map_err(Into::into)).await?;
    storage_info(state).await
}

#[tauri::command]
pub async fn search_rebuild(state: State<'_, AppState>) -> AppResult<()> {
    state.db.call(crate::db::rebuild_search_index).await
}

/* -------------------------------------------------------------- backups */

#[tauri::command]
pub async fn backup_list(state: State<'_, AppState>) -> AppResult<Vec<crate::backup::BackupInfo>> {
    let data = state.paths.data_dir.clone();
    tokio::task::spawn_blocking(move || crate::backup::list(&data)).await.map_err(|e| crate::error::AppError::Internal(e.to_string()))
}

/// Copies the library into a new backup.
#[tauri::command]
pub async fn backup_create(state: State<'_, AppState>) -> AppResult<crate::backup::BackupInfo> {
    let data = state.paths.data_dir.clone();
    state.db.call(move |c| crate::backup::create(c, &data)).await
}

#[tauri::command]
pub async fn backup_delete(state: State<'_, AppState>, name: String) -> AppResult<()> {
    crate::backup::delete(&state.paths.data_dir, &name)
}

/// Checks the backup, then restarts the app, which swaps it in before
/// opening the library. Returns only if the backup cannot be restored.
#[tauri::command]
pub async fn backup_restore(app: tauri::AppHandle, state: State<'_, AppState>, name: String) -> AppResult<()> {
    let data = state.paths.data_dir.clone();
    tokio::task::spawn_blocking(move || crate::backup::stage_restore(&data, &name))
        .await
        .map_err(|e| crate::error::AppError::Internal(e.to_string()))??;
    // Same order as closing the window; the player must stop on the main thread.
    state.jobs.cancel_all();
    state.media.shutdown();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        use tauri::Manager;
        if let Some(s) = handle.try_state::<AppState>() {
            s.multiview.close(&handle);
            s.playback.shutdown();
        }
        crate::desktop::release();
        handle.restart();
    })
    .map_err(|e| crate::error::AppError::Internal(e.to_string()))
}

/* --------------------------------------------------------- parental lock */

/// Tells the interface to reload every listing: what the lock hides changed.
fn parental_changed(app: &tauri::AppHandle) {
    use tauri::Emitter;
    let _ = app.emit("parental://changed", ());
}

#[tauri::command]
pub async fn parental_status(state: State<'_, AppState>) -> AppResult<crate::parental::ParentalStatus> {
    let vault = std::sync::Arc::clone(&state.vault);
    state.db.read(move |c| crate::parental::status(c, vault.as_ref())).await
}

#[tauri::command]
pub async fn parental_set_pin(app: tauri::AppHandle, state: State<'_, AppState>, current: Option<String>, pin: String) -> AppResult<()> {
    let vault = std::sync::Arc::clone(&state.vault);
    let attempts = &state.parental;
    state.db.with_conn(|c| crate::parental::set_pin(c, vault.as_ref(), attempts, current.as_deref(), &pin))?;
    parental_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn parental_remove_pin(app: tauri::AppHandle, state: State<'_, AppState>, current: String) -> AppResult<()> {
    let vault = std::sync::Arc::clone(&state.vault);
    let attempts = &state.parental;
    state.db.with_conn(|c| crate::parental::remove_pin(c, vault.as_ref(), attempts, &current))?;
    parental_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn parental_unlock(app: tauri::AppHandle, state: State<'_, AppState>, pin: String) -> AppResult<()> {
    let vault = std::sync::Arc::clone(&state.vault);
    let attempts = &state.parental;
    state.db.with_conn(|c| crate::parental::unlock(c, vault.as_ref(), attempts, &pin))?;
    parental_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn parental_lock(app: tauri::AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    let vault = std::sync::Arc::clone(&state.vault);
    state.db.call(move |c| crate::parental::lock(c, vault.as_ref())).await?;
    parental_changed(&app);
    Ok(())
}

#[tauri::command]
pub async fn parental_categories(state: State<'_, AppState>) -> AppResult<Vec<crate::parental::LockableCategory>> {
    state.db.read(crate::parental::categories).await
}

#[tauri::command]
pub async fn parental_set_categories(app: tauri::AppHandle, state: State<'_, AppState>, changes: Vec<crate::parental::CategoryLock>) -> AppResult<()> {
    state.db.call(move |c| crate::parental::set_locks(c, &changes)).await?;
    parental_changed(&app);
    Ok(())
}

/* ------------------------------------------------------------ M3U groups */

#[tauri::command]
pub async fn group_kinds_list(state: State<'_, AppState>) -> AppResult<Vec<crate::sources::groups::PlaylistGroup>> {
    state.db.read(crate::sources::groups::list).await
}

/// Applies from the next refresh of the playlist.
#[tauri::command]
pub async fn group_kind_set(
    state: State<'_, AppState>,
    playlist_id: crate::ids::PlaylistId,
    name: String,
    kind: Option<crate::catalog::ContentKind>,
) -> AppResult<()> {
    state.db.call(move |c| crate::sources::groups::set(c, &playlist_id, &name, kind)).await
}
