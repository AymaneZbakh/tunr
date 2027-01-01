//! Stage 10: recordings, downloads, catch-up and multi-view.
//!
//! Saving is opt-in per source (`providers.allow_saving`): the user states
//! that their subscription lets them keep its content. Nothing is saved from
//! a source without it, nothing encrypted is saved, and every stream counts
//! against the source's connection limit through the [`broker::Broker`].
//!
//! Work runs on tokio tasks owned by [`MediaService`], never on the UI
//! path. Jobs live in the database, so they survive restarts: interrupted
//! downloads resume from their partial file, interrupted recordings continue
//! into the same file while their window lasts.

pub mod broker;
pub mod catchup;
pub mod downloads;
pub mod fetch;
pub mod multiview;
pub mod recordings;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::catalog::library::{ItemKind, ItemRef};
use crate::catalog::query::PlayableRef;
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::sources::service::SourceService;

const SETTINGS_KEY: &str = "media";
/// Below this, recordings stop (keeping what they have) and nothing new starts.
pub const MIN_FREE_BYTES: u64 = 500 * 1024 * 1024;
/// Room kept free on top of a download's size.
pub const DOWNLOAD_HEADROOM: u64 = 256 * 1024 * 1024;

pub fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/* --------------------------------------------------------------- settings */

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct MediaSettings {
    /// Folder for downloads; None: the default under Videos.
    pub download_dir: Option<String>,
    /// Folder for recordings; None: the default under Videos.
    pub recording_dir: Option<String>,
    /// Minutes recorded before a programme starts and after it ends.
    pub pad_before_min: u32,
    pub pad_after_min: u32,
    /// Length of "Record now" when the guide has nothing for the channel.
    pub record_minutes: u32,
    /// Downloads running at once (1–3).
    pub max_downloads: u32,
    /// Most channels in multi-view (2–4).
    pub multiview_max: u32,
}

impl Default for MediaSettings {
    fn default() -> Self {
        Self { download_dir: None, recording_dir: None, pad_before_min: 2, pad_after_min: 5, record_minutes: 60, max_downloads: 2, multiview_max: 4 }
    }
}

impl MediaSettings {
    fn clamped(mut self) -> Self {
        self.pad_before_min = self.pad_before_min.min(60);
        self.pad_after_min = self.pad_after_min.min(120);
        self.record_minutes = self.record_minutes.clamp(5, 360);
        self.max_downloads = self.max_downloads.clamp(1, 3);
        self.multiview_max = self.multiview_max.clamp(2, 4);
        let tidy = |d: Option<String>| d.map(|d| d.trim().to_owned()).filter(|d| !d.is_empty());
        self.download_dir = tidy(self.download_dir);
        self.recording_dir = tidy(self.recording_dir);
        self
    }
}

pub fn load_settings(conn: &Connection) -> AppResult<MediaSettings> {
    let raw: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?1", [SETTINGS_KEY], |r| r.get(0)).optional()?;
    Ok(raw.and_then(|r| serde_json::from_str::<MediaSettings>(&r).ok()).unwrap_or_default().clamped())
}

pub fn save_settings(conn: &Connection, s: &MediaSettings) -> AppResult<MediaSettings> {
    let s = s.clone().clamped();
    conn.execute(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, unixepoch())
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![SETTINGS_KEY, serde_json::to_string(&s)?],
    )?;
    Ok(s)
}

/// Checks that `dir` is a folder TUNR can write to, creating it if needed.
pub fn check_folder(dir: &Path) -> AppResult<()> {
    if !dir.is_absolute() {
        return Err(AppError::InvalidInput("Enter a full folder path, such as D:\\Videos\\TUNR".into()));
    }
    std::fs::create_dir_all(dir).map_err(|e| AppError::InvalidInput(format!("TUNR cannot create that folder: {e}")))?;
    let probe = dir.join(format!(".tunr-write-test-{}", uuid::Uuid::new_v4()));
    std::fs::write(&probe, b"ok").map_err(|e| AppError::InvalidInput(format!("TUNR cannot write to that folder: {e}")))?;
    let _ = std::fs::remove_file(&probe);
    Ok(())
}

/* -------------------------------------------------- permission and limits */

/// Saving settings for one source, shown in Settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourceSaving {
    pub provider_id: String,
    pub name: String,
    pub kind: String,
    pub allow_saving: bool,
    /// The limit the user set, if any.
    pub max_connections: Option<u32>,
    /// What the account reports (Xtream), if known.
    pub reported_connections: Option<u32>,
}

pub fn source_saving(conn: &Connection) -> AppResult<Vec<SourceSaving>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, kind, allow_saving, max_connections, reported_connections FROM providers WHERE removing = 0 ORDER BY position, created_at",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(SourceSaving {
            provider_id: r.get(0)?,
            name: r.get(1)?,
            kind: r.get(2)?,
            allow_saving: r.get(3)?,
            max_connections: r.get(4)?,
            reported_connections: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn set_source_saving(conn: &Connection, provider: &str, allow: bool, max_connections: Option<u32>) -> AppResult<()> {
    if max_connections.is_some_and(|m| !(1..=50).contains(&m)) {
        return Err(AppError::InvalidInput("the connection limit must be between 1 and 50".into()));
    }
    let n = conn.execute(
        "UPDATE providers SET allow_saving = ?2, max_connections = ?3, updated_at = unixepoch() WHERE id = ?1",
        params![provider, allow, max_connections],
    )?;
    if n == 0 {
        return Err(AppError::InvalidInput("unknown source".into()));
    }
    Ok(())
}

/// The source's connection limit: the user's, else the account's (0 or
/// missing: unknown, not enforced).
pub fn connection_limit(conn: &Connection, provider: &str) -> AppResult<Option<u32>> {
    Ok(conn
        .query_row(
            "SELECT coalesce(max_connections, nullif(reported_connections, 0)) FROM providers WHERE id = ?1",
            [provider],
            |r| r.get::<_, Option<u32>>(0),
        )
        .optional()?
        .flatten())
}

pub fn provider_of_playlist(conn: &Connection, playlist: &str) -> AppResult<String> {
    conn.query_row("SELECT provider_id FROM playlists WHERE id = ?1", [playlist], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::InvalidInput("unknown playlist".into()))
}

pub const SAVING_OFF: &str =
    "Saving is off for the sources that offer this. If your subscription allows it, turn on saving for the source in Settings → Recordings.";

/// The item's versions TUNR may save (enabled sources with saving allowed),
/// best first, with their source. Only those in `language` when it is offered,
/// starting with the ones in `quality`.
pub fn saving_variants(conn: &Connection, item: ItemRef, language: Option<&str>, quality: Option<&str>) -> AppResult<Vec<(PlayableRef, String)>> {
    use crate::ids::{ChannelVariantId, EpisodeVariantId, MovieVariantId};
    let mut allowed: HashMap<String, String> = HashMap::new();
    let mut stmt = conn.prepare(
        "SELECT p.id, pr.id FROM playlists p JOIN providers pr ON pr.id = p.provider_id WHERE pr.allow_saving = 1 AND pr.enabled = 1",
    )?;
    for row in stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))? {
        let (p, pr) = row?;
        allowed.insert(p, pr);
    }
    if allowed.is_empty() {
        return Ok(Vec::new());
    }
    let mut versions = crate::catalog::library::variants(conn, item)?;
    if language.is_some() && versions.iter().any(|v| v.language.as_deref() == language) {
        versions.retain(|v| v.language.as_deref() == language);
    }
    if quality.is_some() {
        versions.sort_by_key(|v| v.quality.as_deref() != quality);
    }
    let out = versions
        .into_iter()
        .filter_map(|v| {
            let provider = allowed.get(v.playlist_id.as_str())?.clone();
            let r = match item.kind {
                ItemKind::Channel => PlayableRef::Channel(ChannelVariantId(v.id)),
                ItemKind::Movie => PlayableRef::Movie(MovieVariantId(v.id)),
                ItemKind::Episode => PlayableRef::Episode(EpisodeVariantId(v.id)),
            };
            Some((r, provider))
        })
        .collect();
    Ok(out)
}

/* ------------------------------------------------------------ file system */

/// Free bytes for the current user on the volume holding `dir`.
#[cfg(windows)]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
    // The folder itself may not exist yet: ask about the nearest existing parent.
    let existing = dir.ancestors().find(|p| p.exists())?;
    let wide: Vec<u16> = existing.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
    let mut avail: u64 = 0;
    // SAFETY: `wide` is NUL-terminated; the out pointer is valid; the others may be NULL.
    let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut avail, std::ptr::null_mut(), std::ptr::null_mut()) };
    (ok != 0).then_some(avail)
}

#[cfg(target_os = "ios")]
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let existing = dir.ancestors().find(|p| p.exists())?;
    let path = std::ffi::CString::new(existing.as_os_str().as_bytes()).ok()?;
    // SAFETY: the struct is plain data, zero-initialised, and filled by the call; `path` is NUL-terminated.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    let ok = unsafe { libc::statvfs(path.as_ptr(), &mut s) };
    (ok == 0).then(|| u64::from(s.f_bavail) * s.f_frsize as u64)
}

#[cfg(not(any(windows, target_os = "ios")))]
pub fn free_space(_dir: &Path) -> Option<u64> {
    None
}

/// Minutes east of UTC for local time now.
#[cfg(windows)]
pub fn local_offset_min() -> i64 {
    use windows_sys::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};
    // SAFETY: the struct is plain data, zero-initialised, and filled by the call.
    let mut tz: TIME_ZONE_INFORMATION = unsafe { std::mem::zeroed() };
    let id = unsafe { GetTimeZoneInformation(&mut tz) };
    let bias = i64::from(tz.Bias) + if id == 2 { i64::from(tz.DaylightBias) } else { i64::from(tz.StandardBias) };
    -bias
}

#[cfg(not(windows))]
pub fn local_offset_min() -> i64 {
    0
}

/// (year, month, day, hour, minute, second) of a UTC instant in seconds.
pub fn civil(secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // H. Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + i64::from(m <= 2);
    (y, m, d, (rem / 3600) as u32, (rem % 3600 / 60) as u32, (rem % 60) as u32)
}

/// A file name from free text: no reserved characters or names, bounded length.
pub fn safe_file_name(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*') { ' ' } else { c })
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    out = out.trim_matches(|c: char| c == '.' || c == ' ').to_owned();
    if out.chars().count() > 120 {
        out = out.chars().take(120).collect::<String>().trim_end().to_owned();
    }
    let reserved = ["CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "LPT1", "LPT2", "LPT3"];
    if out.is_empty() || reserved.iter().any(|r| out.eq_ignore_ascii_case(r)) {
        out = format!("TUNR {out}").trim().to_owned();
    }
    out
}

/// `dir/stem.ext`, or `dir/stem (2).ext`… if taken.
pub fn unique_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.{ext}"));
    if !first.exists() {
        return first;
    }
    (2..10_000).map(|i| dir.join(format!("{stem} ({i}).{ext}"))).find(|p| !p.exists()).unwrap_or(first)
}

/* ---------------------------------------------------------------- service */

/// Why a running job was asked to stop.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Stop {
    #[default]
    None,
    /// Keep the partial file, resume later on request.
    Pause,
    /// Remove the job's partial file.
    Cancel,
    /// A recording the user ended early: keep what was recorded.
    Finish,
    /// The app is closing: resume at the next start.
    Shutdown,
}

#[derive(Clone)]
pub struct Running {
    pub cancel: CancellationToken,
    stop: Arc<Mutex<Stop>>,
}

impl Running {
    fn new() -> Self {
        Self { cancel: CancellationToken::new(), stop: Arc::new(Mutex::new(Stop::None)) }
    }

    pub fn request(&self, s: Stop) {
        *self.stop.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = s;
        self.cancel.cancel();
    }

    pub fn reason(&self) -> Stop {
        *self.stop.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
}

pub type Emit = Arc<dyn Fn(&'static str) + Send + Sync>;
pub type IsWatching = Arc<dyn Fn() -> bool + Send + Sync>;

pub struct MediaService {
    pub db: Database,
    pub sources: Arc<SourceService>,
    pub broker: Arc<broker::Broker>,
    http: reqwest::Client,
    /// Where files go when the user has not chosen a folder.
    default_root: PathBuf,
    downloads: Mutex<HashMap<i64, Running>>,
    recordings: Mutex<HashMap<i64, Running>>,
    emit: RwLock<Option<Emit>>,
    /// The main player's connection, held while it plays.
    main_lease: Mutex<Option<broker::Lease>>,
    is_watching: RwLock<Option<IsWatching>>,
    /// Xtream server clock offsets for catch-up (seconds east of UTC), per playlist.
    offsets: Mutex<HashMap<String, (i64, std::time::Instant)>>,
    awake: crate::desktop::KeepAwake,
    wake: tokio::sync::Notify,
    shutdown: CancellationToken,
}

impl MediaService {
    pub fn new(db: Database, sources: Arc<SourceService>, default_root: PathBuf) -> AppResult<Arc<Self>> {
        Ok(Arc::new(Self {
            db,
            sources,
            broker: Arc::new(broker::Broker::default()),
            http: fetch::client()?,
            default_root,
            downloads: Mutex::default(),
            recordings: Mutex::default(),
            emit: RwLock::new(None),
            main_lease: Mutex::new(None),
            is_watching: RwLock::new(None),
            offsets: Mutex::default(),
            awake: crate::desktop::KeepAwake::default(),
            wake: tokio::sync::Notify::new(),
            shutdown: CancellationToken::new(),
        }))
    }

    pub fn http(&self) -> &reqwest::Client {
        &self.http
    }

    pub fn set_emitter(&self, emit: Emit) {
        *self.emit.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(emit);
    }

    /// Tells the scheduler whether the main player is playing, so its
    /// connection is released once it stops.
    pub fn set_watching(&self, f: IsWatching) {
        *self.is_watching.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(f);
    }

    fn publish(&self, topic: &'static str) {
        if let Some(e) = self.emit.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            e(topic);
        }
    }

    pub fn nudge(&self) {
        self.wake.notify_one();
    }

    pub fn download_dir(&self, s: &MediaSettings) -> PathBuf {
        s.download_dir.as_ref().map_or_else(|| self.default_root.join("Downloads"), PathBuf::from)
    }

    pub fn recording_dir(&self, s: &MediaSettings) -> PathBuf {
        s.recording_dir.as_ref().map_or_else(|| self.default_root.join("Recordings"), PathBuf::from)
    }

    pub fn default_root(&self) -> &Path {
        &self.default_root
    }

    /// Marks jobs the previous session left running. Call once at startup.
    pub fn recover(&self) -> AppResult<(usize, usize)> {
        let now = now_ms();
        self.db.with_conn(|c| {
            if cfg!(target_os = "ios") {
                let dir = self.download_dir(&load_settings(c)?);
                downloads::relocate(c, &dir)?;
            }
            // Both are tried: trouble with one does not leave the other undone.
            let (downloads, recordings) = (downloads::recover(c), recordings::recover(c, now));
            Ok((downloads?, recordings?))
        })
    }

    /// The main player is about to open a stream from `playlist`: take a
    /// connection on its source (stopping downloads if the source is full).
    /// Call it *before* contacting the source, once the previous stream has
    /// stopped: its connection is given back first, so the provider never sees
    /// one more than the limit. `cancel` is the play request's token; a
    /// request that was replaced (or stopped) meanwhile does not keep a lease.
    pub async fn claim_playback(&self, playlist: &str, cancel: &tokio_util::sync::CancellationToken) -> AppResult<()> {
        {
            let mut held = self.main_lease.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if cancel.is_cancelled() {
                return Err(AppError::Cancelled);
            }
            held.take();
        }
        let playlist = playlist.to_owned();
        let (provider, limit) = self
            .db
            .read(move |c| {
                let p = provider_of_playlist(c, &playlist)?;
                let l = connection_limit(c, &p)?;
                Ok((p, l))
            })
            .await?;
        match self.broker.acquire(&provider, broker::Use::Playback, limit, None) {
            Ok(lease) => {
                {
                    let mut held = self.main_lease.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                    // Checked under the lock: a newer request takes it only after this.
                    if cancel.is_cancelled() {
                        return Err(AppError::Cancelled);
                    }
                    *held = Some(lease);
                }
                self.publish("connections");
                Ok(())
            }
            Err(busy) => Err(AppError::Provider(busy.message())),
        }
    }

    /// [`Self::claim_playback`] for the source of `item`.
    pub async fn claim_playback_for(&self, item: crate::catalog::query::PlayableRef, cancel: &tokio_util::sync::CancellationToken) -> AppResult<()> {
        let playlist = self.db.read(move |c| Ok(crate::catalog::query::stream_ref(c, item)?.playlist)).await?;
        self.claim_playback(playlist.as_str(), cancel).await
    }

    /// A play request failed: give its connection back, unless a newer
    /// request (which has or will take its own) replaced it.
    pub fn release_failed_playback(&self, cancel: &tokio_util::sync::CancellationToken) {
        let released = {
            let mut held = self.main_lease.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            !cancel.is_cancelled() && held.take().is_some()
        };
        if released {
            self.publish("connections");
            self.nudge();
        }
    }

    pub fn release_playback(&self) {
        if self.main_lease.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take().is_some() {
            self.publish("connections");
            self.nudge();
        }
    }

    /// Runs the scheduler until the app closes: starts due recordings and
    /// queued downloads, marks missed recordings, releases the player's
    /// connection when it stops.
    pub async fn run(self: Arc<Self>) {
        let mut every = tokio::time::interval(Duration::from_secs(2));
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            tokio::select! {
                () = self.shutdown.cancelled() => {
                    self.awake.set(false);
                    return;
                }
                _ = every.tick() => {}
                () = self.wake.notified() => {}
            }
            // Asked before the downloads waiting for a connection are tried again.
            let saving = !self.running_recordings().is_empty() || !self.running_downloads().is_empty();
            self.awake.set(saving);
            let watching = self.is_watching.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            if watching.is_some_and(|w| !w()) {
                self.release_playback();
            }
            if let Err(e) = Arc::clone(&self).tick_recordings(now_ms()).await {
                tracing::warn!("recording scheduler: {e}");
            }
            if let Err(e) = Arc::clone(&self).tick_downloads().await {
                tracing::warn!("download scheduler: {e}");
            }
        }
    }

    /// App exit: stop every job so it resumes at the next start.
    pub fn shutdown(&self) {
        self.shutdown.cancel();
        for r in self.downloads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).values() {
            r.request(Stop::Shutdown);
        }
        for r in self.recordings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).values() {
            r.request(Stop::Shutdown);
        }
    }
}
