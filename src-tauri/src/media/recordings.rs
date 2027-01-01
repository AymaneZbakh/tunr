//! Live TV recordings: now, at a chosen time, or for a guide programme, with
//! padding before and after.
//!
//! A recording captures the channel's stream into an MPEG-TS file. Dropped
//! connections are reopened (counted, so the user knows parts may be
//! missing) until the window ends. Unencrypted live HLS is recorded by
//! following its playlist; encrypted streams are refused. Recordings hold a
//! connection on their source and are never stopped to make room for
//! anything else; when the source is full they wait for a free connection.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use super::fetch::{self, Failure, Playlist};
use super::{broker, MediaService, MediaSettings, Running, Stop, MIN_FREE_BYTES};
use crate::catalog::library::{ItemKind, ItemRef};
use crate::error::{AppError, AppResult};
use crate::playback::request::StreamRequest;

/// Longest single recording.
pub const MAX_LENGTH_MS: i64 = 12 * 3_600_000;
const SEGMENT_LIMIT: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum RecordingState {
    Scheduled,
    Recording,
    Completed,
    /// Stopped before the end (by the user, low disk, or TUNR closing).
    Partial,
    Failed,
    Cancelled,
}

impl RecordingState {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scheduled => "scheduled",
            Self::Recording => "recording",
            Self::Completed => "completed",
            Self::Partial => "partial",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
        }
    }

    fn parse(s: &str) -> Self {
        match s {
            "recording" => Self::Recording,
            "completed" => Self::Completed,
            "partial" => Self::Partial,
            "failed" => Self::Failed,
            "cancelled" => Self::Cancelled,
            _ => Self::Scheduled,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RecordingView {
    #[ts(type = "number")]
    pub id: i64,
    #[ts(type = "number | null")]
    pub channel_id: Option<i64>,
    pub channel_name: String,
    #[ts(type = "number | null")]
    pub program_id: Option<i64>,
    pub title: String,
    #[ts(type = "number")]
    pub start_ms: i64,
    #[ts(type = "number")]
    pub end_ms: i64,
    pub pad_before_s: u32,
    pub pad_after_s: u32,
    pub state: RecordingState,
    pub path: Option<String>,
    #[ts(type = "number")]
    pub bytes: i64,
    pub reconnects: u32,
    /// Why it failed, stopped early or is waiting; a note on a finished one.
    pub error: Option<String>,
    pub file_exists: bool,
    #[ts(type = "number | null")]
    pub started_at: Option<i64>,
    #[ts(type = "number | null")]
    pub finished_at: Option<i64>,
}

impl RecordingView {
    /// The recorded window, padding included (UTC milliseconds).
    pub fn window(&self) -> (i64, i64) {
        (self.start_ms - i64::from(self.pad_before_s) * 1000, self.end_ms + i64::from(self.pad_after_s) * 1000)
    }
}

const COLUMNS: &str =
    "id, channel_id, channel_name, program_id, title, start_ms, end_ms, pad_before_s, pad_after_s, state, path, bytes, reconnects, error, started_at, finished_at";

fn view(r: &rusqlite::Row<'_>) -> rusqlite::Result<RecordingView> {
    let path: Option<String> = r.get(10)?;
    Ok(RecordingView {
        id: r.get(0)?,
        channel_id: r.get(1)?,
        channel_name: r.get(2)?,
        program_id: r.get(3)?,
        title: r.get(4)?,
        start_ms: r.get(5)?,
        end_ms: r.get(6)?,
        pad_before_s: r.get(7)?,
        pad_after_s: r.get(8)?,
        state: RecordingState::parse(&r.get::<_, String>(9)?),
        file_exists: path.as_deref().is_some_and(|p| Path::new(p).is_file()),
        path,
        bytes: r.get(11)?,
        reconnects: r.get(12)?,
        error: r.get(13)?,
        started_at: r.get(14)?,
        finished_at: r.get(15)?,
    })
}

pub fn list(conn: &Connection) -> AppResult<Vec<RecordingView>> {
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM recordings WHERE state != 'cancelled'
         ORDER BY CASE state WHEN 'recording' THEN 0 WHEN 'scheduled' THEN 1 ELSE 2 END,
                  CASE WHEN state = 'scheduled' THEN start_ms ELSE -start_ms END, id"
    ))?;
    let rows = stmt.query_map([], view)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn get(conn: &Connection, id: i64) -> AppResult<RecordingView> {
    conn.query_row(&format!("SELECT {COLUMNS} FROM recordings WHERE id = ?1"), [id], view)
        .optional()?
        .ok_or_else(|| AppError::InvalidInput("that recording no longer exists".into()))
}

/// Upcoming and running recordings of the given channels (guide markers).
pub fn planned_for(conn: &Connection, channels: &[i64], from: i64, to: i64) -> AppResult<Vec<RecordingView>> {
    if channels.is_empty() {
        return Ok(Vec::new());
    }
    let ids = channels.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    let mut stmt = conn.prepare(&format!(
        "SELECT {COLUMNS} FROM recordings WHERE channel_id IN ({ids}) AND state IN ('scheduled', 'recording')
           AND start_ms < ?2 AND end_ms > ?1 ORDER BY start_ms"
    ))?;
    let rows = stmt.query_map([from, to], view)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// What to record.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct RecordingRequest {
    #[ts(type = "number")]
    pub channel_id: i64,
    /// A guide programme: its times and title are used.
    #[ts(type = "number | null")]
    pub program_id: Option<i64>,
    pub title: Option<String>,
    /// For a manual recording: the window, UTC milliseconds.
    #[ts(type = "number | null")]
    pub start_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub end_ms: Option<i64>,
    /// Padding in minutes; for programmes, the settings' padding when absent.
    pub pad_before_min: Option<u32>,
    pub pad_after_min: Option<u32>,
}

/// Validates and stores a recording. Refuses: sources without saving
/// allowed, windows already over or too long, a second recording of the
/// same channel at the same time, and more overlapping recordings than the
/// source's connection limit.
pub fn schedule(conn: &Connection, req: &RecordingRequest, settings: &MediaSettings, now: i64) -> AppResult<RecordingView> {
    let channel_name: String = conn
        .query_row("SELECT name FROM channels WHERE id = ?1", [req.channel_id], |r| r.get(0))
        .optional()?
        .ok_or_else(|| AppError::InvalidInput("that channel is no longer in the library".into()))?;
    let item = ItemRef { kind: ItemKind::Channel, id: req.channel_id };
    let variants = super::saving_variants(conn, item, None, None)?;
    let Some((_, provider)) = variants.first() else {
        return Err(AppError::InvalidInput(super::SAVING_OFF.into()));
    };
    let (program_id, title, start, end, pad_before, pad_after) = match req.program_id {
        Some(p) => {
            let d = crate::catalog::guide::program_detail(conn, req.channel_id, p, now)?
                .ok_or_else(|| AppError::InvalidInput("that programme is no longer in the guide".into()))?;
            (
                Some(p),
                d.program.title,
                d.program.start_ms,
                d.program.end_ms,
                req.pad_before_min.unwrap_or(settings.pad_before_min),
                req.pad_after_min.unwrap_or(settings.pad_after_min),
            )
        }
        None => {
            let (Some(s), Some(e)) = (req.start_ms, req.end_ms) else {
                return Err(AppError::InvalidInput("choose when the recording starts and ends".into()));
            };
            let title = req.title.as_deref().map(str::trim).filter(|t| !t.is_empty()).unwrap_or(&channel_name).to_owned();
            (None, title, s, e, req.pad_before_min.unwrap_or(0), req.pad_after_min.unwrap_or(0))
        }
    };
    if end <= start {
        return Err(AppError::InvalidInput("the recording must end after it starts".into()));
    }
    if end - start > MAX_LENGTH_MS {
        return Err(AppError::InvalidInput("a recording can last at most 12 hours".into()));
    }
    let (pad_before, pad_after) = (i64::from(pad_before.min(60)) * 60, i64::from(pad_after.min(120)) * 60);
    let (w_start, w_end) = (start - pad_before * 1000, end + pad_after * 1000);
    if w_end <= now {
        return Err(AppError::InvalidInput("that programme has already ended".into()));
    }
    let overlapping = |extra: &str| -> AppResult<Vec<(Option<i64>, String)>> {
        let mut stmt = conn.prepare(&format!(
            "SELECT channel_id, title FROM recordings WHERE state IN ('scheduled', 'recording')
               AND start_ms - pad_before_s * 1000 < ?1 AND end_ms + pad_after_s * 1000 > ?2 {extra}"
        ))?;
        let rows = stmt.query_map(params![w_end, w_start], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    };
    if let Some((_, t)) = overlapping(&format!("AND channel_id = {}", req.channel_id))?.into_iter().next() {
        return Err(AppError::InvalidInput(format!("“{t}” is already being recorded on this channel at that time")));
    }
    if let Some(limit) = super::connection_limit(conn, provider)? {
        let mut same_source = 0u32;
        for (channel, _) in overlapping("")? {
            let Some(channel) = channel else { continue };
            let theirs = super::saving_variants(conn, ItemRef { kind: ItemKind::Channel, id: channel }, None, None)?;
            if theirs.first().is_some_and(|(_, p)| p == provider) {
                same_source += 1;
            }
        }
        if same_source >= limit {
            let s = if limit == 1 { "" } else { "s" };
            let r = if same_source == 1 { " already overlaps" } else { "s already overlap" };
            return Err(AppError::InvalidInput(format!(
                "This source allows {limit} connection{s} at once, and {same_source} recording{r} that time"
            )));
        }
    }
    let title = title.chars().take(300).collect::<String>();
    conn.execute(
        "INSERT INTO recordings (channel_id, channel_name, program_id, title, start_ms, end_ms, pad_before_s, pad_after_s)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![req.channel_id, channel_name, program_id, title, start, end, pad_before, pad_after],
    )?;
    get(conn, conn.last_insert_rowid())
}

/// "Record now": the programme on air (to its end, plus padding), else the
/// next `record_minutes`.
pub fn record_now(conn: &Connection, channel: i64, settings: &MediaSettings, now: i64) -> AppResult<RecordingView> {
    let on_air = crate::catalog::guide::now_next(conn, &[channel], now)?.into_iter().next().and_then(|n| n.now);
    let req = match on_air {
        Some(p) => RecordingRequest {
            channel_id: channel,
            program_id: Some(p.id),
            title: None,
            start_ms: None,
            end_ms: None,
            pad_before_min: Some(0),
            pad_after_min: None,
        },
        None => RecordingRequest {
            channel_id: channel,
            program_id: None,
            title: None,
            start_ms: Some(now),
            end_ms: Some(now + i64::from(settings.record_minutes) * 60_000),
            pad_before_min: None,
            pad_after_min: None,
        },
    };
    schedule(conn, &req, settings, now)
}

/// Scheduled recordings whose window has begun.
pub fn due(conn: &Connection, now: i64) -> AppResult<Vec<i64>> {
    let mut stmt = conn.prepare(
        "SELECT id FROM recordings WHERE state = 'scheduled'
           AND start_ms - pad_before_s * 1000 <= ?1 AND end_ms + pad_after_s * 1000 > ?1 ORDER BY start_ms",
    )?;
    let rows = stmt.query_map([now], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Scheduled recordings whose window passed without them starting
/// (TUNR was not running).
pub fn mark_missed(conn: &Connection, now: i64) -> AppResult<usize> {
    Ok(conn.execute(
        "UPDATE recordings SET state = 'failed', error = 'Missed: TUNR was not running at the scheduled time',
                finished_at = unixepoch(), updated_at = unixepoch()
         WHERE state = 'scheduled' AND end_ms + pad_after_s * 1000 <= ?1",
        [now],
    )?)
}

/// Recordings the previous session left running: continue those whose
/// window lasts (into the same file), close the others.
pub fn recover(conn: &Connection, now: i64) -> AppResult<usize> {
    let n = conn.execute(
        "UPDATE recordings SET state = 'scheduled', updated_at = unixepoch()
         WHERE state = 'recording' AND end_ms + pad_after_s * 1000 > ?1",
        [now],
    )?;
    let m = conn.execute(
        "UPDATE recordings SET state = CASE WHEN bytes > 0 THEN 'partial' ELSE 'failed' END,
                error = 'TUNR was closed during the recording', finished_at = unixepoch(), updated_at = unixepoch()
         WHERE state = 'recording'",
        [],
    )?;
    Ok(n + m)
}

/// What closing TUNR would cost: recordings running, or due by `until`.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CloseWarning {
    /// Titles being recorded.
    pub recording: Vec<String>,
    /// Recordings that would be missed.
    pub upcoming: u32,
    pub next_title: Option<String>,
    #[ts(type = "number | null")]
    pub next_start_ms: Option<i64>,
}

pub fn close_warning(conn: &Connection, now: i64, until: i64) -> AppResult<Option<CloseWarning>> {
    let mut stmt = conn.prepare(
        "SELECT title, start_ms, state = 'recording' FROM recordings
         WHERE state = 'recording' OR (state = 'scheduled' AND start_ms - pad_before_s * 1000 <= ?2 AND end_ms + pad_after_s * 1000 > ?1)
         ORDER BY start_ms, id",
    )?;
    let rows: Vec<(String, i64, bool)> = stmt.query_map([now, until], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    let (recording, due): (Vec<_>, Vec<_>) = rows.into_iter().partition(|r| r.2);
    if recording.is_empty() && due.is_empty() {
        return Ok(None);
    }
    Ok(Some(CloseWarning {
        recording: recording.into_iter().map(|r| r.0).collect(),
        upcoming: due.len() as u32,
        next_start_ms: due.first().map(|r| r.1),
        next_title: due.into_iter().next().map(|r| r.0),
    }))
}

fn finish(conn: &Connection, id: i64, state: RecordingState, error: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE recordings SET state = ?2, error = ?3, finished_at = unixepoch(), updated_at = unixepoch() WHERE id = ?1",
        params![id, state.as_str(), error.map(crate::logging::redact)],
    )?;
    Ok(())
}

/// How a capture ended without an error.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Ended {
    /// The window is over.
    Window,
    LowDisk,
}

/// Waits `d`, or less if the deadline comes first; fails if cancelled.
async fn pause(d: Duration, deadline: tokio::time::Instant, cancel: &CancellationToken) -> Result<(), Failure> {
    tokio::select! {
        () = cancel.cancelled() => Err(Failure::Cancelled),
        () = tokio::time::sleep_until(deadline.min(tokio::time::Instant::now() + d)) => Ok(()),
    }
}

fn deadline_at(ms: i64) -> tokio::time::Instant {
    tokio::time::Instant::now() + Duration::from_millis(u64::try_from(ms - super::now_ms()).unwrap_or(0))
}

/// A source that refuses a running recording this many times in a row is
/// given up on (about a quarter of an hour).
const MAX_REFUSALS: u32 = 18;
/// The same, when the recording never got any video.
const MAX_REFUSALS_AT_START: u32 = 3;

/// The wait after the `n`th failure in a row. Refusals are asked less often.
fn retry_after(n: u32, refused: bool) -> Duration {
    Duration::from_secs((1u64 << n.min(6)).min(if refused { 60 } else { 15 }))
}

/// The file being written, and what has been saved.
struct Sink {
    id: i64,
    file: tokio::fs::File,
    dir: PathBuf,
    bytes: u64,
    last_save: std::time::Instant,
    last_disk: std::time::Instant,
}

impl Sink {
    /// Appends data; Some(LowDisk) when the drive is nearly full.
    async fn write(&mut self, data: &[u8]) -> Result<Option<Ended>, Failure> {
        self.file.write_all(data).await?;
        self.bytes += data.len() as u64;
        if self.last_disk.elapsed() >= Duration::from_secs(10) {
            self.last_disk = std::time::Instant::now();
            if super::free_space(&self.dir).is_some_and(|f| f < MIN_FREE_BYTES) {
                let _ = self.file.flush().await;
                return Ok(Some(Ended::LowDisk));
            }
        }
        Ok(None)
    }
}

impl MediaService {
    pub(super) async fn tick_recordings(self: Arc<Self>, now: i64) -> AppResult<()> {
        let (missed, ready) = self.db.call(move |c| Ok((mark_missed(c, now)?, due(c, now)?))).await?;
        if missed > 0 {
            self.publish("recordings");
        }
        for id in ready {
            let run = {
                let mut map = self.recordings.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if map.contains_key(&id) {
                    continue;
                }
                let run = Running::new();
                map.insert(id, run.clone());
                run
            };
            let me = Arc::clone(&self);
            tokio::spawn(async move { me.run_recording(id, run).await });
        }
        Ok(())
    }

    async fn run_recording(self: Arc<Self>, id: i64, run: Running) {
        let result = self.record(id, &run).await;
        let reason = run.reason();
        let saved = self.db.read(move |c| get(c, id)).await;
        let bytes = saved.as_ref().map_or(0, |r| r.bytes);
        let reconnects = saved.as_ref().map_or(0, |r| r.reconnects);
        let outcome: Option<(RecordingState, Option<String>)> = match result {
            Ok(Ended::Window) if bytes == 0 => Some((RecordingState::Failed, Some("No video was received from the channel".into()))),
            Ok(Ended::Window) => Some((
                RecordingState::Completed,
                (reconnects > 0).then(|| {
                    let s = if reconnects == 1 { "" } else { "s" };
                    format!("The stream dropped {reconnects} time{s}; a few moments may be missing")
                }),
            )),
            Ok(Ended::LowDisk) => Some((RecordingState::Partial, Some("Stopped early: the drive is almost full".into()))),
            Err(Failure::Cancelled) => match reason {
                Stop::Shutdown => None, // continues at the next start if the window lasts
                Stop::Cancel => Some((RecordingState::Cancelled, None)),
                _ if bytes > 0 => Some((RecordingState::Partial, Some("Stopped early".into()))),
                _ => Some((RecordingState::Cancelled, None)),
            },
            Err(f) if bytes > 0 => Some((RecordingState::Partial, Some(f.message().to_owned()))),
            Err(f) => Some((RecordingState::Failed, Some(f.message().to_owned()))),
        };
        if let Some((state, error)) = outcome {
            if let Err(e) = self.db.call(move |c| finish(c, id, state, error.as_deref())).await {
                tracing::warn!(id, "recording state not saved: {e}");
            }
            tracing::info!(id, state = state.as_str(), "recording finished");
        }
        if reason == Stop::Cancel {
            if let Some(p) = saved.ok().and_then(|r| r.path) {
                let _ = tokio::fs::remove_file(p).await;
            }
        }
        // Only now: the final state is saved before the job stops counting as running.
        self.recordings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        self.publish("recordings");
        self.nudge();
    }

    async fn record(&self, id: i64, run: &Running) -> Result<Ended, Failure> {
        let cancel = &run.cancel;
        let row = self.db.read(move |c| get(c, id)).await?;
        let channel = row.channel_id.ok_or_else(|| Failure::Permanent("The channel is no longer in the library".into()))?;
        let (_, window_end) = row.window();
        let deadline = deadline_at(window_end);
        let settings = self.db.read(super::load_settings).await?;
        let dir = self.recording_dir(&settings);
        tokio::fs::create_dir_all(&dir).await?;
        if super::free_space(&dir).is_some_and(|f| f < MIN_FREE_BYTES) {
            return Err(Failure::Permanent("The drive for recordings is almost full".into()));
        }
        let path = match &row.path {
            Some(p) => PathBuf::from(p),
            None => {
                let (y, mo, d, h, mi, _) = super::civil(row.start_ms / 1000 + super::local_offset_min() * 60);
                let stem = super::safe_file_name(&format!("{} - {} - {y}-{mo:02}-{d:02} {h:02}{mi:02}", row.channel_name, row.title));
                super::unique_path(&dir, &stem, "ts")
            }
        };
        let path_s = path.to_string_lossy().into_owned();
        self.db
            .call(move |c| {
                c.execute(
                    "UPDATE recordings SET state = 'recording', path = ?2, error = NULL,
                            started_at = coalesce(started_at, unixepoch()), updated_at = unixepoch() WHERE id = ?1",
                    params![id, path_s],
                )?;
                Ok(())
            })
            .await?;
        self.publish("recordings");
        let file = tokio::fs::OpenOptions::new().create(true).append(true).open(&path).await?;
        let bytes = file.metadata().await?.len();
        let now = std::time::Instant::now();
        let mut sink = Sink { id, file, dir, bytes, last_save: now, last_disk: now };
        // A recording resumed after a restart reopens its stream: a reconnection.
        let mut connected_before = bytes > 0;
        let mut attempt = 0usize;
        // Failures in a row without any video: the wait before the next try
        // grows with them, and starts over once video flows again.
        let mut failures = 0u32;
        let mut refusals = 0u32;
        loop {
            if tokio::time::Instant::now() >= deadline {
                return Ok(Ended::Window);
            }
            if cancel.is_cancelled() {
                return Err(Failure::Cancelled);
            }
            let variants = self.db.read(move |c| super::saving_variants(c, ItemRef { kind: ItemKind::Channel, id: channel }, None, None)).await?;
            if variants.is_empty() {
                return Err(Failure::Permanent(super::SAVING_OFF.into()));
            }
            let (variant, provider) = variants[attempt % variants.len()].clone();
            let p = provider.clone();
            let limit = self.db.read(move |c| super::connection_limit(c, &p)).await?;
            let lease = match self.broker.acquire(&provider, broker::Use::Recording, limit, None) {
                Ok(l) => l,
                Err(busy) => {
                    self.note(id, &format!("Waiting for a free connection. {}", busy.message())).await;
                    pause(Duration::from_secs(5), deadline, cancel).await?;
                    continue;
                }
            };
            self.publish("connections");
            let before = sink.bytes;
            let result = match crate::playback::resolve_stream(&self.db, &self.sources, variant, cancel).await {
                Ok(r) => self.capture(&r.req, &mut sink, deadline, cancel).await,
                Err(e) => Err(Failure::from(e)),
            };
            drop(lease);
            self.publish("connections");
            let _ = sink.file.flush().await;
            self.save_bytes(&mut sink).await;
            let had_data = connected_before;
            connected_before = connected_before || sink.bytes > 0;
            match result {
                Ok(end) => {
                    let _ = sink.file.sync_all().await;
                    return Ok(end);
                }
                Err(Failure::Refused(m)) if sink.bytes == before && refusals >= if sink.bytes > 0 { MAX_REFUSALS } else { MAX_REFUSALS_AT_START } => {
                    let _ = sink.file.sync_all().await;
                    return Err(Failure::Refused(m));
                }
                Err(f @ (Failure::Transient(_) | Failure::Busy(_) | Failure::Refused(_))) => {
                    attempt += 1;
                    if sink.bytes > before {
                        (failures, refusals) = (0, 0);
                    }
                    failures += 1;
                    let refused = matches!(f, Failure::Refused(_));
                    if refused {
                        refusals += 1;
                    }
                    let m = f.message().to_owned();
                    if had_data || sink.bytes > 0 {
                        let _ = self.db.call(move |c| Ok(c.execute("UPDATE recordings SET reconnects = reconnects + 1 WHERE id = ?1", [id])?)).await;
                    }
                    self.note(id, &format!("Reconnecting: {m}")).await;
                    pause(retry_after(failures, refused), deadline, cancel).await?;
                }
                Err(other) => {
                    let _ = sink.file.sync_all().await;
                    return Err(other);
                }
            }
        }
    }

    /// Shows why a running recording is waiting.
    async fn note(&self, id: i64, message: &str) {
        let m = crate::logging::redact(message);
        let _ = self.db.call(move |c| Ok(c.execute("UPDATE recordings SET error = ?2, updated_at = unixepoch() WHERE id = ?1", params![id, m])?)).await;
        self.publish("recordings");
    }

    async fn save_bytes(&self, sink: &mut Sink) {
        sink.last_save = std::time::Instant::now();
        let (id, bytes) = (sink.id, sink.bytes as i64);
        let _ = self.db.call(move |c| Ok(c.execute("UPDATE recordings SET bytes = ?2, updated_at = unixepoch() WHERE id = ?1", params![id, bytes])?)).await;
        self.publish("recordings");
    }

    async fn progress(&self, sink: &mut Sink) {
        if sink.last_save.elapsed() >= Duration::from_secs(2) {
            let _ = sink.file.flush().await;
            self.save_bytes(sink).await;
        }
    }

    /// One connection: opens the stream (or its alternates) and writes until
    /// the deadline, an error, or a stop.
    async fn capture(&self, req: &StreamRequest, sink: &mut Sink, deadline: tokio::time::Instant, cancel: &CancellationToken) -> Result<Ended, Failure> {
        let mut last = Failure::Transient("the stream could not be opened".into());
        for url in std::iter::once(&req.url).chain(req.alternates.iter()) {
            let opened = match fetch::open(&self.http, req, url, None, cancel).await {
                Ok(o) => o,
                Err(Failure::Cancelled) => return Err(Failure::Cancelled),
                Err(e) => {
                    last = e;
                    continue;
                }
            };
            if !opened.resp.status().is_success() {
                last = fetch::status_failure(opened.resp.status());
                continue;
            }
            if fetch::is_web_page(&opened.resp) {
                last = Failure::Transient("the server returned a web page instead of the stream".into());
                continue;
            }
            let id = sink.id;
            let _ = self.db.call(move |c| Ok(c.execute("UPDATE recordings SET error = NULL WHERE id = ?1", [id])?)).await;
            self.publish("recordings");
            if fetch::is_playlist(&opened.resp, &opened.url) {
                return self.capture_hls(req, opened, sink, deadline, cancel).await;
            }
            return self.capture_stream(opened.resp, sink, deadline, cancel).await;
        }
        Err(last)
    }

    async fn capture_stream(&self, mut resp: reqwest::Response, sink: &mut Sink, deadline: tokio::time::Instant, cancel: &CancellationToken) -> Result<Ended, Failure> {
        loop {
            let chunk = tokio::select! {
                () = cancel.cancelled() => return Err(Failure::Cancelled),
                () = tokio::time::sleep_until(deadline) => return Ok(Ended::Window),
                c = resp.chunk() => c.map_err(|_| Failure::Transient("the connection dropped".into()))?,
            };
            let Some(chunk) = chunk else { return Err(Failure::Transient("the stream ended".into())) };
            if let Some(end) = sink.write(&chunk).await? {
                return Ok(end);
            }
            self.progress(sink).await;
        }
    }

    async fn capture_hls(
        &self,
        req: &StreamRequest,
        opened: fetch::Opened,
        sink: &mut Sink,
        deadline: tokio::time::Instant,
        cancel: &CancellationToken,
    ) -> Result<Ended, Failure> {
        let mut url = opened.url;
        let text = String::from_utf8_lossy(&fetch::body(opened.resp, 4 * 1024 * 1024, cancel).await?).into_owned();
        let mut media = match fetch::parse_playlist(&text, &url)? {
            Playlist::Media(m) => m,
            Playlist::Master(variants) => {
                // The best quality the stream offers.
                let (_, best) = variants.into_iter().max_by_key(|(bw, _)| *bw).ok_or_else(|| Failure::Permanent("The stream playlist is empty".into()))?;
                url = best;
                self.media_playlist(req, &url, cancel).await?
            }
        };
        let mut next: Option<u64> = None;
        let mut lost = 0u32;
        loop {
            let first = media.first_sequence;
            // Start at the newest segment: a recording begins now, not in the past.
            let from = next.unwrap_or_else(|| first + media.segments.len().saturating_sub(1) as u64);
            if from < first {
                tracing::warn!(id = sink.id, missed = first - from, "recording fell behind the live playlist");
            }
            let mut wrote = false;
            for (i, seg) in media.segments.iter().enumerate() {
                let seq = first + i as u64;
                if seq < from {
                    continue;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Ok(Ended::Window);
                }
                let opened = fetch::open(&self.http, req, seg.as_str(), None, cancel).await?;
                if fetch::is_gone(opened.resp.status()) && lost < fetch::MAX_LOST_SEGMENTS {
                    // One lost segment is a short gap, not the end of the recording.
                    lost += 1;
                    next = Some(seq + 1);
                    wrote = true;
                    let id = sink.id;
                    let _ = self.db.call(move |c| Ok(c.execute("UPDATE recordings SET reconnects = reconnects + 1 WHERE id = ?1", [id])?)).await;
                    continue;
                }
                if !opened.resp.status().is_success() {
                    return Err(fetch::status_failure(opened.resp.status()));
                }
                let data = fetch::body(opened.resp, SEGMENT_LIMIT, cancel).await?;
                if let Some(end) = sink.write(&data).await? {
                    return Ok(end);
                }
                lost = 0;
                next = Some(seq + 1);
                wrote = true;
            }
            self.progress(sink).await;
            if media.ended {
                return Err(Failure::Transient("the stream ended".into()));
            }
            let wait = if wrote { media.target_duration / 2.0 } else { media.target_duration / 3.0 };
            pause(Duration::from_secs_f64(wait.max(1.0)), deadline, cancel).await?;
            if tokio::time::Instant::now() >= deadline {
                return Ok(Ended::Window);
            }
            media = self.media_playlist(req, &url, cancel).await?;
        }
    }

    async fn media_playlist(&self, req: &StreamRequest, url: &reqwest::Url, cancel: &CancellationToken) -> Result<fetch::MediaPlaylist, Failure> {
        let opened = fetch::open(&self.http, req, url.as_str(), None, cancel).await?;
        if !opened.resp.status().is_success() {
            return Err(fetch::status_failure(opened.resp.status()));
        }
        let base = opened.url.clone();
        let text = String::from_utf8_lossy(&fetch::body(opened.resp, 4 * 1024 * 1024, cancel).await?).into_owned();
        match fetch::parse_playlist(&text, &base)? {
            Playlist::Media(m) => Ok(m),
            Playlist::Master(_) => Err(Failure::Permanent("The stream playlist could not be followed".into())),
        }
    }

    /// Schedules a recording (it starts at once if its window has begun).
    pub async fn recording_schedule(&self, req: RecordingRequest) -> AppResult<RecordingView> {
        let v = self
            .db
            .call(move |c| {
                let s = super::load_settings(c)?;
                schedule(c, &req, &s, super::now_ms())
            })
            .await?;
        self.publish("recordings");
        self.nudge();
        Ok(v)
    }

    pub async fn recording_now(&self, channel: i64) -> AppResult<RecordingView> {
        let v = self
            .db
            .call(move |c| {
                let s = super::load_settings(c)?;
                record_now(c, channel, &s, super::now_ms())
            })
            .await?;
        self.publish("recordings");
        self.nudge();
        Ok(v)
    }

    /// Ends a running recording now (keeping the file), or cancels a scheduled one.
    pub async fn recording_stop(&self, id: i64) -> AppResult<()> {
        let running = self.recordings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&id).cloned();
        if let Some(r) = running {
            r.request(Stop::Finish);
            return Ok(());
        }
        self.db
            .call(move |c| {
                c.execute(
                    "UPDATE recordings SET state = 'cancelled', finished_at = unixepoch(), updated_at = unixepoch() WHERE id = ?1 AND state = 'scheduled'",
                    [id],
                )?;
                Ok(())
            })
            .await?;
        self.publish("recordings");
        Ok(())
    }

    /// Removes a recording from the list, deleting its file when asked.
    pub async fn recording_remove(&self, id: i64, delete_file: bool) -> AppResult<()> {
        if self.recordings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&id) {
            return Err(AppError::InvalidInput("stop the recording before removing it".into()));
        }
        let path = self
            .db
            .call(move |c| {
                let p: Option<String> = c.query_row("SELECT path FROM recordings WHERE id = ?1", [id], |r| r.get(0)).optional()?.flatten();
                c.execute("DELETE FROM recordings WHERE id = ?1", [id])?;
                Ok(p)
            })
            .await?;
        if delete_file {
            if let Some(p) = path {
                match tokio::fs::remove_file(&p).await {
                    Ok(()) => {}
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e.into()),
                }
            }
        }
        self.publish("recordings");
        Ok(())
    }

    pub fn running_recordings(&self) -> Vec<i64> {
        self.recordings.lock().unwrap_or_else(std::sync::PoisonError::into_inner).keys().copied().collect()
    }
}
