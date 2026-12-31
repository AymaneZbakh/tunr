//! TUNR desktop backend.
//!
//! Startup order, all before the window is shown: resolve app directories →
//! logging → open database + run migrations → load settings → register state.
//! Any failure shows a native error box and exits instead of opening a
//! half-initialised window.

pub mod backup;
pub mod cache;
pub mod cast;
pub mod catalog;
mod commands;
pub mod connections;
mod data_commands;
mod personal_commands;
pub mod db;
pub mod desktop;
pub mod diagnostics;
#[cfg(target_os = "ios")]
mod engine;
pub mod error;
pub mod ids;
pub mod images;
pub mod jobs;
pub mod logging;
pub mod media;
mod media_commands;
pub mod metadata;
pub mod net;
pub mod parental;
pub mod playback;
pub mod secrets;
#[cfg(test)]
mod service_tests;
pub mod settings;
pub mod sources;
pub mod state;
pub mod testkit;
pub mod update;
pub mod userdata;

use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager, WindowEvent};

use crate::error::{AppError, AppResult};
use crate::state::{AppPaths, AppState};

/// When the process started its setup (startup timings in the log).
pub(crate) static STARTED: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();

/// `log` is the caller's, so that it is still open to record why this failed.
fn startup(app: &AppHandle, log: &mut Option<tracing_appender::non_blocking::WorkerGuard>) -> AppResult<AppState> {
    // Development builds can run on another data folder (profiling a copy of a
    // library without touching the real one). Release builds ignore it.
    let dev_dir = std::env::var_os("TUNR_DATA_DIR").filter(|_| cfg!(debug_assertions)).map(std::path::PathBuf::from);
    let data_dir = match &dev_dir {
        Some(d) => d.clone(),
        None => app.path().app_data_dir().map_err(|e| AppError::Internal(format!("app data dir: {e}")))?,
    };
    let shown = app.clone();
    if !desktop::claim(&data_dir, move || desktop::show_main(&shown)) {
        // The copy already running shows its window instead.
        std::process::exit(0);
    }
    let log_dir = match &dev_dir {
        Some(d) => d.join("logs"),
        // Where the Files app shows it: there is no other way to a log on a phone.
        None if cfg!(target_os = "ios") => {
            app.path().document_dir().map_err(|e| AppError::Internal(format!("documents dir: {e}")))?.join("logs")
        }
        None => app.path().app_log_dir().map_err(|e| AppError::Internal(format!("app log dir: {e}")))?,
    };
    // Subtitles added to what played last time are of no use now.
    playback::subtitles::clear(&data_dir.join("subtitles"));
    let db_path = data_dir.join("tunr.db");

    match logging::init(&log_dir) {
        Ok(g) => *log = Some(g),
        Err(e) => eprintln!("TUNR: file logging disabled: {e}"),
    }
    tracing::info!(version = env!("CARGO_PKG_VERSION"), "TUNR starting");

    // A restore chosen in the last session replaces the library before it opens.
    match backup::apply_pending(&data_dir, &db_path) {
        Ok(true) => tracing::info!("library restored from a backup"),
        Ok(false) => {}
        Err(e) => tracing::error!("could not restore the library from a backup: {e}"),
    }
    let db = db::Database::open(&db_path)?;
    let settings = db.with_conn(|c| settings::load(c))?;
    tracing::info!(?settings, "settings loaded");

    let jobs = jobs::JobService::new(db.clone(), 3);
    // Housekeeping: never a reason not to open.
    let interrupted = jobs.recover().unwrap_or_else(|e| {
        tracing::error!("could not tidy up jobs from the previous session: {e}");
        0
    });
    if interrupted > 0 {
        tracing::warn!(interrupted, "marked jobs from the previous session as interrupted");
    }
    register_maintenance(&jobs);

    // Tests of the running app (app-tests/) keep their logins to themselves: they
    // neither see nor leave anything in the system's store. Release builds ignore it.
    let in_memory = cfg!(debug_assertions) && std::env::var_os("TUNR_VAULT").is_some_and(|v| v == "memory");
    let vault: Arc<dyn connections::SecretVault> =
        if in_memory { Arc::new(connections::MemoryVault::default()) } else { Arc::new(secrets::SecretStore::default()) };
    // Locked categories stay hidden from every start until the PIN is entered.
    db.with_conn(|c| parental::on_startup(c, vault.as_ref()))?;
    let sources = sources::service::SourceService::new(db.clone(), Arc::clone(&vault))?;
    // Tidying up after an import that was cut short; the library opens without it too.
    let recovered = sources.recover().unwrap_or_else(|e| {
        tracing::error!("could not clean up an interrupted import: {e}");
        0
    });
    if recovered > 0 {
        tracing::warn!(recovered, "cleaned up imports interrupted by the previous session");
    }
    // Films imported before copies were joined (once; see `catalog::merge`).
    {
        let (db, app) = (db.clone(), app.clone());
        tauri::async_runtime::spawn_blocking(move || {
            // On its own connection: the library stays usable meanwhile.
            let merged = match db.import_connection() {
                Ok(Some(mut c)) => catalog::merge::merge_existing(&mut c),
                Ok(None) => db.with_conn(catalog::merge::merge_existing),
                Err(e) => Err(e),
            };
            match merged {
                Ok(true) => drop(app.emit("catalog://changed", ())),
                Ok(false) => {}
                Err(e) => tracing::warn!("could not join copies of the same film: {e}"),
            }
        });
    }
    // Finish deleting sources removed before the app last closed.
    connections::spawn_purge(db.clone());
    // Never from a development copy on another data folder: it would take the
    // logins of the user's own library, in the same store, for leftovers.
    if dev_dir.is_none() || in_memory {
        let (db, vault, data_dir) = (db.clone(), Arc::clone(&vault), data_dir.clone());
        tauri::async_runtime::spawn(async move {
            // Off the critical path.
            tokio::time::sleep(std::time::Duration::from_secs(20)).await;
            match db.call(move |c| connections::forget_unused_logins(c, vault.as_ref(), &data_dir)).await {
                Ok(0) => {}
                Ok(n) => tracing::info!(n, "deleted logins of sources that are gone"),
                Err(e) => tracing::warn!("kept all logins, could not tell which are unused: {e}"),
            }
        });
    }
    {
        let svc = Arc::clone(&sources);
        jobs.register(sources::service::IMPORT_JOB, move |ctx| Arc::clone(&svc).run_job(ctx));
        let svc = Arc::clone(&sources);
        jobs.register(sources::guide::GUIDE_JOB, move |ctx| Arc::clone(&svc).run_guide_job(ctx));
        let svc = Arc::clone(&sources);
        jobs.register(sources::guide::CUSTOM_GUIDE_JOB, move |ctx| Arc::clone(&svc).run_custom_guide_job(ctx));
    }
    let metadata = metadata::enrich::MetadataService::new(db.clone(), metadata::enrich::Endpoints::default())?;
    // The user's TMDB key, if they added one, from the credential store.
    match vault.get(metadata::tmdb::VAULT_ACCOUNT) {
        Ok(key) => metadata.set_tmdb_key(key),
        Err(e) => tracing::warn!("TMDB key not read from the credential store: {e}"),
    }
    let meta_emitter = app.clone();
    metadata.set_emitter(Arc::new(move |target| {
        let _ = meta_emitter.emit("metadata://updated", target);
    }));
    // Idle unless the user turned online metadata on.
    tauri::async_runtime::spawn(Arc::clone(&metadata).run(tokio_util::sync::CancellationToken::new()));
    let guide_emitter = app.clone();
    sources.set_guide_emitter(Arc::new(move |p| {
        let _ = guide_emitter.emit("sources://guide", p);
    }));
    let progress_emitter = app.clone();
    sources.set_emitter(Arc::new(move |p| {
        let _ = progress_emitter.emit("sources://progress", p);
    }));
    let emitter = app.clone();
    jobs.set_listener(Arc::new(move |job| {
        let _ = emitter.emit("jobs://updated", job);
    }));
    jobs.start();
    // Cached startup: the interface reads the local catalog right away; stale
    // sources refresh in the background once the window is up.
    tauri::async_runtime::spawn(Arc::clone(&sources).background_refresh(
        Arc::clone(&jobs),
        std::time::Duration::from_secs(15),
        std::time::Duration::from_secs(30 * 60),
        tokio_util::sync::CancellationToken::new(),
    ));
    let scheduler = Arc::clone(&jobs);
    tauri::async_runtime::spawn(async move {
        // Recurring housekeeping; first runs shortly after startup, off the critical path.
        for (kind, every, first) in [("maintenance.cache_purge", 6 * 3600, 120), ("maintenance.epg_prune", 24 * 3600, 300)] {
            if let Err(e) = scheduler.schedule_every(kind, every, first).await {
                tracing::warn!("could not schedule {kind}: {e}");
            }
        }
    });

    // Recordings and downloads: VideosTUNR unless the user picks folders.
    let media_root = std::env::var_os("USERPROFILE")
        .map(|h| std::path::PathBuf::from(h).join("Videos").join("TUNR"))
        .unwrap_or_else(|| data_dir.join("Media"));
    let media = media::MediaService::new(db.clone(), Arc::clone(&sources), media_root)?;
    let (downloads, recordings) = media.recover().unwrap_or_else(|e| {
        tracing::error!("could not resume downloads and recordings from the previous session: {e}");
        (0, 0)
    });
    if downloads + recordings > 0 {
        tracing::warn!(downloads, recordings, "resumed media jobs from the previous session");
    }
    let media_emitter = app.clone();
    media.set_emitter(Arc::new(move |topic| {
        let _ = media_emitter.emit("media://changed", topic);
    }));
    let watcher = app.clone();
    media.set_watching(Arc::new(move || {
        watcher.try_state::<AppState>().is_some_and(|s| {
            let p = s.playback.state();
            s.cast.active() || !matches!(p.phase, playback::control::Phase::Idle | playback::control::Phase::Ended | playback::control::Phase::Failed)
        })
    }));
    tauri::async_runtime::spawn(Arc::clone(&media).run());

    let cast = cast::CastService::default();
    let cast_emitter = app.clone();
    cast.set_emitter(Arc::new(move |s| {
        let _ = cast_emitter.emit(cast::CAST_EVENT, s);
    }));

    // Posters and logos, served to the interface from disk (see `images`).
    let images = Arc::new(images::ImageCache::new(data_dir.join("images"), net::builder(), sources.hosts())?);
    {
        // Learn where the sources are, so their home-network artwork loads.
        let sources = Arc::clone(&sources);
        tauri::async_runtime::spawn(async move { sources.learn_hosts().await });
    }
    {
        let images = Arc::clone(&images);
        tauri::async_runtime::spawn_blocking(move || images.prune());
    }

    Ok(AppState {
        db,
        images,
        parental: parental::Attempts::default(),
        playback: playback::PlaybackManager::default(),
        jobs,
        sources,
        metadata,
        media,
        multiview: media::multiview::MultiView::default(),
        cast,
        vault,
        paths: AppPaths { data_dir, log_dir, db_path },
        _log_guard: log.take(),
    })
}

/// What the person can do about a start that failed, in plain words.
fn startup_advice(e: &AppError) -> &'static str {
    let text = e.to_string().to_lowercase();
    // SQLite's words, and Windows' code for a full disk.
    let full = text.contains("disk is full") || text.contains("os error 112");
    if full {
        "The disk is full. Free some space, then open TUNR again."
    } else if text.contains("newer than this build") {
        "Your library was last opened by a newer version of TUNR. Install the latest version, then open it again."
    } else if text.contains("is locked") {
        "Another program is using TUNR's library. Close other copies of TUNR, wait a moment, then open it again."
    } else if text.contains("malformed") || text.contains("not a database") {
        "TUNR's library file is damaged. Do not delete anything: contact support."
    } else {
        "Restart your computer, then open TUNR again. If it keeps happening, contact support."
    }
}

/// The message for a start that failed: what to do, why, and where the log is.
fn startup_message(e: &AppError, log_dir: Option<&std::path::Path>) -> String {
    let mut message = format!("{}\n\nReason: {}", startup_advice(e), logging::redact(&e.to_string()));
    if let Some(dir) = log_dir {
        message.push_str(&format!("\n\nLog files: {}", dir.display()));
    }
    message
}

/// Shows `message` and ends the app. `log` is closed first, which writes out
/// what it still holds: leaving the process does not.
fn fatal(message: &str, log: Option<tracing_appender::non_blocking::WorkerGuard>) -> ! {
    drop(log);
    eprintln!("TUNR fatal error: {message}");
    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MessageBoxW, MB_ICONERROR, MB_OK};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(message), wide("TUNR could not start"));
        // SAFETY: both buffers are NUL-terminated and outlive the call.
        unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR) };
    }
    std::process::exit(1);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_updater::Builder::new().build())
        // Remote artwork goes through the local cache: the page itself never
        // contacts provider hosts (see the CSP in tauri.conf.json).
        .register_asynchronous_uri_scheme_protocol("img", |ctx, request, responder| {
            let app = ctx.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                let respond = |status: u16, kind: &str, body: Vec<u8>| {
                    let r = tauri::http::Response::builder()
                        .status(status)
                        .header("Content-Type", kind)
                        .header("Cache-Control", "max-age=604800, immutable")
                        .header("X-Content-Type-Options", "nosniff")
                        .header("Access-Control-Allow-Origin", "*")
                        .body(body);
                    r.unwrap_or_else(|_| tauri::http::Response::new(Vec::new()))
                };
                let Some(state) = app.try_state::<AppState>() else {
                    return responder.respond(respond(503, "text/plain", Vec::new()));
                };
                let Some(url) = images::url_from_request_path(request.uri().path()) else {
                    return responder.respond(respond(400, "text/plain", Vec::new()));
                };
                match state.images.get(&url).await {
                    Ok(img) => responder.respond(respond(200, &img.content_type, img.bytes)),
                    Err(images::Miss::Refused) => responder.respond(respond(400, "text/plain", Vec::new())),
                    Err(images::Miss::Unavailable) => responder.respond(respond(404, "text/plain", Vec::new())),
                }
            });
        })
        // The main page loading again (reload, web view recovery) leaves no
        // picture or player controls behind from the page before.
        .on_page_load(|webview, payload| {
            // The test on a simulated iPhone (scripts/ios) drives the page with a
            // script: there is no other way in. Not in the app people install.
            #[cfg(all(target_os = "ios", debug_assertions))]
            if payload.event() == tauri::webview::PageLoadEvent::Finished {
                if let Some(script) = std::env::var("TUNR_TEST_SCRIPT").ok().and_then(|p| std::fs::read_to_string(p).ok()) {
                    let _ = webview.eval(script);
                }
            }
            if webview.label() != "main" || payload.event() != tauri::webview::PageLoadEvent::Started {
                return;
            }
            let app = webview.app_handle().clone();
            tauri::async_runtime::spawn(async move {
                if let Some(state) = app.try_state::<AppState>() {
                    state.playback.page_reloaded(&app).await;
                }
            });
        })
        .setup(|app| {
            let started = *STARTED.get_or_init(std::time::Instant::now);
            let handle = app.handle().clone();
            playback::pip_on_leave(Box::new(move || {
                playback::leave_pip(&handle);
            }));
            let mut log = None;
            match startup(app.handle(), &mut log) {
                Ok(state) => {
                    app.manage(state);
                    update::start(app.handle());
                    tracing::info!(ms = started.elapsed().as_millis() as u64, "backend ready");
                }
                Err(e) => {
                    tracing::error!("could not start: {}", logging::redact(&e.to_string()));
                    let dir = log.as_ref().and_then(|_| app.path().app_log_dir().ok());
                    fatal(&startup_message(&e, dir.as_deref()), log)
                }
            }
            if let Some(window) = app.get_webview_window("main") {
                window.show()?;
            }
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            update::update_state,
            update::update_check,
            update::update_install,
            commands::app_ping,
            commands::app_rendered,
            desktop::app_close_answer,
            personal_commands::home_view,
            personal_commands::search_all,
            personal_commands::search_recent,
            personal_commands::search_remember,
            personal_commands::search_forget,
            personal_commands::folders_list,
            personal_commands::folder_create,
            personal_commands::folder_rename,
            personal_commands::folder_delete,
            personal_commands::folders_reorder,
            personal_commands::folder_set,
            personal_commands::folder_items,
            personal_commands::favorite_folders_of,
            personal_commands::watched_list,
            personal_commands::history_forget,
            personal_commands::history_clear_kind,
            personal_commands::progress_mark,
            personal_commands::progress_clear,
            personal_commands::ui_state_get,
            personal_commands::ui_state_set,
            personal_commands::storage_info,
            personal_commands::storage_clear_cache,
            personal_commands::storage_clear_images,
            personal_commands::backup_list,
            personal_commands::backup_create,
            personal_commands::backup_delete,
            personal_commands::backup_restore,
            personal_commands::parental_status,
            personal_commands::parental_set_pin,
            personal_commands::parental_remove_pin,
            personal_commands::parental_unlock,
            personal_commands::parental_lock,
            personal_commands::parental_categories,
            personal_commands::parental_set_categories,
            personal_commands::group_kinds_list,
            personal_commands::group_kind_set,
            personal_commands::storage_compact,
            personal_commands::search_rebuild,
            commands::settings_get,
            commands::settings_update,
            commands::diagnostics_get,
            data_commands::job_cancel,
            data_commands::jobs_list,
            data_commands::job_run,
            data_commands::db_integrity_check,
            data_commands::providers_list,
            data_commands::provider_create,
            data_commands::provider_update,
            data_commands::provider_remove,
            data_commands::provider_set_default,
            data_commands::provider_set_enabled,
            data_commands::source_test,
            data_commands::source_refresh,
            data_commands::source_cancel,
            data_commands::source_progress,
            data_commands::guide_refresh,
            data_commands::guide_cancel,
            data_commands::guide_progress,
            data_commands::series_load_episodes,
            data_commands::movie_load_info,
            data_commands::catalog_categories,
            data_commands::catalog_channels,
            data_commands::catalog_movies,
            data_commands::catalog_series,
            data_commands::catalog_series_detail,
            data_commands::catalog_movie_detail,
            data_commands::catalog_episode_variant,
            data_commands::catalog_search,
            data_commands::library_channels,
            data_commands::library_movies,
            data_commands::library_series,
            data_commands::library_categories,
            data_commands::library_totals,
            data_commands::library_variants,
            data_commands::library_movie_detail,
            data_commands::discover_home,
            data_commands::discover_genre,
            data_commands::metadata_sources,
            data_commands::metadata_tmdb_configured,
            data_commands::about_open_licenses,
            data_commands::pick_playlist_file,
            data_commands::metadata_tmdb_set_key,
            data_commands::metadata_tmdb_remove_key,
            data_commands::metadata_prioritize,
            data_commands::metadata_confirm,
            data_commands::metadata_reject,
            data_commands::metadata_correct,
            data_commands::metadata_lookup_again,
            data_commands::metadata_open_source,
            data_commands::library_movie_page,
            data_commands::library_series_page,
            data_commands::episode_next,
            data_commands::library_continue,
            data_commands::library_search,
            data_commands::epg_programs,
            data_commands::guide_grid,
            data_commands::guide_now_next,
            data_commands::guide_program,
            data_commands::guide_show_info,
            data_commands::reminder_toggle,
            data_commands::reminders_list,
            data_commands::reminder_remove,
            data_commands::library_recent_channels,
            data_commands::library_channels_by_id,
            data_commands::favorites_reorder,
            data_commands::guide_sources_list,
            data_commands::guide_source_add,
            data_commands::guide_source_update,
            data_commands::guide_source_remove,
            data_commands::guide_source_refresh,
            data_commands::playlist_set_guide_offset,
            data_commands::guide_channels_search,
            data_commands::guide_unmatched,
            data_commands::epg_mapping_set,
            data_commands::favorite_toggle,
            data_commands::favorites_list,
            data_commands::progress_set,
            data_commands::continue_watching,
            data_commands::history_list,
            data_commands::history_clear,
            commands::player_attach,
            commands::player_set_bounds,
            commands::cast_discover,
            commands::cast_start,
            commands::cast_command,
            commands::cast_state,
            commands::cast_wireless_display,
            commands::player_set_fill,
            commands::player_add_subtitle,
            commands::player_add_subtitle_url,
            commands::player_ease,
            commands::player_set_pip,
            commands::player_pip_drag,
            commands::player_set_dock,
            commands::player_load,
            commands::player_load_test_pattern,
            commands::player_command,
            commands::player_state,
            commands::player_play,
            commands::player_play_item,
            commands::player_diagnose,
            media_commands::media_settings_get,
            media_commands::media_settings_set,
            media_commands::media_sources,
            media_commands::media_source_set,
            media_commands::media_connections,
            media_commands::downloads_list,
            media_commands::download_add,
            media_commands::download_of,
            media_commands::download_pause,
            media_commands::download_resume,
            media_commands::download_cancel,
            media_commands::download_remove,
            media_commands::recordings_list,
            media_commands::recordings_planned,
            media_commands::recording_schedule,
            media_commands::recording_now,
            media_commands::recording_stop,
            media_commands::recording_remove,
            media_commands::media_play_file,
            media_commands::media_reveal,
            media_commands::catchup_play,
            media_commands::multiview_state,
            media_commands::multiview_set,
            media_commands::multiview_bounds,
            media_commands::multiview_audio,
            media_commands::multiview_clear,
            media_commands::multiview_close,
        ])
        .on_window_event(|window, event| {
            if window.label() == playback::OVERLAY_LABEL {
                // Alt+F4 on the player's controls must not take them away: it
                // leaves picture-in-picture, or closes the app they belong to.
                if let WindowEvent::CloseRequested { api, .. } = event {
                    api.prevent_close();
                    if !playback::leave_pip(window.app_handle()) {
                        if let Some(main) = window.app_handle().get_webview_window("main") {
                            let _ = main.close();
                        }
                    }
                }
                return;
            }
            if window.label() != "main" {
                return;
            }
            let Some(state) = window.try_state::<AppState>() else { return };
            match event {
                WindowEvent::CloseRequested { api, .. } if !desktop::closing() => {
                    api.prevent_close();
                    desktop::check_close(window.app_handle());
                }
                WindowEvent::Moved(_) => state.playback.reposition_overlay(window.app_handle()),
                WindowEvent::Resized(size) => state.playback.follow_main_resize(window.app_handle(), *size),
                WindowEvent::CloseRequested { .. } | WindowEvent::Destroyed => {
                    state.cast.end(cast::CastPhase::Stopped);
                    state.jobs.cancel_all();
                    state.media.shutdown();
                    state.multiview.close(window.app_handle());
                    state.playback.shutdown();
                    if let Some(overlay) = window.app_handle().get_webview_window(playback::OVERLAY_LABEL) {
                        let _ = overlay.destroy();
                    }
                }
                _ => {}
            }
        })
        .run(tauri::generate_context!())
        .unwrap_or_else(|e| fatal(&logging::redact(&format!("runtime error: {e}")), None));
}

/// Built-in housekeeping jobs.
fn register_maintenance(jobs: &jobs::JobService) {
    jobs.register("maintenance.integrity_check", |ctx: jobs::JobContext| async move {
        ctx.progress(None, "Checking database integrity").await?;
        let report = ctx.db.call(|c| db::integrity_check(c)).await?;
        if report.ok {
            Ok(Some(format!("Database healthy ({} KB)", report.size_bytes / 1024)))
        } else {
            Err(AppError::Internal(format!(
                "integrity problems: {} structural, {} foreign-key, search index {}",
                report.integrity.iter().filter(|l| *l != "ok").count(),
                report.foreign_key_violations.len(),
                if report.search_index_ok && report.search_index_orphans == 0 { "ok" } else { "needs rebuild" }
            )))
        }
    });
    jobs.register("maintenance.cache_purge", |ctx: jobs::JobContext| async move {
        let n = ctx.db.call(|c| cache::purge_expired(c)).await?;
        Ok(Some(format!("Removed {n} expired cache entries")))
    });
    jobs.register("maintenance.epg_prune", |ctx: jobs::JobContext| async move {
        // Past programmes stay as long as some channel can replay them (two days at least, two weeks at most).
        let days = ctx.db.read(|c| catalog::epg::past_days(c, 2)).await?;
        let cutoff = media::now_ms() - days * 86_400_000;
        let n = ctx.db.call(move |c| catalog::epg::prune_before(c, cutoff)).await?;
        Ok(Some(format!("Removed {n} old guide entries")))
    });
    jobs.register("maintenance.rebuild_search", |ctx: jobs::JobContext| async move {
        ctx.progress(None, "Rebuilding search index").await?;
        ctx.db.call(db::rebuild_search_index).await?;
        Ok(Some("Search index rebuilt".into()))
    });
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    #[test]
    fn a_failed_start_says_what_to_do_why_and_where_the_log_is() {
        let full = AppError::Io(std::io::Error::from_raw_os_error(112));
        assert!(startup_advice(&full).contains("Free some space"));
        let in_update = AppError::Migration("0019_x failed: database or disk is full".into());
        assert!(startup_advice(&in_update).contains("Free some space"));
        let newer = AppError::Migration("database schema v20 is newer than this build supports (v19); refusing to open it".into());
        assert!(startup_advice(&newer).contains("latest version"));

        let e = AppError::Playback("http://bob:hunter2@example.com/live/bob/hunter2/1.ts".into());
        let message = startup_message(&e, Some(std::path::Path::new("C:/logs")));
        assert!(message.contains("Reason: playback error") && message.ends_with("Log files: C:/logs"), "{message}");
        assert!(!message.contains("hunter2"), "secret leaked: {message}");
    }
}
