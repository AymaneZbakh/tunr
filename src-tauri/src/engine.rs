//! TUNR's engine for the native iOS app (ios/): the same services as on
//! Windows, called from Swift by command name with JSON, without any page.
//!
//! Tauri only holds the state and passes events on here: it opens no window
//! and never takes over the app's run loop.

use std::ffi::{c_char, c_void, CStr, CString};
use std::sync::OnceLock;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Listener, Manager};

use crate::error::{AppError, AppResult};
use crate::state::AppState;

static APP: OnceLock<AppHandle> = OnceLock::new();

/// Event name and its JSON. Called on any thread; both end with the call.
type OnEvent = extern "C" fn(*const c_char, *const c_char);
/// The caller's context, whether it worked, and the JSON result or error.
type OnDone = extern "C" fn(*mut c_void, bool, *const c_char);
/// The caller's context and the picture's bytes (none when it has none).
type OnImage = extern "C" fn(*mut c_void, *const u8, usize);

const EVENTS: [&str; 8] = [
    "catalog://changed",
    "sources://progress",
    "sources://guide",
    "metadata://updated",
    crate::playback::PLAYER_STATE_EVENT,
    crate::playback::PLAYER_ISSUE_EVENT,
    "media://changed",
    "parental://changed",
];

/// Swift's context, handed back once from whichever thread finishes.
struct Context(*mut c_void);
// SAFETY: never looked into here; Swift made it to be handed over.
unsafe impl Send for Context {}

fn c_string(s: impl Into<Vec<u8>>) -> CString {
    CString::new(s).unwrap_or_default()
}

/// Opens the library and starts the services. Null when it worked, else the
/// reason in plain words (free it with `tunr_free`).
///
/// # Safety
/// Once, on the main thread.
#[no_mangle]
pub unsafe extern "C" fn tunr_start(on_event: OnEvent) -> *mut c_char {
    let _ = crate::STARTED.set(std::time::Instant::now());
    let app = match tauri::Builder::default().build(tauri::generate_context!()) {
        Ok(a) => a,
        Err(e) => return c_string(format!("TUNR could not start: {e}")).into_raw(),
    };
    let handle = app.handle().clone();
    // The run loop is Swift's: this one is only kept, never run.
    std::mem::forget(app);
    let mut log = None;
    match crate::startup(&handle, &mut log) {
        Ok(state) => {
            handle.manage(state);
        }
        Err(e) => {
            tracing::error!("could not start: {}", crate::logging::redact(&e.to_string()));
            return c_string(crate::startup_message(&e, None)).into_raw();
        }
    }
    for name in EVENTS {
        let c_name = c_string(name);
        handle.listen_any(name, move |e| on_event(c_name.as_ptr(), c_string(e.payload()).as_ptr()));
    }
    let _ = APP.set(handle);
    tracing::info!("backend ready");
    std::ptr::null_mut()
}

/// # Safety
/// `s` is null or came from `tunr_start`, and is not used again.
#[no_mangle]
pub unsafe extern "C" fn tunr_free(s: *mut c_char) {
    if !s.is_null() {
        drop(CString::from_raw(s));
    }
}

/// Runs a command. `done` is called exactly once, on any thread.
///
/// # Safety
/// `command` and `args` are valid C strings for the length of the call.
#[no_mangle]
pub unsafe extern "C" fn tunr_call(command: *const c_char, args: *const c_char, context: *mut c_void, done: OnDone) {
    let command = CStr::from_ptr(command).to_string_lossy().into_owned();
    let args = CStr::from_ptr(args).to_string_lossy().into_owned();
    let context = Context(context);
    tauri::async_runtime::spawn(async move {
        // Its own task, so that one that panics is still answered.
        let result = tauri::async_runtime::spawn(async move { run(&command, &args).await }).await;
        let result = result.unwrap_or_else(|_| Err(AppError::Internal("the command stopped unexpectedly".into())));
        let (ok, json) = match result {
            Ok(json) => (true, json),
            Err(e) => (false, serde_json::to_string(&e.to_ipc()).unwrap_or_default()),
        };
        let context = context;
        done(context.0, ok, c_string(json).as_ptr());
    });
}

/// A poster or logo, from the cache on disk or the network.
///
/// # Safety
/// `url` is a valid C string for the length of the call.
#[no_mangle]
pub unsafe extern "C" fn tunr_image(url: *const c_char, context: *mut c_void, done: OnImage) {
    let url = CStr::from_ptr(url).to_string_lossy().into_owned();
    let context = Context(context);
    tauri::async_runtime::spawn(async move {
        let image = match APP.get() {
            Some(app) => app.state::<AppState>().images.get(&url).await.ok(),
            None => None,
        };
        let context = context;
        match image {
            Some(i) => done(context.0, i.bytes.as_ptr(), i.bytes.len()),
            None => done(context.0, std::ptr::null(), 0),
        }
    });
}

/// Gives the player the layer it draws into. `args` as for a command.
#[derive(Deserialize)]
struct Layer {
    layer: i64,
}

async fn attach(app: &AppHandle, Layer { layer }: Layer) -> AppResult<crate::playback::PlayerInfo> {
    let state = app.state::<AppState>();
    let s = state.db.call(|c| crate::settings::load(c)).await?;
    let opts = crate::playback::AttachOptions { prefs: s.picture(), volume: 100, languages: s.languages() };
    state.playback.attach_layer(app, layer, opts)
}

async fn play_download(app: &AppHandle, id: i64, from_start: bool) -> AppResult<String> {
    use crate::media_commands::{saved_file, SavedKind};
    let state = app.state::<AppState>();
    let ticket = state.playback.begin_request();
    let played = async {
        let (path, title) = saved_file(&state, SavedKind::Download, id).await?;
        let start = state
            .db
            .read(move |c| match crate::media::downloads::get(c, id)?.item.filter(|_| !from_start) {
                Some(item) => crate::catalog::media::resume_start(c, item),
                None => Ok(None),
            })
            .await?;
        state.playback.halt(&ticket).await?;
        state.media.release_playback(); // a file on the device uses no connection
        let req = crate::playback::request::StreamRequest {
            url: path.to_string_lossy().into_owned(),
            user_agent: String::new(),
            referrer: None,
            headers: Vec::new(),
            secret_headers: Vec::new(),
            live: false,
            alternates: Vec::new(),
            scrub: Vec::new(),
            title: title.clone(),
        };
        state.playback.play(&ticket, req, Vec::new(), start)?;
        Ok(title)
    }
    .await;
    if matches!(&played, Err(e) if !matches!(e, AppError::Cancelled)) {
        state.playback.fail_request(&ticket);
    }
    played
}

fn read<T: DeserializeOwned>(args: &str) -> AppResult<T> {
    serde_json::from_str(args).map_err(|e| AppError::InvalidInput(format!("arguments: {e}")))
}

fn json<T: Serialize>(value: &T) -> AppResult<String> {
    Ok(serde_json::to_string(value)?)
}

/// The commands the app may call: name, and what it takes.
macro_rules! dispatch {
    ($app:ident, $name:ident, $args:ident; $($module:ident :: $command:ident ( $($arg:ident : $kind:ty),* );)*
     => $($with_app:ident ( $($app_arg:ident : $app_kind:ty),* );)*) => {
        match $name {
            "player_attach_layer" => json(&attach($app, read($args)?).await?),
            "player_play_item" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Args { item: crate::catalog::library::ItemRef, variant: Option<i64>, from_start: Option<bool> }
                let a: Args = read($args)?;
                json(&crate::commands::player_play_item($app.clone(), $app.state(), a.item, a.variant, a.from_start).await?)
            }
            // A film or episode kept on the device, from where it was left.
            "download_play" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Args { id: i64, from_start: bool }
                let Args { id, from_start } = read($args)?;
                json(&play_download($app, id, from_start).await?)
            }
            // A past programme, when the source keeps it.
            "catchup_play" => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Args { channel_id: i64, program_id: i64 }
                let Args { channel_id, program_id } = read($args)?;
                json(&crate::media_commands::catchup_play($app.clone(), $app.state(), channel_id, program_id).await?)
            }
            // An app on iOS cannot start itself again: the backup is put in place
            // the next time TUNR is opened.
            "backup_restore" => {
                #[derive(Deserialize)]
                struct Args { name: String }
                let Args { name } = read($args)?;
                let data = $app.state::<AppState>().paths.data_dir.clone();
                tokio::task::spawn_blocking(move || crate::backup::stage_restore(&data, &name))
                    .await
                    .map_err(|e| AppError::Internal(e.to_string()))??;
                Ok("null".into())
            }
            "app_rendered" => {
                #[derive(Deserialize)]
                struct Args { view: String }
                crate::commands::app_rendered(read::<Args>($args)?.view);
                Ok("null".into())
            }
            $(stringify!($command) => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Args { $($arg: $kind),* }
                let Args { $($arg),* } = read($args)?;
                json(&crate::$module::$command($app.state(), $($arg),*).await?)
            })*
            $(stringify!($with_app) => {
                #[derive(Deserialize)]
                #[serde(rename_all = "camelCase")]
                struct Args { $($app_arg: $app_kind),* }
                let Args { $($app_arg),* } = read($args)?;
                json(&crate::personal_commands::$with_app($app.clone(), $app.state(), $($app_arg),*).await?)
            })*
            _ => Err(AppError::InvalidInput("unknown command".into())),
        }
    };
}

async fn run(name: &str, args: &str) -> AppResult<String> {
    use crate::catalog::library::{ItemRef, LibraryQuery};
    use crate::catalog::ContentKind;
    use crate::connections::ProviderInput;
    use crate::ids::{EpisodeId, MovieId, PlaylistId, ProviderId, SeriesId};
    use crate::userdata::{FavoriteTarget, ProgressTarget};

    let app = APP.get().ok_or_else(|| AppError::Internal("not started".into()))?;
    dispatch! { app, name, args;
        commands::settings_get();
        commands::diagnostics_get();
        commands::settings_update(changes: serde_json::Value);
        commands::player_command(command: crate::playback::PlayerCommand);
        commands::player_state();
        personal_commands::home_view();
        personal_commands::search_all(request: crate::catalog::search::SearchRequest);
        personal_commands::progress_mark(target: ProgressTarget, watched: bool);
        personal_commands::storage_info();
        personal_commands::storage_clear_images();
        personal_commands::storage_clear_cache();
        personal_commands::storage_compact();
        personal_commands::search_rebuild();
        personal_commands::search_forget(text: Option<String>);
        personal_commands::history_clear_kind(kind: Option<crate::userdata::HistoryKind>);
        personal_commands::progress_clear();
        personal_commands::backup_list();
        personal_commands::backup_create();
        personal_commands::backup_delete(name: String);
        personal_commands::parental_status();
        personal_commands::parental_categories();
        personal_commands::group_kinds_list();
        personal_commands::group_kind_set(playlist_id: PlaylistId, name: String, kind: Option<ContentKind>);
        media_commands::media_settings_get();
        media_commands::media_settings_set(settings: crate::media::MediaSettings);
        media_commands::media_sources();
        media_commands::media_source_set(provider_id: String, allow_saving: bool, max_connections: Option<u32>);
        media_commands::downloads_list();
        media_commands::download_add(item: ItemRef, variant: Option<i64>);
        media_commands::download_pause(id: i64);
        media_commands::download_resume(id: i64);
        media_commands::download_cancel(id: i64);
        media_commands::download_remove(id: i64, delete_file: bool);
        data_commands::providers_list();
        data_commands::provider_create(input: ProviderInput);
        data_commands::provider_update(id: ProviderId, input: ProviderInput);
        data_commands::provider_remove(id: ProviderId);
        data_commands::provider_set_enabled(id: ProviderId, enabled: bool);
        data_commands::source_test(input: ProviderInput, existing_id: Option<ProviderId>);
        data_commands::source_refresh(playlist_id: PlaylistId);
        data_commands::source_cancel(playlist_id: PlaylistId);
        data_commands::source_progress();
        data_commands::series_load_episodes(id: SeriesId);
        data_commands::movie_load_info(id: MovieId);
        data_commands::library_channels(query: LibraryQuery);
        data_commands::library_movies(query: LibraryQuery);
        data_commands::library_series(query: LibraryQuery);
        data_commands::library_categories(kind: ContentKind, playlist_id: Option<PlaylistId>);
        data_commands::library_recent_channels(limit: Option<u32>);
        data_commands::discover_home();
        data_commands::discover_genre(id: String, offset: u32, limit: u32);
        data_commands::metadata_prioritize(targets: Vec<crate::metadata::MetaTarget>);
        data_commands::library_totals(playlist_id: Option<PlaylistId>);
        data_commands::library_variants(item: ItemRef);
        data_commands::library_movie_page(id: MovieId);
        data_commands::library_series_page(id: SeriesId);
        data_commands::episode_next(id: EpisodeId);
        data_commands::guide_now_next(channel_ids: Vec<i64>);
        data_commands::guide_grid(channel_ids: Vec<i64>, from_ms: f64, to_ms: f64);
        data_commands::guide_program(channel_id: i64, program_id: i64);
        data_commands::guide_refresh(playlist_id: PlaylistId);
        data_commands::favorite_toggle(target: FavoriteTarget);
        data_commands::progress_set(input: crate::data_commands::ProgressInput);
        data_commands::history_clear();
        data_commands::metadata_tmdb_configured();
        data_commands::metadata_tmdb_set_key(key: String);
        data_commands::metadata_tmdb_remove_key();
        data_commands::metadata_sources();
        data_commands::guide_sources_list();
        data_commands::guide_source_add(name: String, url: String);
        data_commands::guide_source_update(id: i64, patch: crate::catalog::guide::GuideSourcePatch);
        data_commands::guide_source_remove(id: i64);
        data_commands::guide_source_refresh(id: i64);
        data_commands::playlist_set_guide_offset(playlist_id: PlaylistId, minutes: i32);
        data_commands::guide_unmatched(limit: Option<u32>);
        data_commands::guide_channels_search(text: String, limit: Option<u32>);
        data_commands::epg_mapping_set(channel_id: i64, epg_channel: Option<String>);
        =>
        parental_set_pin(current: Option<String>, pin: String);
        parental_remove_pin(current: String);
        parental_unlock(pin: String);
        parental_lock();
        parental_set_categories(changes: Vec<crate::parental::CategoryLock>);
    }
}
