//! New versions of TUNR: looks for one, and installs it when the user says so.
//!
//! * Nothing is downloaded or installed without a click.
//! * The installer is signed with TUNR's own key (Settings' `pubkey` in
//!   `tauri.conf.json`); one that is not, or that is not the version announced,
//!   is refused before it runs. See `scripts/release/README.md`.
//! * Looking for an update asks the release address for one small file. No
//!   account, library or viewing information is sent.
//! * A build without a release address or key says so and never looks.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, State};
use tauri_plugin_updater::{Update, UpdaterExt};
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::media::recordings::CloseWarning;
use crate::state::AppState;

pub const UPDATE_EVENT: &str = "update://changed";
/// First look after the window is up, then this often while TUNR stays open.
const FIRST_LOOK: Duration = Duration::from_secs(20);
const LOOK_EVERY: Duration = Duration::from_secs(12 * 3600);
/// The small file that says which version is out must come quickly.
const LOOK_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum UpdatePhase {
    /// Not looked yet.
    #[default]
    Idle,
    Checking,
    /// TUNR is the latest version.
    UpToDate,
    Available,
    Downloading,
    /// Downloaded and checked; TUNR closes and the installer runs.
    Installing,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpdateView {
    /// This build knows where to look for updates.
    pub configured: bool,
    pub phase: UpdatePhase,
    /// The newer version, when there is one.
    pub version: Option<String>,
    pub notes: Option<String>,
    /// Downloaded so far, 0–100, when the size is known.
    pub percent: Option<u8>,
    /// Why the last attempt failed, in words for the user.
    pub error: Option<String>,
}

#[derive(Default)]
pub struct Updates {
    view: Mutex<UpdateView>,
    found: Mutex<Option<Update>>,
    /// One look or one installation at a time.
    busy: tokio::sync::Mutex<()>,
}

impl Updates {
    fn view(&self) -> UpdateView {
        self.view.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    fn change(&self, app: &AppHandle, f: impl FnOnce(&mut UpdateView)) {
        let next = {
            let mut v = self.view.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            f(&mut v);
            v.clone()
        };
        let _ = app.emit(UPDATE_EVENT, next);
    }
}

/// Whether the configuration says where updates are and whose signature they carry.
fn configured(updater: Option<&serde_json::Value>) -> bool {
    let text = |v: Option<&serde_json::Value>| v.and_then(|x| x.as_str()).is_some_and(|s| !s.trim().is_empty());
    updater.is_some_and(|c| text(c.get("pubkey")) && text(c.get("endpoints").and_then(|e| e.get(0))))
}

/// Starts looking in the background, when the user lets it.
pub fn start(app: &AppHandle) {
    let ready = configured(app.config().plugins.0.get("updater"));
    let updates = Updates::default();
    updates.view.lock().unwrap_or_else(std::sync::PoisonError::into_inner).configured = ready;
    app.manage(updates);
    if !ready {
        tracing::info!("this build has no update address");
        return;
    }
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(FIRST_LOOK).await;
        loop {
            let wanted = match app.try_state::<AppState>() {
                Some(s) => s.db.read(crate::settings::load).await.map(|s| s.check_updates).unwrap_or(false),
                None => false,
            };
            if wanted {
                // Quietly: being offline is not worth a message nobody asked for.
                if let Err(e) = look(&app).await {
                    tracing::info!("no update information: {e}");
                    app.state::<Updates>().change(&app, |v| v.error = None);
                }
            }
            tokio::time::sleep(LOOK_EVERY).await;
        }
    });
}

async fn look(app: &AppHandle) -> AppResult<()> {
    let updates = app.state::<Updates>();
    let Ok(_one) = updates.busy.try_lock() else { return Ok(()) };
    let before = updates.view().phase;
    updates.change(app, |v| {
        v.phase = UpdatePhase::Checking;
        v.error = None;
    });
    let found = match app.updater_builder().timeout(LOOK_TIMEOUT).build() {
        Ok(u) => u.check().await,
        Err(e) => Err(e),
    };
    match found {
        Ok(found) => {
            if let Some(u) = &found {
                tracing::info!(version = %u.version, "a newer version is available");
            }
            updates.change(app, |v| {
                v.phase = if found.is_some() { UpdatePhase::Available } else { UpdatePhase::UpToDate };
                v.version = found.as_ref().map(|u| u.version.clone());
                v.notes = found.as_ref().and_then(|u| u.body.clone()).filter(|n| !n.trim().is_empty());
            });
            *updates.found.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = found;
            Ok(())
        }
        Err(e) => {
            updates.change(app, |v| {
                // What was known before still holds.
                v.phase = if before == UpdatePhase::Checking { UpdatePhase::Idle } else { before };
                v.error = Some("TUNR could not check for updates. Check your internet connection and try again.".into());
            });
            Err(AppError::Internal(format!("update check: {e}")))
        }
    }
}

#[tauri::command]
pub fn update_state(updates: State<'_, Updates>) -> UpdateView {
    updates.view()
}

#[tauri::command]
pub async fn update_check(app: AppHandle) -> AppResult<UpdateView> {
    if app.state::<Updates>().view().configured {
        if let Err(e) = look(&app).await {
            tracing::warn!("{e}");
        }
    }
    Ok(app.state::<Updates>().view())
}

/// Downloads the newer version, closes TUNR and installs it; TUNR then opens
/// again by itself. Returns only when that does not happen: with what closing
/// would cost (a recording) unless `confirmed`, or after a failure (its
/// reason is in the state).
#[tauri::command]
pub async fn update_install(app: AppHandle, confirmed: bool) -> AppResult<Option<CloseWarning>> {
    let updates = app.state::<Updates>();
    let Ok(_one) = updates.busy.try_lock() else { return Ok(None) };
    let found = updates.found.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
    let Some(update) = found else { return Err(AppError::InvalidInput("there is no update to install".into())) };
    if !confirmed {
        if let Some(w) = crate::desktop::close_cost(&app).await {
            return Ok(Some(w));
        }
    }
    updates.change(&app, |v| {
        v.phase = UpdatePhase::Downloading;
        v.percent = Some(0);
        v.error = None;
    });
    let failed = |message: &str, e: &dyn std::fmt::Display| {
        tracing::error!("update not installed: {e}");
        updates.change(&app, |v| {
            v.phase = UpdatePhase::Available;
            v.percent = None;
            v.error = Some(message.to_owned());
        });
    };
    let (mut got, mut shown) = (0u64, 0u8);
    let bytes = update
        .download(
            |n, total| {
                got += n as u64;
                let percent = total.filter(|t| *t > 0).map(|t| (got * 100 / t).min(100) as u8);
                if percent.is_some_and(|p| p != shown) {
                    shown = percent.unwrap_or(0);
                    updates.change(&app, |v| v.percent = percent);
                }
            },
            || {},
        )
        .await;
    let bytes = match bytes {
        Ok(b) => b,
        Err(e) => {
            use tauri_plugin_updater::Error as E;
            let refused = !matches!(e, E::Reqwest(_) | E::Network(_) | E::Io(_));
            failed(
                if refused {
                    "The update could not be verified as coming from TUNR, so it was not installed."
                } else {
                    "The update could not be downloaded. Check your internet connection and try again."
                },
                &e,
            );
            return Ok(None);
        }
    };
    // A recording may have started during the download.
    if !confirmed {
        if let Some(w) = crate::desktop::close_cost(&app).await {
            updates.change(&app, |v| {
                v.phase = UpdatePhase::Available;
                v.percent = None;
            });
            return Ok(Some(w));
        }
    }
    updates.change(&app, |v| {
        v.phase = UpdatePhase::Installing;
        v.percent = None;
    });
    tracing::info!(version = %update.version, "installing an update");
    let closed = std::sync::Arc::new(AtomicBool::new(false));
    let result = {
        let (app, closed) = (app.clone(), std::sync::Arc::clone(&closed));
        tokio::task::spawn_blocking(move || {
            close_down(&app);
            closed.store(true, Ordering::SeqCst);
            // Checks the signature again, starts the installer and ends this process.
            update.install(bytes)
        })
        .await
    };
    let e = match result {
        Ok(Ok(())) => return Ok(None),
        Ok(Err(e)) => e.to_string(),
        Err(e) => e.to_string(),
    };
    failed("The update could not be installed. Try again, or download TUNR from its website.", &e);
    if closed.load(Ordering::SeqCst) {
        // Playback and recordings are already shut down: start afresh.
        crate::desktop::release();
        app.restart();
    }
    Ok(None)
}

/// Stops what is running, as closing the window does, and waits for it.
fn close_down(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else { return };
    state.jobs.cancel_all();
    state.media.shutdown();
    let (done, wait) = std::sync::mpsc::channel();
    let handle = app.clone();
    // The player must stop on the main thread.
    let _ = app.run_on_main_thread(move || {
        if let Some(s) = handle.try_state::<AppState>() {
            s.multiview.close(&handle);
            s.playback.shutdown();
        }
        let _ = done.send(());
    });
    let _ = wait.recv_timeout(Duration::from_secs(5));
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_build_without_an_address_or_a_key_never_looks() {
        assert!(!configured(None));
        assert!(!configured(Some(&json!({"pubkey": "", "endpoints": []}))));
        assert!(!configured(Some(&json!({"pubkey": "k", "endpoints": []}))));
        assert!(!configured(Some(&json!({"pubkey": " ", "endpoints": ["https://x/latest.json"]}))));
        assert!(configured(Some(&json!({"pubkey": "k", "endpoints": ["https://x/latest.json"]}))));
    }

    /// Without this, an old signed TUNR could be passed off as a new one, and
    /// it can only be relied on when every release since the first had it.
    #[test]
    fn updates_must_be_signed_for_their_version_and_travel_over_https() {
        let conf: serde_json::Value = serde_json::from_str(include_str!("../tauri.conf.json")).unwrap();
        let u = &conf["plugins"]["updater"];
        assert_eq!(u["requireSignedVersion"], true);
        for danger in ["dangerousInsecureTransportProtocol", "dangerousAcceptInvalidCerts", "dangerousAcceptInvalidHostnames", "allowDowngrades"] {
            assert!(u.get(danger).is_none(), "{danger}");
        }
        for e in u["endpoints"].as_array().unwrap() {
            assert!(e.as_str().unwrap().starts_with("https://"), "{e}");
        }
    }
}
