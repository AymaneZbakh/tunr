//! IPC commands for recordings, downloads, catch-up and multi-view.
//! The work itself happens in [`crate::media`], off the UI path.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State};
use ts_rs::TS;

use crate::catalog::library::ItemRef;
use crate::error::{AppError, AppResult};
use crate::media::broker::ConnectionUsage;
use crate::media::downloads::{self, DownloadView};
use crate::media::multiview::{TileRect, TileView};
use crate::media::recordings::{self, RecordingRequest, RecordingView};
use crate::media::{self, MediaSettings, SourceSaving};
use crate::state::AppState;

/// Media settings with the folders actually used and their free space.
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MediaSettingsView {
    pub settings: MediaSettings,
    pub download_dir: String,
    pub recording_dir: String,
    #[ts(type = "number | null")]
    pub download_free: Option<u64>,
    #[ts(type = "number | null")]
    pub recording_free: Option<u64>,
}

fn settings_view(state: &AppState, settings: MediaSettings) -> MediaSettingsView {
    let (d, r) = (state.media.download_dir(&settings), state.media.recording_dir(&settings));
    MediaSettingsView {
        download_free: media::free_space(&d),
        recording_free: media::free_space(&r),
        download_dir: d.to_string_lossy().into_owned(),
        recording_dir: r.to_string_lossy().into_owned(),
        settings,
    }
}

#[tauri::command]
pub async fn media_settings_get(state: State<'_, AppState>) -> AppResult<MediaSettingsView> {
    let s = state.db.read(media::load_settings).await?;
    Ok(settings_view(&state, s))
}

/// Saves media settings; chosen folders must exist (or be creatable) and be writable.
#[tauri::command]
pub async fn media_settings_set(state: State<'_, AppState>, settings: MediaSettings) -> AppResult<MediaSettingsView> {
    for dir in [&settings.download_dir, &settings.recording_dir].into_iter().flatten() {
        let dir = std::path::PathBuf::from(dir.trim());
        tokio::task::spawn_blocking(move || media::check_folder(&dir))
            .await
            .map_err(|e| AppError::Internal(format!("folder check: {e}")))??;
    }
    let saved = state.db.call(move |c| media::save_settings(c, &settings)).await?;
    state.media.nudge();
    Ok(settings_view(&state, saved))
}

#[tauri::command]
pub async fn media_sources(state: State<'_, AppState>) -> AppResult<Vec<SourceSaving>> {
    state.db.read(media::source_saving).await
}

/// Per source: whether the user may save its content, and its connection limit.
#[tauri::command]
pub async fn media_source_set(state: State<'_, AppState>, provider_id: String, allow_saving: bool, max_connections: Option<u32>) -> AppResult<Vec<SourceSaving>> {
    let list = state
        .db
        .call(move |c| {
            media::set_source_saving(c, &provider_id, allow_saving, max_connections)?;
            media::source_saving(c)
        })
        .await?;
    state.media.nudge();
    Ok(list)
}

#[tauri::command]
pub async fn media_connections(state: State<'_, AppState>) -> AppResult<Vec<ConnectionUsage>> {
    Ok(state.media.broker.usage())
}

/* -------------------------------------------------------------- downloads */

#[tauri::command]
pub async fn downloads_list(state: State<'_, AppState>) -> AppResult<Vec<DownloadView>> {
    state.db.read(downloads::list).await
}

#[tauri::command]
pub async fn download_add(state: State<'_, AppState>, item: ItemRef, variant: Option<i64>) -> AppResult<DownloadView> {
    state.media.download_add(item, variant).await
}

/// The item's download, if it has one (for its detail page).
#[tauri::command]
pub async fn download_of(state: State<'_, AppState>, item: ItemRef) -> AppResult<Option<DownloadView>> {
    state.db.read(move |c| downloads::of_item(c, item)).await
}

#[tauri::command]
pub async fn download_pause(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.media.download_pause(id).await
}

#[tauri::command]
pub async fn download_resume(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.media.download_resume(id).await
}

#[tauri::command]
pub async fn download_cancel(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.media.download_cancel(id).await
}

#[tauri::command]
pub async fn download_remove(state: State<'_, AppState>, id: i64, delete_file: bool) -> AppResult<()> {
    state.media.download_remove(id, delete_file).await
}

/* ------------------------------------------------------------- recordings */

#[tauri::command]
pub async fn recordings_list(state: State<'_, AppState>) -> AppResult<Vec<RecordingView>> {
    state.db.read(recordings::list).await
}

/// Scheduled and running recordings of channels in a guide window.
#[tauri::command]
pub async fn recordings_planned(state: State<'_, AppState>, channels: Vec<i64>, from: i64, to: i64) -> AppResult<Vec<RecordingView>> {
    if channels.len() > 500 {
        return Err(AppError::InvalidInput("too many channels".into()));
    }
    state.db.read(move |c| recordings::planned_for(c, &channels, from, to)).await
}

#[tauri::command]
pub async fn recording_schedule(state: State<'_, AppState>, request: RecordingRequest) -> AppResult<RecordingView> {
    state.media.recording_schedule(request).await
}

#[tauri::command]
pub async fn recording_now(state: State<'_, AppState>, channel_id: i64) -> AppResult<RecordingView> {
    state.media.recording_now(channel_id).await
}

#[tauri::command]
pub async fn recording_stop(state: State<'_, AppState>, id: i64) -> AppResult<()> {
    state.media.recording_stop(id).await
}

#[tauri::command]
pub async fn recording_remove(state: State<'_, AppState>, id: i64, delete_file: bool) -> AppResult<()> {
    state.media.recording_remove(id, delete_file).await
}

/* ------------------------------------------------------------ saved files */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum SavedKind {
    Download,
    Recording,
}

/// The file of a download or recording, read from the database (never a
/// path from the interface).
pub(crate) async fn saved_file(state: &AppState, kind: SavedKind, id: i64) -> AppResult<(std::path::PathBuf, String)> {
    let (path, title) = state
        .db
        .read(move |c| {
            Ok(match kind {
                SavedKind::Download => {
                    let d = downloads::get(c, id)?;
                    (d.path, d.title)
                }
                SavedKind::Recording => {
                    let r = recordings::get(c, id)?;
                    (r.path, r.title)
                }
            })
        })
        .await?;
    let path = path.map(std::path::PathBuf::from).filter(|p| p.is_file()).ok_or_else(|| AppError::InvalidInput("the file is no longer on this computer".into()))?;
    Ok((path, title))
}

/// Plays a downloaded or recorded file in the main player.
#[tauri::command]
pub async fn media_play_file(app: AppHandle, state: State<'_, AppState>, kind: SavedKind, id: i64) -> AppResult<String> {
    let (path, title) = saved_file(&state, kind, id).await?;
    state.multiview.close(&app);
    state.cast.end(crate::cast::CastPhase::Replaced);
    state.media.release_playback(); // a local file uses no connection
    let ticket = state.playback.begin_request();
    let source = path.to_string_lossy().into_owned();
    if let Err(e) = state.playback.load(&source) {
        state.playback.fail_request(&ticket);
        return Err(e);
    }
    Ok(title)
}

/// Shows a saved file in File Explorer.
#[tauri::command]
pub async fn media_reveal(state: State<'_, AppState>, kind: SavedKind, id: i64) -> AppResult<()> {
    let (path, _) = saved_file(&state, kind, id).await?;
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // Windows paths cannot contain quotes, so quoting is safe here.
        std::process::Command::new("explorer").raw_arg(format!("/select,\"{}\"", path.display())).spawn()?;
    }
    #[cfg(not(windows))]
    let _ = path;
    Ok(())
}

/* ---------------------------------------------------------------- catch-up */

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ReplayStarted {
    pub title: String,
}

/// Replays a past programme (after checking the provider still has it).
#[tauri::command]
pub async fn catchup_play(app: AppHandle, state: State<'_, AppState>, channel_id: i64, program_id: i64) -> AppResult<ReplayStarted> {
    state.multiview.close(&app);
    state.cast.end(crate::cast::CastPhase::Replaced);
    let ticket = state.playback.begin_request();
    let result = async {
        state.playback.halt(&ticket).await?;
        // Takes the connection for the version it checks (see `catchup_request`).
        let (req, _) = state.media.catchup_request(channel_id, program_id, &ticket.cancel).await?;
        let title = req.title.clone();
        state.playback.play(&ticket, req, Vec::new(), None)?;
        Ok::<_, AppError>(title)
    }
    .await;
    match result {
        Ok(title) => Ok(ReplayStarted { title }),
        Err(e) => {
            if !matches!(e, AppError::Cancelled) {
                state.playback.fail_request(&ticket);
                state.media.release_failed_playback(&ticket.cancel);
            }
            Err(e)
        }
    }
}

/* -------------------------------------------------------------- multi-view */

#[tauri::command]
pub async fn multiview_state(state: State<'_, AppState>) -> AppResult<Vec<TileView>> {
    Ok(state.multiview.tiles())
}

#[tauri::command]
pub async fn multiview_set(app: AppHandle, state: State<'_, AppState>, slot: u8, channel_id: i64) -> AppResult<Vec<TileView>> {
    state.multiview.set(&app, &state, slot, channel_id).await
}

#[tauri::command]
pub async fn multiview_bounds(state: State<'_, AppState>, rects: Vec<TileRect>, seq: Option<u64>) -> AppResult<()> {
    let Some(_turn) = state.multiview.bounds_seq.turn(seq) else { return Ok(()) };
    state.multiview.bounds(&rects)
}

#[tauri::command]
pub async fn multiview_audio(state: State<'_, AppState>, slot: u8) -> AppResult<Vec<TileView>> {
    state.multiview.set_audio(slot)
}

#[tauri::command]
pub async fn multiview_clear(app: AppHandle, state: State<'_, AppState>, slot: u8) -> AppResult<Vec<TileView>> {
    state.multiview.clear(&app, slot);
    Ok(state.multiview.tiles())
}

#[tauri::command]
pub async fn multiview_close(app: AppHandle, state: State<'_, AppState>) -> AppResult<()> {
    state.multiview.close(&app);
    Ok(())
}
