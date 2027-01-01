//! Downloads of movies and episodes for watching offline.
//!
//! Only direct files are saved (not segmented HLS, nothing encrypted), only
//! from sources the user allowed, and a download is complete only when every
//! byte the server announced is on disk: bytes grow in a `.part` file that is
//! renamed once its size matches. Interrupted downloads resume with HTTP
//! ranges where the server supports them, and start over where it does not.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE};
use reqwest::StatusCode;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use ts_rs::TS;

use super::fetch::{self, Failure};
use super::{broker, MediaService, Running, Stop, DOWNLOAD_HEADROOM};
use crate::catalog::library::{ItemKind, ItemRef};
use crate::error::{AppError, AppResult};

/// Failed attempts before a download stops retrying on its own.
pub const MAX_ATTEMPTS: i64 = 5;
/// Download speed while something is being watched, so playback keeps the bandwidth.
pub const WATCHING_RATE: u64 = 3 * 1024 * 1024;
const VIDEO_EXTS: &[&str] = &["mp4", "mkv", "avi", "mov", "m4v", "ts", "webm", "mpg", "mpeg", "wmv", "flv"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum DownloadState {
    Queued,
    Downloading,
    Paused,
    Completed,
    Failed,
    Cancelled,
}

impl DownloadState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Queued => "queued",
            Self::Downloading => "downloading",
            Self::Paused => "paused",
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "downloading" => Self::Downloading,
            "paused" => Self::Paused,
            "completed" => Self::Completed,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Queued,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DownloadView {
    #[ts(type = "number")]
    pub id: i64,
    /// What it is, while the title is still in the library.
    pub item: Option<ItemRef>,
    pub title: String,
    pub subtitle: Option<String>,
    pub poster: Option<String>,
    /// The version asked for, if one was.
    pub language: Option<String>,
    pub quality: Option<String>,
    pub state: DownloadState,
    #[ts(type = "number | null")]
    pub bytes_total: Option<i64>,
    #[ts(type = "number")]
    pub bytes_done: i64,
    #[ts(type = "number")]
    pub attempts: i64,
    /// Why it is waiting or slowed down.
    pub waiting: Option<String>,
    pub error: Option<String>,
    /// The finished file.
    pub path: Option<String>,
    /// The finished file is still there.
    pub file_exists: bool,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number | null")]
    pub completed_at: Option<i64>,
}

const COLUMNS: &str = "id, movie_id, episode_id, title, subtitle, poster, state, bytes_total, bytes_done, attempts, waiting, error, path, created_at, completed_at, language, quality";

fn view(r: &rusqlite::Row<'_>) -> rusqlite::Result<DownloadView> {
    let movie: Option<i64> = r.get(1)?;
    let episode: Option<i64> = r.get(2)?;
    let path: Option<String> = r.get(12)?;
    let state = DownloadState::parse(&r.get::<_, String>(6)?);
    Ok(DownloadView {
        id: r.get(0)?,
        item: movie.map(|id| ItemRef { kind: ItemKind::Movie, id }).or(episode.map(|id| ItemRef { kind: ItemKind::Episode, id })),
        title: r.get(3)?,
        subtitle: r.get(4)?,
        poster: r.get(5)?,
        state,
        bytes_total: r.get(7)?,
        bytes_done: r.get(8)?,
        attempts: r.get(9)?,
        waiting: r.get(10)?,
        error: r.get(11)?,
        file_exists: state == DownloadState::Completed && path.as_deref().is_some_and(|p| Path::new(p).is_file()),
        path,
        created_at: r.get(13)?,
        completed_at: r.get(14)?,
        language: r.get(15)?,
        quality: r.get(16)?,
    })
}

pub fn list(conn: &Connection) -> AppResult<Vec<DownloadView>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM downloads WHERE state != 'cancelled'
         ORDER BY CASE state WHEN 'downloading' THEN 0 WHEN 'queued' THEN 1 WHEN 'paused' THEN 2 WHEN 'failed' THEN 3 ELSE 4 END,
                  CASE WHEN state = 'completed' THEN -coalesce(completed_at, 0) ELSE position END, id"
    ))?;
    let rows = stmt.query_map([], view)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn get(conn: &Connection, id: i64) -> AppResult<DownloadView> {
    conn.query_row(&format!("SELECT {COLUMNS} FROM downloads WHERE id = ?1"), [id], view)
        .optional()?
        .ok_or_else(|| AppError::InvalidInput("that download no longer exists".into()))
}

/// The active download of an item, if any (for buttons on detail pages).
pub fn of_item(conn: &Connection, item: ItemRef) -> AppResult<Option<DownloadView>> {
    let col = match item.kind {
        ItemKind::Movie => "movie_id",
        ItemKind::Episode => "episode_id",
        ItemKind::Channel => return Ok(None),
    };
    Ok(conn
        .query_row(&format!("SELECT {COLUMNS} FROM downloads WHERE {col} = ?1 AND state NOT IN ('cancelled', 'failed') LIMIT 1"), [item.id], view)
        .optional()?)
}

/// Titles and artwork for the queue, read from the library.
fn describe(conn: &Connection, item: ItemRef) -> AppResult<(String, Option<String>, Option<String>)> {
    let found = match item.kind {
        ItemKind::Movie => conn
            .query_row("SELECT title, year, poster FROM movies WHERE id = ?1", [item.id], |r| {
                let (title, year): (String, Option<i64>) = (r.get(0)?, r.get(1)?);
                Ok((title, year.map(|y| y.to_string()), r.get(2)?))
            })
            .optional()?,
        ItemKind::Episode => conn
            .query_row(
                "SELECT se.title, s.number, e.number, e.title, coalesce(e.still, s.poster, se.poster)
                 FROM episodes e JOIN seasons s ON s.id = e.season_id JOIN series se ON se.id = s.series_id WHERE e.id = ?1",
                [item.id],
                |r| {
                    let (series, season, number, title): (String, i64, i64, String) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
                    let code = format!("S{season:02}E{number:02}");
                    let sub = if title.trim().is_empty() || title == series { code.clone() } else { format!("{code} · {title}") };
                    Ok((series, Some(sub), r.get(4)?))
                },
            )
            .optional()?,
        ItemKind::Channel => return Err(AppError::InvalidInput("live channels are recorded, not downloaded".into())),
    };
    found.ok_or_else(|| AppError::InvalidInput("that title is no longer in the library".into()))
}

/// Adds a movie or episode to the queue; `variant` is the version asked for
/// (none: the best one).
pub fn enqueue(conn: &Connection, item: ItemRef, variant: Option<i64>) -> AppResult<DownloadView> {
    let (title, subtitle, poster) = describe(conn, item)?;
    let (language, quality) = match variant {
        Some(id) => crate::catalog::library::variants(conn, item)?.into_iter().find(|v| v.id == id).map(|v| (v.language, v.quality)).unwrap_or_default(),
        None => (None, None),
    };
    if super::saving_variants(conn, item, language.as_deref(), quality.as_deref())?.is_empty() {
        return Err(AppError::InvalidInput(super::SAVING_OFF.into()));
    }
    if of_item(conn, item)?.is_some() {
        return Err(AppError::InvalidInput("this title is already in your downloads".into()));
    }
    let (movie, episode) = match item.kind {
        ItemKind::Movie => (Some(item.id), None),
        _ => (None, Some(item.id)),
    };
    let title = title.chars().take(300).collect::<String>();
    conn.execute(
        "INSERT INTO downloads (movie_id, episode_id, title, subtitle, poster, language, quality, position)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, (SELECT coalesce(max(position), 0) + 1 FROM downloads))",
        params![movie, episode, title, subtitle, poster, language, quality],
    )?;
    get(conn, conn.last_insert_rowid())
}

/// Downloads interrupted by the previous session go back to the queue
/// (their partial files are kept for resuming).
pub fn recover(conn: &Connection) -> AppResult<usize> {
    Ok(conn.execute("UPDATE downloads SET state = 'queued', waiting = NULL, updated_at = unixepoch() WHERE state = 'downloading'", [])?)
}

/// Follows the app's folder when the system moved it, as iOS does with every
/// update: files that are not where they were, but in `dir` under the same
/// name, are found again.
pub fn relocate(conn: &Connection, dir: &Path) -> AppResult<usize> {
    let mut moved = 0;
    for column in ["path", "part_path"] {
        let rows: Vec<(i64, String)> = conn
            .prepare(&format!("SELECT id, {column} FROM downloads WHERE {column} IS NOT NULL"))?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<Result<_, _>>()?;
        for (id, old) in rows {
            let old = Path::new(&old);
            let Some(new) = old.file_name().map(|n| dir.join(n)).filter(|n| n != old && !old.exists() && n.exists()) else { continue };
            moved += conn.execute(&format!("UPDATE downloads SET {column} = ?2 WHERE id = ?1"), params![id, new.to_string_lossy()])?;
        }
    }
    Ok(moved)
}

/// Queued downloads ready to start: retries wait longer after each failure.
pub fn runnable(conn: &Connection, now_s: i64) -> AppResult<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM downloads WHERE state = 'queued'
           AND (attempts = 0 OR ?1 >= updated_at + min(600, 15 * (1 << min(attempts, 6))))
         ORDER BY position, id LIMIT 20",
    )?;
    let rows = stmt.query_map([now_s], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn set_state(conn: &Connection, id: i64, state: DownloadState, waiting: Option<&str>, error: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE downloads SET state = ?2, waiting = ?3, error = ?4, updated_at = unixepoch() WHERE id = ?1",
        params![id, state.as_str(), waiting, error.map(crate::logging::redact)],
    )?;
    Ok(())
}

fn record_failure(conn: &Connection, id: i64, message: &str) -> AppResult<()> {
    let attempts: i64 = conn.query_row("UPDATE downloads SET attempts = attempts + 1 WHERE id = ?1 RETURNING attempts", [id], |r| r.get(0))?;
    if attempts >= MAX_ATTEMPTS {
        set_state(conn, id, DownloadState::Failed, None, Some(message))
    } else {
        set_state(conn, id, DownloadState::Queued, Some("Retrying shortly after an error"), Some(message))
    }
}

/// The file's extension from its address, if it is a known video type.
fn extension(url: &reqwest::Url) -> &'static str {
    let path = url.path().to_ascii_lowercase();
    let ext = path.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    VIDEO_EXTS.iter().find(|e| **e == ext).copied().unwrap_or("mp4")
}

/// `bytes start-end/total` → (start, total).
fn content_range(v: &str) -> Option<(u64, Option<u64>)> {
    let rest = v.trim().strip_prefix("bytes ")?;
    let (range, total) = rest.split_once('/')?;
    let start = range.split_once('-')?.0.trim().parse().ok()?;
    Some((start, total.trim().parse().ok()))
}

pub fn format_size(n: u64) -> String {
    let gb = n as f64 / (1024.0 * 1024.0 * 1024.0);
    if gb >= 1.0 {
        format!("{gb:.1} GB")
    } else {
        format!("{:.0} MB", n as f64 / (1024.0 * 1024.0))
    }
}

impl MediaService {
    pub fn running_downloads(&self) -> Vec<i64> {
        self.downloads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keys().copied().collect()
    }

    /// Starts queued downloads while there is room.
    pub(super) async fn tick_downloads(self: Arc<Self>) -> AppResult<()> {
        let settings = self.db.read(super::load_settings).await?;
        let now_s = super::now_ms() / 1000;
        let ready = self.db.read(move |c| runnable(c, now_s)).await?;
        for id in ready {
            let run = {
                let mut map = self.downloads.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if map.len() >= settings.max_downloads as usize {
                    break;
                }
                if map.contains_key(&id) {
                    continue;
                }
                let run = Running::new();
                map.insert(id, run.clone());
                run
            };
            let me = Arc::clone(&self);
            tokio::spawn(async move { me.run_download(id, run).await });
        }
        Ok(())
    }

    async fn run_download(self: Arc<Self>, id: i64, run: Running) {
        let result = self.download(id, &run).await;
        let reason = run.reason();
        // Paused or cancelled while it was only waiting for a connection.
        let result = match result {
            Err(Failure::Busy(_)) if reason != Stop::None => Err(Failure::Cancelled),
            r => r,
        };
        // Nothing changed: the scheduler's own tick tries again. Waking it
        // now would spin for as long as the source stays busy.
        let waiting = matches!(result, Err(Failure::Busy(_)));
        let part = self.db.read(move |c| Ok(c.query_row("SELECT part_path FROM downloads WHERE id = ?1", [id], |r| r.get::<_, Option<String>>(0)).optional()?.flatten())).await.ok().flatten();
        let changed = Arc::new(std::sync::atomic::AtomicBool::new(!waiting));
        let told = Arc::clone(&changed);
        let outcome = self
            .db
            .call(move |c| match &result {
                Ok(()) => Ok(()),
                Err(Failure::Cancelled) => match reason {
                    Stop::Pause => set_state(c, id, DownloadState::Paused, None, None),
                    Stop::Cancel => set_state(c, id, DownloadState::Cancelled, None, None),
                    Stop::Shutdown => Ok(()), // resumes at the next start
                    // Taken back for playback or a recording.
                    Stop::None | Stop::Finish => set_state(c, id, DownloadState::Queued, Some("Paused while the connection is used for watching or recording"), None),
                },
                Err(Failure::Busy(m)) => {
                    let told = c.query_row("SELECT state = 'queued' AND waiting IS ?2 FROM downloads WHERE id = ?1", params![id, m], |r| r.get::<_, bool>(0))?;
                    if told { Ok(()) } else { set_state(c, id, DownloadState::Queued, Some(m), None).map(|()| changed.store(true, std::sync::atomic::Ordering::Relaxed)) }
                }
                Err(Failure::Transient(m)) => record_failure(c, id, m),
                Err(Failure::Permanent(m) | Failure::Refused(m)) => set_state(c, id, DownloadState::Failed, None, Some(m)),
            })
            .await;
        if let Err(e) = outcome {
            tracing::warn!(id, "download state not saved: {e}");
        }
        if reason == Stop::Cancel {
            if let Some(p) = part {
                let _ = tokio::fs::remove_file(p).await;
            }
        }
        // Only now: the final state is saved before the job stops counting as running.
        self.downloads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        if told.load(std::sync::atomic::Ordering::Relaxed) {
            self.publish("downloads");
        }
        if !waiting {
            self.nudge();
        }
    }

    async fn download(&self, id: i64, run: &Running) -> Result<(), Failure> {
        let cancel = &run.cancel;
        let row = self.db.read(move |c| get(c, id)).await?;
        let item = row.item.ok_or_else(|| Failure::Permanent("this title is no longer in the library".into()))?;
        let (stored_part, variants) = self
            .db
            .read(move |c| {
                let (part, language, quality): (Option<String>, Option<String>, Option<String>) =
                    c.query_row("SELECT part_path, language, quality FROM downloads WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                Ok((part, super::saving_variants(c, item, language.as_deref(), quality.as_deref())?))
            })
            .await?;
        if variants.is_empty() {
            return Err(Failure::Permanent(super::SAVING_OFF.into()));
        }
        // The first allowed version with a free connection.
        let mut chosen = None;
        let mut busy = None;
        for (v, provider) in variants {
            let p = provider.clone();
            let limit = self.db.read(move |c| super::connection_limit(c, &p)).await?;
            match self.broker.acquire(&provider, broker::Use::Download, limit, Some(cancel.clone())) {
                Ok(lease) => {
                    chosen = Some((v, lease));
                    break;
                }
                Err(b) => busy = Some(b),
            }
        }
        let Some((variant, lease)) = chosen else {
            return Err(Failure::Busy(busy.map_or_else(|| "Waiting for a free connection".into(), |b| b.message())));
        };
        self.db.call(move |c| set_state(c, id, DownloadState::Downloading, None, None)).await?;
        self.publish("downloads");

        let resolved = crate::playback::resolve_stream(&self.db, &self.sources, variant, cancel).await?;
        let req = resolved.req;
        if req.live {
            return Err(Failure::Permanent("live streams are recorded, not downloaded".into()));
        }
        let url = reqwest::Url::parse(&req.url).map_err(|_| Failure::Permanent("The stream address is not valid".into()))?;
        if url.path().to_ascii_lowercase().ends_with(".m3u8") {
            return Err(Failure::Permanent("This title is streamed in segments (HLS) and cannot be saved as one file".into()));
        }
        let settings = self.db.read(super::load_settings).await?;
        let dir = self.download_dir(&settings);
        tokio::fs::create_dir_all(&dir).await?;
        let ext = extension(&url);
        let stem = super::safe_file_name(&match &row.subtitle {
            Some(s) if item.kind == ItemKind::Episode => format!("{} {}", row.title, s.replace(" · ", " - ")),
            Some(year) => format!("{} ({year})", row.title),
            None => row.title.clone(),
        });
        let part = stored_part.map_or_else(|| dir.join(format!("{stem}.{ext}.tunr-{id}.part")), PathBuf::from);
        let existing = tokio::fs::metadata(&part).await.map(|m| m.len()).unwrap_or(0);

        // From its first byte, as the player asks: some providers refuse a film
        // asked for without a range, and a few refuse the range.
        let mut opened = fetch::open(&self.http, &req, url.as_str(), Some(existing), cancel).await?;
        if existing == 0 && matches!(opened.resp.status(), StatusCode::BAD_REQUEST | StatusCode::NOT_ACCEPTABLE | StatusCode::RANGE_NOT_SATISFIABLE) {
            opened = fetch::open(&self.http, &req, url.as_str(), None, cancel).await?;
        }
        let resp = opened.resp;
        let (start, total) = match resp.status() {
            StatusCode::PARTIAL_CONTENT => {
                let (start, total) = resp
                    .headers()
                    .get(CONTENT_RANGE)
                    .and_then(|v| v.to_str().ok())
                    .and_then(content_range)
                    .ok_or_else(|| Failure::Transient("The server's partial answer could not be read".into()))?;
                let total = total.ok_or_else(|| Failure::Permanent("The server does not report the file size, so the download cannot be checked".into()))?;
                // Resuming only works on the same file: a different size means it changed.
                if start != existing || row.bytes_total.is_some_and(|t| t as u64 != total) {
                    let _ = tokio::fs::remove_file(&part).await;
                    return Err(Failure::Transient("The file changed on the server; starting over".into()));
                }
                (start, total)
            }
            StatusCode::OK => {
                // No range support (or a fresh start): from the beginning.
                let total = resp
                    .headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.trim().parse::<u64>().ok())
                    .ok_or_else(|| Failure::Permanent("The server does not report the file size, so the download cannot be checked".into()))?;
                (0, total)
            }
            StatusCode::RANGE_NOT_SATISFIABLE => {
                let _ = tokio::fs::remove_file(&part).await;
                return Err(Failure::Transient("The partial file did not match the server's; starting over".into()));
            }
            s => return Err(fetch::status_failure(s)),
        };
        if fetch::is_playlist(&resp, &opened.url) {
            return Err(Failure::Permanent("This title is streamed in segments (HLS) and cannot be saved as one file".into()));
        }
        if fetch::is_web_page(&resp) {
            return Err(Failure::Permanent("The server returned a web page instead of the video".into()));
        }
        if total == 0 {
            return Err(Failure::Permanent("The server reported an empty file".into()));
        }
        let needed = total - start;
        if let Some(free) = super::free_space(&dir) {
            if free < needed + DOWNLOAD_HEADROOM {
                return Err(Failure::Permanent(format!(
                    "Not enough disk space: {} needed, {} free on that drive",
                    format_size(needed + DOWNLOAD_HEADROOM),
                    format_size(free)
                )));
            }
        }
        let part_s = part.to_string_lossy().into_owned();
        self.db
            .call(move |c| {
                c.execute(
                    "UPDATE downloads SET part_path = ?2, bytes_total = ?3, bytes_done = ?4, updated_at = unixepoch() WHERE id = ?1",
                    params![id, part_s, total as i64, start as i64],
                )?;
                Ok(())
            })
            .await?;

        let mut file = tokio::fs::OpenOptions::new().create(true).write(true).append(start > 0).truncate(start == 0).open(&part).await?;
        let mut resp = resp;
        let mut done = start;
        let mut saved = Instant::now();
        // Rate window for slowing down while watching.
        let mut window = (Instant::now(), 0u64);
        let mut slowed = false;
        loop {
            let chunk = tokio::select! {
                () = cancel.cancelled() => {
                    let _ = file.flush().await;
                    drop(lease);
                    return Err(Failure::Cancelled);
                }
                c = resp.chunk() => c.map_err(|_| Failure::Transient("The connection dropped; the download will resume".into()))?,
            };
            let Some(chunk) = chunk else { break };
            if done + chunk.len() as u64 > total {
                drop(file);
                let _ = tokio::fs::remove_file(&part).await;
                return Err(Failure::Transient("The server sent more data than it announced; the partial file was discarded".into()));
            }
            file.write_all(&chunk).await?;
            done += chunk.len() as u64;

            let watching = self.broker.watching();
            if watching {
                window.1 += chunk.len() as u64;
                let due = Duration::from_secs_f64(window.1 as f64 / WATCHING_RATE as f64);
                let spent = window.0.elapsed();
                if due > spent {
                    tokio::select! {
                        () = cancel.cancelled() => {}
                        () = tokio::time::sleep(due - spent) => {}
                    }
                }
            } else {
                window = (Instant::now(), 0);
            }
            if saved.elapsed() >= Duration::from_secs(1) || watching != slowed {
                saved = Instant::now();
                slowed = watching;
                let note = watching.then_some("Slowed down while you watch");
                let d = done as i64;
                self.db
                    .call(move |c| {
                        c.execute("UPDATE downloads SET bytes_done = ?2, waiting = ?3, updated_at = unixepoch() WHERE id = ?1", params![id, d, note])?;
                        Ok(())
                    })
                    .await?;
                self.publish("downloads");
            }
        }
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        let d = done as i64;
        self.db.call(move |c| Ok(c.execute("UPDATE downloads SET bytes_done = ?2 WHERE id = ?1", params![id, d])?)).await?;
        if done != total {
            return Err(Failure::Transient(format!("The connection closed early ({} of {}); the download will resume", format_size(done), format_size(total))));
        }
        let on_disk = tokio::fs::metadata(&part).await?.len();
        if on_disk != total {
            let _ = tokio::fs::remove_file(&part).await;
            return Err(Failure::Transient("The saved file did not match the expected size; starting over".into()));
        }
        let target = super::unique_path(&dir, &stem, ext);
        tokio::fs::rename(&part, &target).await?;
        drop(lease);
        let path = target.to_string_lossy().into_owned();
        self.db
            .call(move |c| {
                c.execute(
                    "UPDATE downloads SET state = 'completed', path = ?2, part_path = NULL, waiting = NULL, error = NULL,
                            completed_at = unixepoch(), updated_at = unixepoch() WHERE id = ?1",
                    params![id, path],
                )?;
                Ok(())
            })
            .await?;
        tracing::info!(id, "download completed");
        Ok(())
    }

    /// Queues a movie or episode, in the version asked for.
    pub async fn download_add(&self, item: ItemRef, variant: Option<i64>) -> AppResult<DownloadView> {
        let v = self.db.call(move |c| enqueue(c, item, variant)).await?;
        self.publish("downloads");
        self.nudge();
        Ok(v)
    }

    pub async fn download_pause(&self, id: i64) -> AppResult<()> {
        let running = self.downloads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).cloned();
        match running {
            Some(r) => r.request(Stop::Pause),
            None => {
                self.db
                    .call(move |c| {
                        c.execute("UPDATE downloads SET state = 'paused', waiting = NULL, updated_at = unixepoch() WHERE id = ?1 AND state = 'queued'", [id])?;
                        Ok(())
                    })
                    .await?
            }
        }
        self.publish("downloads");
        Ok(())
    }

    /// Resumes a paused download, or tries a failed one again from where it stopped.
    pub async fn download_resume(&self, id: i64) -> AppResult<()> {
        self.db
            .call(move |c| {
                let n = c.execute(
                    "UPDATE downloads SET state = 'queued', attempts = 0, waiting = NULL, error = NULL, updated_at = unixepoch()
                     WHERE id = ?1 AND state IN ('paused', 'failed')",
                    [id],
                );
                match n {
                    Ok(0) => Err(AppError::InvalidInput("only paused or failed downloads can be resumed".into())),
                    Ok(_) => Ok(()),
                    Err(rusqlite::Error::SqliteFailure(e, _)) if e.code == rusqlite::ErrorCode::ConstraintViolation => {
                        Err(AppError::InvalidInput("this title is already being downloaded".into()))
                    }
                    Err(e) => Err(e.into()),
                }
            })
            .await?;
        self.publish("downloads");
        self.nudge();
        Ok(())
    }

    /// Stops a download and deletes its partial file.
    pub async fn download_cancel(&self, id: i64) -> AppResult<()> {
        let running = self.downloads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).cloned();
        if let Some(r) = running {
            r.request(Stop::Cancel);
            return Ok(());
        }
        let part = self
            .db
            .call(move |c| {
                let part: Option<String> = c.query_row("SELECT part_path FROM downloads WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
                c.execute(
                    "UPDATE downloads SET state = 'cancelled', part_path = NULL, waiting = NULL, updated_at = unixepoch()
                     WHERE id = ?1 AND state IN ('queued', 'paused', 'failed')",
                    [id],
                )?;
                Ok(part)
            })
            .await?;
        if let Some(p) = part {
            let _ = tokio::fs::remove_file(p).await;
        }
        self.publish("downloads");
        Ok(())
    }

    /// Removes a finished (or stopped) download from the list, deleting its
    /// file when `delete_file` is set.
    pub async fn download_remove(&self, id: i64, delete_file: bool) -> AppResult<()> {
        if self.downloads.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&id) {
            return Err(AppError::InvalidInput("cancel the download before removing it".into()));
        }
        let (path, part) = self
            .db
            .call(move |c| {
                let r: Option<(Option<String>, Option<String>)> =
                    c.query_row("SELECT path, part_path FROM downloads WHERE id = ?1", [id], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                c.execute("DELETE FROM downloads WHERE id = ?1", [id])?;
                Ok(r.unwrap_or_default())
            })
            .await?;
        if let Some(p) = part {
            let _ = tokio::fs::remove_file(p).await;
        }
        if delete_file {
            if let Some(p) = path {
                match tokio::fs::remove_file(&p).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        self.publish("downloads");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_content_range() {
        assert_eq!(super::content_range("bytes 100-299/300"), Some((100, Some(300))));
        assert_eq!(super::content_range("bytes 0-9/*"), Some((0, None)));
        assert_eq!(super::content_range("items 1-2/3"), None);
    }
}
