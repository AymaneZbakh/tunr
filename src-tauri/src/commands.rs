//! IPC commands. Each one is `async` (runs off the UI thread), returns
//! `AppResult`, and uses types exported to TypeScript via ts-rs.
//! The frontend mirror of this list lives in `src/lib/ipc.ts`.

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, State, Window};
use ts_rs::TS;

use crate::cast::{CastCommand, CastDevice, CastItem, CastPhase, CastState};
use crate::diagnostics::{self, Diagnostics};
use crate::error::{AppError, AppResult};
use crate::catalog::library::{self, ItemRef};
use crate::catalog::query::PlayableRef;
use crate::playback::{self, probe, AttachOptions, PlayerCommand, PlayerInfo, PlayerState, SurfaceRect, Ticket, TEST_PATTERN_SOURCE};
use crate::userdata;
use crate::settings::{self, AppSettings};
use crate::state::AppState;

#[derive(Debug, Clone, Deserialize, TS)]
#[ts(export)]
pub struct PingRequest {
    pub message: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PingResponse {
    pub reply: String,
    pub backend_version: String,
    pub received_at_ms: f64,
}

/// The interface drew its first screen: logs the time since startup began.
#[tauri::command]
pub fn app_rendered(view: String) {
    // What the test on a simulated iPhone has to say (scripts/ios/simulator.js).
    #[cfg(all(target_os = "ios", debug_assertions))]
    if view.starts_with("test: ") {
        tracing::info!("{}", crate::logging::redact(&view));
        return;
    }
    if let Some(started) = crate::STARTED.get() {
        let view: String = view.chars().filter(char::is_ascii_alphanumeric).take(20).collect();
        tracing::info!(ms = started.elapsed().as_millis() as u64, view = %view, "first screen rendered");
    }
}

#[tauri::command]
pub async fn app_ping(request: PingRequest) -> AppResult<PingResponse> {
    let message = request.message.trim();
    if message.is_empty() {
        return Err(AppError::InvalidInput("message must not be empty".into()));
    }
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| AppError::Internal(e.to_string()))?;
    Ok(PingResponse {
        reply: format!("pong: {message}"),
        backend_version: env!("CARGO_PKG_VERSION").into(),
        received_at_ms: now.as_millis() as f64,
    })
}

#[tauri::command]
pub async fn settings_get(state: State<'_, AppState>) -> AppResult<AppSettings> {
    state.db.call(|c| settings::load(c)).await
}

#[tauri::command]
pub async fn settings_update(state: State<'_, AppState>, changes: serde_json::Value) -> AppResult<AppSettings> {
    let saved = state.db.call(move |c| settings::update(c, &changes)).await?;
    // A running player picks up subtitle, picture and buffering changes at once.
    state.playback.update_preferences(saved.picture(), &saved.languages());
    state.metadata.nudge();
    Ok(saved)
}

#[tauri::command]
pub async fn diagnostics_get(state: State<'_, AppState>) -> AppResult<Diagnostics> {
    diagnostics::collect(&state).await
}

#[tauri::command]
pub async fn player_attach(app: AppHandle, window: Window, state: State<'_, AppState>) -> AppResult<PlayerInfo> {
    let s = state.db.call(|c| settings::load(c)).await?;
    let opts = AttachOptions { prefs: s.picture(), volume: s.default_volume, languages: s.languages() };
    state.playback.attach(&app, &window, opts).await
}

#[tauri::command]
pub async fn player_set_bounds(
    app: AppHandle,
    state: State<'_, AppState>,
    rect: Option<SurfaceRect>,
    seq: Option<u64>,
    radius: Option<f64>,
    viewport: Option<(f64, f64)>,
) -> AppResult<()> {
    let Some(_turn) = state.playback.bounds_seq.turn(seq) else { return Ok(()) };
    // Measured in a page not yet laid out at the window's size: corrected.
    let rect = rect.map(|r| state.playback.measured_at(r, viewport));
    if rect.is_some() && !state.playback.in_pip() {
        state.playback.set_round(radius.unwrap_or(0.0));
    }
    state.playback.set_bounds(&app, rect)
}

/// Adds a subtitle file of the user's (its name and content) to what plays.
#[tauri::command]
pub async fn player_add_subtitle(state: State<'_, AppState>, name: String, bytes: Vec<u8>) -> AppResult<()> {
    let path = playback::subtitles::store(&state.paths.data_dir.join("subtitles"), &name, &bytes)?;
    state.playback.add_subtitle(&path, &playback::subtitles::title_of(&name))
}

/// Downloads subtitles from a web address and adds them to what plays.
#[tauri::command]
pub async fn player_add_subtitle_url(state: State<'_, AppState>, url: String) -> AppResult<()> {
    let (name, bytes) = playback::subtitles::download(&url).await?;
    let path = playback::subtitles::store(&state.paths.data_dir.join("subtitles"), &name, &bytes)?;
    state.playback.add_subtitle(&path, &playback::subtitles::title_of(&name))
}

/// The picture's next move (to or from the mini player) is eased. Numbered with
/// the places: handled after the one it leads to, it knew of nowhere to go and
/// held the picture where it had been until the page next repeated its place.
#[tauri::command]
pub async fn player_ease(state: State<'_, AppState>, seq: Option<u64>) -> AppResult<()> {
    if let Some(_turn) = state.playback.bounds_seq.turn(seq) {
        state.playback.ease();
    }
    Ok(())
}

/// Moves the video to the picture-in-picture window, or back into the app.
#[tauri::command]
pub async fn player_set_pip(app: AppHandle, state: State<'_, AppState>, on: bool, focus: Option<bool>) -> AppResult<bool> {
    state.playback.set_pip(&app, on, focus.unwrap_or(false)).await
}

/// The mouse went down on the picture-in-picture window: move it, or resize it by an edge.
#[tauri::command]
pub async fn player_pip_drag(edge: Option<String>) -> AppResult<()> {
    playback::pip_drag(edge.as_deref());
    Ok(())
}

/// The player fills the window (fill or full screen), or stops filling it.
#[tauri::command]
pub async fn player_set_fill(app: AppHandle, state: State<'_, AppState>, on: bool, glide: Option<bool>) -> AppResult<()> {
    state.playback.set_filling(&app, on, glide.unwrap_or(false))
}

/// The overlay's bars of controls moved, resized, showed or hid (their blurred backdrops follow).
#[tauri::command]
pub async fn player_set_dock(app: AppHandle, state: State<'_, AppState>, docks: Vec<crate::playback::DockRect>, covered: f64, seq: Option<u64>) -> AppResult<bool> {
    let Some(_turn) = state.playback.docks_seq.turn(seq) else { return Ok(state.playback.blurs()) };
    state.playback.set_docks(&app, docks, covered)
}

#[tauri::command]
pub async fn player_load(state: State<'_, AppState>, source: String) -> AppResult<()> {
    state.playback.load(&source)
}

#[tauri::command]
pub async fn player_load_test_pattern(state: State<'_, AppState>) -> AppResult<()> {
    state.playback.load(TEST_PATTERN_SOURCE)
}

#[tauri::command]
pub async fn player_command(state: State<'_, AppState>, command: PlayerCommand) -> AppResult<()> {
    state.playback.execute(&command)?;
    if command == PlayerCommand::Stop {
        state.cast.end(CastPhase::Stopped);
        state.media.release_playback();
    }
    if command.is_preference() {
        // Remembered for the next session (and shown in Settings).
        state
            .db
            .call(move |c| {
                let mut s = settings::load(c)?;
                s.remember(&command);
                settings::save(c, &s)
            })
            .await?;
    }
    Ok(())
}

#[tauri::command]
pub async fn player_state(state: State<'_, AppState>) -> AppResult<PlayerState> {
    Ok(state.playback.state())
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayStarted {
    pub title: String,
    pub live: bool,
    /// Seconds playback resumed from (the saved position), if it did.
    pub resumed_from: Option<f64>,
}

/// Plays a catalog item: resolves its locator with the source's credentials
/// and request profile, then hands it to the supervised engine.
#[tauri::command]
pub async fn player_play(app: AppHandle, state: State<'_, AppState>, item: PlayableRef) -> AppResult<PlayStarted> {
    // The main player replaces multi-view.
    state.multiview.close(&app);
    state.cast.end(crate::cast::CastPhase::Replaced);
    let ticket = state.playback.begin_request();
    start_playback(&state, &ticket, item, Vec::new(), None).await
}

/// Other versions kept ready for failover.
const MAX_FALLBACKS: usize = 3;

/// Plays a library item. `variant` is the version the user picked (or the one
/// remembered from an earlier play); if a refresh removed it, the best remaining
/// version plays instead, so "Try again" keeps working across catalog refreshes.
/// The item's other versions become failover candidates. A movie or episode
/// left unfinished resumes where it stopped, unless `from_start` is set.
#[tauri::command]
pub async fn player_play_item(
    app: AppHandle,
    state: State<'_, AppState>,
    item: ItemRef,
    variant: Option<i64>,
    from_start: Option<bool>,
) -> AppResult<PlayStarted> {
    state.multiview.close(&app);
    state.cast.end(crate::cast::CastPhase::Replaced);
    let ticket = state.playback.begin_request();
    let from_start = from_start.unwrap_or(false);
    let resolved = state
        .db
        .read(move |c| {
            let start = if from_start { None } else { crate::catalog::media::resume_start(c, item)? };
            library::resolve_with_fallbacks(c, item, variant, MAX_FALLBACKS).map(|(t, f)| (t, f, start))
        })
        .await;
    let (target, fallbacks, start) = match resolved {
        Ok(r) => r,
        Err(e) => {
            state.playback.fail_request(&ticket);
            return Err(e);
        }
    };
    start_playback(&state, &ticket, target, fallbacks, start).await
}

async fn start_playback(
    state: &AppState,
    ticket: &Ticket,
    item: PlayableRef,
    fallbacks: Vec<PlayableRef>,
    start: Option<f64>,
) -> AppResult<PlayStarted> {
    let result = async {
        // The current stream stops and gives its connection back before the
        // next is taken (downloads make room) and the source is contacted:
        // resolving may already open the stream (the secret-header check).
        state.playback.halt(ticket).await?;
        state.media.claim_playback_for(item, &ticket.cancel).await?;
        let r = playback::resolve_item(state, item, &ticket.cancel).await?;
        let live = r.req.live;
        state.playback.play(ticket, r.req, fallbacks, start)?;
        Ok::<_, AppError>(((r.target, r.title), live))
    }
    .await;
    let ((target, title), live) = match result {
        Ok(v) => v,
        Err(e) => {
            // A newer request (or a stop) took over: nothing to report.
            if !matches!(e, AppError::Cancelled) {
                state.playback.fail_request(ticket);
                state.media.release_failed_playback(&ticket.cancel);
            }
            return Err(e);
        }
    };
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    if let Err(e) = state.db.call(move |c| userdata::record_play(c, target, item, now)).await {
        tracing::warn!("could not record history: {e}");
    }
    Ok(PlayStarted { title, live, resumed_from: start.filter(|_| !live) })
}

/// TVs on the home network that can play (takes about three seconds).
#[tauri::command]
pub async fn cast_discover(state: State<'_, AppState>) -> AppResult<Vec<CastDevice>> {
    state.cast.discover().await
}

/// Moves what is playing to a TV.
#[tauri::command]
pub async fn cast_start(state: State<'_, AppState>, device: String) -> AppResult<CastState> {
    let (req, url) = state.playback.current_stream().ok_or_else(|| AppError::Playback("This cannot be played on a TV".into()))?;
    let now = state.playback.state();
    let item = CastItem { title: req.title.clone(), req, url, position: now.position.unwrap_or(0.0), duration: now.duration };
    state.cast.begin(&device, &item)?;
    // The stream closes here before the TV's opens: the source sees one connection.
    let ticket = state.playback.begin_request();
    let closed = state.playback.halt(&ticket).await;
    if state.playback.is_latest(&ticket) {
        state.playback.stop()?;
    }
    if let Err(e) = closed {
        state.cast.end(CastPhase::Replaced);
        return Err(e);
    }
    state.cast.start(state.media.http().clone(), item).await
}

#[tauri::command]
pub async fn cast_command(state: State<'_, AppState>, command: CastCommand) -> AppResult<()> {
    state.cast.command(command).await
}

#[tauri::command]
pub async fn cast_state(state: State<'_, AppState>) -> AppResult<CastState> {
    Ok(state.cast.state())
}

/// Opens Windows' own "Cast" panel (wireless displays).
#[tauri::command]
pub async fn cast_wireless_display() -> AppResult<()> {
    playback::open_wireless_display()
}

/// Network diagnosis of the current (or last failed) stream.
#[tauri::command]
pub async fn player_diagnose(state: State<'_, AppState>) -> AppResult<probe::Diagnosis> {
    state.playback.diagnose(state.sources.http()).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn ping_echoes_and_validates() {
        let r = app_ping(PingRequest { message: " hi ".into() }).await.unwrap();
        assert_eq!(r.reply, "pong: hi");
        assert!(matches!(app_ping(PingRequest { message: "  ".into() }).await, Err(AppError::InvalidInput(_))));
    }
}
