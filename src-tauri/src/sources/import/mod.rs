//! Import pipeline: source → bounded pipe → parser → bounded batches → one
//! SQLite writer.
//!
//! ```text
//!  download (async) ──32 chunks──▶ parse (blocking) ──2 batches──▶ write (blocking, own connection)
//! ```
//!
//! Every stage waits when the next one is full, so memory stays bounded by
//! the pipe and batch sizes whatever the source size. The first batch is
//! small so a first import shows content quickly; later batches are larger
//! for throughput. A first import is progressive (each committed batch is
//! visible); a refresh is staged in a new generation and published
//! atomically, and a failed refresh leaves the previous catalog untouched.
//! Progress is reported through a [`Tracker`] at most every 250 ms, plus on
//! every phase change.

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{mpsc as smpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::Client;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use super::detect::{self, Strategy};
use super::m3u::{self, CredentialMask, Item, M3uParser, Mapped};
use super::{pipe, stalker, xtream, Origin, Sections, SourceSpec, XtreamAccount};
use crate::catalog::write::{self, ImportSession};
use crate::catalog::{CatalogBatch, ContentKind, ImportSummary};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::ids::PlaylistId;
use crate::net::{self, RequestProfile};

/// Rows in the first batch (fast first content).
pub const FIRST_BATCH: usize = 500;
/// Rows per batch afterwards (see the benchmark report for how it was chosen).
pub const DEFAULT_BATCH: usize = 10_000;
const EMIT_EVERY: Duration = Duration::from_millis(250);
const MAX_SAMPLES: usize = 20;
const WRITER_STOPPED: &str = "catalog writer stopped";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ImportPhase {
    /// Waiting for a job slot.
    Queued,
    Connecting,
    Authenticating,
    Downloading,
    Parsing,
    Importing,
    Finalizing,
    Ready,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SectionState {
    pub name: String,
    /// "pending" | "loading" | "ready" | "unchanged" (a refresh found the same list) | "failed"
    pub state: String,
    #[ts(type = "number")]
    pub items: u64,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MalformedSample {
    #[ts(type = "number")]
    pub line: u64,
    pub reason: String,
    pub snippet: String,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ImportProgress {
    pub playlist_id: PlaylistId,
    pub phase: ImportPhase,
    pub strategy: Option<String>,
    /// First import: rows appear while importing.
    pub progressive: bool,
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    /// Records read from the source so far.
    #[ts(type = "number")]
    pub parsed: u64,
    /// Committed so far.
    pub summary: ImportSummary,
    #[ts(type = "number")]
    pub elapsed_ms: u64,
    pub bytes_per_sec: f64,
    pub records_per_sec: f64,
    pub sections: Vec<SectionState>,
    pub message: Option<String>,
}

/// Stored in `playlists.stats` after an import.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ImportReport {
    #[serde(flatten)]
    pub summary: ImportSummary,
    pub strategy: String,
    pub warnings: Vec<String>,
    pub malformed_samples: Vec<MalformedSample>,
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number")]
    pub elapsed_ms: u64,
    #[ts(type = "number | null")]
    pub first_record_ms: Option<u64>,
    #[ts(type = "number | null")]
    pub first_commit_ms: Option<u64>,
    pub records_per_sec: f64,
}

pub type ProgressFn = Arc<dyn Fn(ImportProgress) + Send + Sync>;

#[derive(Debug, Clone, Copy)]
pub struct ImportOptions {
    pub batch_rows: usize,
    pub first_batch_rows: usize,
    pub sections: Sections,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self { batch_rows: DEFAULT_BATCH, first_batch_rows: FIRST_BATCH, sections: Sections::default() }
    }
}

mod details;
mod from_m3u;
mod from_stalker;
mod from_xtream;
mod tracker;
mod writer;

pub use details::*;
use from_m3u::*;
use from_stalker::*;
use from_xtream::*;
pub use tracker::*;
pub use writer::*;

/* ------------------------------------------------------------ pipeline */

pub struct ImportRequest<'a> {
    pub db: &'a Database,
    pub client: &'a Client,
    pub playlist: &'a PlaylistId,
    pub spec: &'a SourceSpec,
    pub cancel: &'a CancellationToken,
    pub progress: ProgressFn,
    pub options: ImportOptions,
}

/// Imports (or refreshes) one playlist from its source.
pub async fn run(req: ImportRequest<'_>) -> AppResult<ImportReport> {
    let tracker = Tracker::new(req.playlist.clone(), req.progress.clone());
    tracker.emit();
    let ticker_stop = CancellationToken::new();
    {
        let (t, stop) = (Arc::clone(&tracker), ticker_stop.clone());
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    () = stop.cancelled() => break,
                    () = tokio::time::sleep(Duration::from_millis(500)) => t.tick(),
                }
            }
        });
    }
    let result = run_inner(&req, &tracker).await;
    ticker_stop.cancel();
    let snap = tracker.snapshot();
    tracing::info!(
        ms = snap.elapsed_ms,
        bytes = snap.bytes,
        records = written(&snap.summary),
        ok = result.is_ok(),
        "import finished"
    );
    match &result {
        Ok(_) => tracker.phase(ImportPhase::Ready),
        Err(AppError::Cancelled) => tracker.phase(ImportPhase::Cancelled),
        Err(e) => {
            let message = crate::logging::redact(&e.to_string());
            tracing::warn!("import failed: {message}");
            tracker.lock().message = Some(message);
            tracker.phase(ImportPhase::Failed);
        }
    }
    result
}

async fn run_inner(req: &ImportRequest<'_>, tracker: &Arc<Tracker>) -> AppResult<ImportReport> {
    let s = req.options.sections;
    if !(s.live || s.movies || s.series) {
        return Err(AppError::InvalidInput("choose at least one of Live TV, Movies or Series to import".into()));
    }
    let looks_xtream = match req.spec {
        SourceSpec::Xtream { .. } | SourceSpec::Stalker { .. } => true,
        SourceSpec::M3u { origin: Origin::Url(u), .. } => detect::xtream_candidate(u).is_some(),
        SourceSpec::M3u { .. } => false,
    };
    if looks_xtream {
        tracker.phase(ImportPhase::Authenticating);
    }
    let strategy = match detect::detect(req.client, req.spec, req.cancel).await {
        Ok(s) => s,
        Err(e) => {
            if !matches!(e, AppError::Cancelled) {
                let (db, playlist, msg) = (req.db.clone(), req.playlist.clone(), e.to_string());
                let _ = db.call(move |c| crate::connections::mark_sync(c, &playlist, "error", Some(&msg))).await;
            }
            return Err(e);
        }
    };
    tracker.lock().strategy = Some(strategy.name().to_owned());
    // The account's stream limit (recordings, downloads, multi-view) and the
    // live formats it allows (which form playback tries first).
    if let Strategy::Xtream { status, .. } = &strategy {
        let formats = (!status.formats.is_empty()).then(|| serde_json::to_string(&status.formats)).transpose()?;
        let (db, playlist, max) = (req.db.clone(), req.playlist.clone(), status.max_connections);
        let saved = db
            .call(move |c| {
                Ok(c.execute(
                    "UPDATE providers SET reported_connections = ?2, reported_formats = ?3 WHERE id = (SELECT provider_id FROM playlists WHERE id = ?1)",
                    rusqlite::params![playlist, max, formats],
                )?)
            })
            .await;
        if let Err(e) = saved {
            tracing::warn!("could not store the account's connection limit and formats: {e}");
        }
    }

    // Begin the session on the import connection.
    let (db, playlist) = (req.db.clone(), req.playlist.clone());
    let (conn, session) = tokio::task::spawn_blocking(move || -> AppResult<(WriteConn, ImportSession)> {
        let mut conn = WriteConn::open(&db)?;
        let session = conn.with(|c| write::begin(c, &playlist))?;
        Ok((conn, session))
    })
    .await
    .map_err(join_error)??;
    {
        let mut s = tracker.lock();
        s.progressive = session.progressive;
        let w = req.options.sections;
        s.salt = format!("v{IMPORT_FORMAT}:{}{}{}:", u8::from(w.live), u8::from(w.movies), u8::from(w.series));
    }
    let progressive = session.progressive;
    if !progressive {
        let playlist = req.playlist.clone();
        let stored: Option<String> =
            req.db.read(move |c| Ok(c.query_row("SELECT content_fingerprints FROM playlists WHERE id = ?1", [playlist], |r| r.get(0))?)).await?;
        tracker.lock().previous_fingerprints = stored.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
    }
    tracker.phase(ImportPhase::Downloading);

    let (tx, rx) = smpsc::sync_channel::<CatalogBatch>(2);
    let writer = {
        let (t, cancel) = (Arc::clone(tracker), req.cancel.clone());
        tokio::task::spawn_blocking(move || writer_loop(conn, session, rx, t, cancel))
    };

    let profile = req.spec.profile().clone();
    let headers = req.spec.secret_headers().to_vec();
    let mut epg_url = None;
    let mut used = strategy.name().to_owned();
    // Sections a refresh could not list: the previous catalog keeps them.
    let mut keep: Vec<ContentKind> = Vec::new();
    let source_result: AppResult<()> = match &strategy {
        Strategy::M3u { origin, mask } => {
            import_m3u(req, tracker, origin, mask.clone(), &profile, &headers, tx.clone()).await.map(|e| epg_url = e)
        }
        Strategy::Xtream { account, m3u, .. } => {
            match import_xtream(req, tracker, account, &profile, &headers, tx.clone()).await {
                XtreamOutcome::Done { kept } => {
                    keep = kept;
                    Ok(())
                }
                XtreamOutcome::Failed(e) => Err(e),
                XtreamOutcome::Unusable(e) => match m3u {
                    Some(url) => {
                        tracker.warn(format!("The server's API lists could not be read ({e}); the account playlist was used instead"));
                        used = "xtream-m3u".into();
                        let mask = CredentialMask { username: Some(account.username.clone()), password: Some(account.password.clone()) };
                        import_m3u(req, tracker, &Origin::Url(url.clone()), mask, &profile, &headers, tx.clone()).await.map(|e| epg_url = e)
                    }
                    None => Err(e),
                },
            }
        }
        Strategy::Stalker { account } => import_stalker(req, tracker, account, &profile, &headers, tx.clone()).await,
    };
    drop(tx);
    let (mut conn, mut session, write_result) = writer.await.map_err(join_error)?;

    let mut outcome = match (source_result, write_result) {
        (Err(e), Err(w)) if is_writer_stopped(&e) => Err(w),
        (Err(e), _) => Err(e),
        (Ok(()), Err(w)) => Err(w),
        (Ok(()), Ok(())) => Ok(()),
    };
    if outcome.is_ok() && req.cancel.is_cancelled() {
        outcome = Err(AppError::Cancelled);
    }
    // Every part of the source is exactly as last imported: keep the catalog
    // as it is, with no new generation to write, publish or delete.
    let parts: Vec<&str> = match (&strategy, used.as_str()) {
        (_, "xtream-m3u") | (Strategy::M3u { .. }, _) => vec![M3U_PART],
        (Strategy::Xtream { .. }, _) => Section::ALL.into_iter().filter(|s| s.enabled(req.options.sections)).map(Section::part).collect(),
        _ => Vec::new(),
    };
    if outcome.is_ok() && !progressive && !parts.is_empty() && parts.iter().all(|p| tracker.is_unchanged(p)) {
        tracker.phase(ImportPhase::Finalizing);
        let playlist = req.playlist.clone();
        let stats: Option<String> = tokio::task::spawn_blocking(move || {
            conn.with(|c| {
                session.unchanged(c)?;
                Ok(c.query_row("SELECT stats FROM playlists WHERE id = ?1", [playlist], |r| r.get(0))?)
            })
        })
        .await
        .map_err(join_error)??;
        let mut report: ImportReport = stats.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        report.bytes = tracker.bytes.load(Ordering::Relaxed);
        report.elapsed_ms = tracker.start.elapsed().as_millis() as u64;
        tracing::info!(playlist = %req.playlist, "refresh: the source is unchanged; the catalog was kept");
        return Ok(report);
    }
    if outcome.is_ok() && !keep.is_empty() {
        let kinds = keep.clone();
        let kept = tokio::task::spawn_blocking(move || {
            let r = conn.with(|c| session.keep_previous(c, &kinds));
            (conn, session, r)
        })
        .await
        .map_err(join_error)?;
        (conn, session) = (kept.0, kept.1);
        if let Err(e) = kept.2 {
            outcome = Err(e);
        }
    }
    if outcome.is_ok() && written(&session.summary) == 0 {
        outcome = Err(AppError::Provider("the source returned no channels, movies or series".into()));
    }

    tracker.phase(ImportPhase::Finalizing);
    let warnings = tracker.lock().warnings.clone();
    match outcome {
        Ok(()) => {
            session.summary.malformed = tracker.malformed.load(Ordering::Relaxed) as u32;
            session.warning = (!warnings.is_empty()).then(|| warnings.join(" · "));
            let summary_for_report = session.summary.clone();
            let report = tracker.report(summary_for_report, &used);
            let report_json = serde_json::to_string(&report)?;
            let playlist = req.playlist.clone();
            // What this import read, plus the previous fingerprints of sections
            // it kept after failing to read them (their rows are those).
            let fingerprints = {
                let s = tracker.lock();
                let mut all = s.fingerprints.clone();
                for kind in &keep {
                    let part = Section::of_kind(*kind).part();
                    if let (false, Some(f)) = (all.contains_key(part), s.previous_fingerprints.get(part)) {
                        all.insert(part.to_owned(), f.clone());
                    }
                }
                serde_json::to_string(&all)?
            };
            tokio::task::spawn_blocking(move || {
                conn.with(|c| {
                    session.publish(c, &used)?;
                    c.execute(
                        "UPDATE playlists SET stats = ?2, epg_url = coalesce(?3, epg_url), content_fingerprints = ?4 WHERE id = ?1",
                        params![playlist, report_json, epg_url, fingerprints],
                    )?;
                    Ok(())
                })
            })
            .await
            .map_err(join_error)??;
            Ok(report)
        }
        Err(e) => {
            let err_copy = clone_error(&e);
            tokio::task::spawn_blocking(move || conn.with(|c| session.fail(c, &err_copy))).await.map_err(join_error)??;
            Err(e)
        }
    }
}

fn join_error(e: tokio::task::JoinError) -> AppError {
    AppError::Internal(format!("import task failed: {e}"))
}

fn clone_error(e: &AppError) -> AppError {
    match e {
        AppError::Cancelled => AppError::Cancelled,
        AppError::Unauthorized(m) => AppError::Unauthorized(m.clone()),
        AppError::InvalidInput(m) => AppError::InvalidInput(m.clone()),
        AppError::Provider(m) => AppError::Provider(m.clone()),
        other => AppError::Internal(other.to_string()),
    }
}
