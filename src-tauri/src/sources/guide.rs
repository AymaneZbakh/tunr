//! Guide (XMLTV) import for one playlist.
//!
//! Download → bounded pipe → streaming parser → batched transactions, all on
//! the import connection so catalog reads never wait. Each run stamps the rows
//! it writes; programmes from earlier runs are removed only once the whole run
//! succeeded, so a failed or cancelled refresh keeps the previous guide.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use reqwest::{Client, Url};
use rusqlite::params;
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use super::import::WriteConn;
use super::xmltv::{self, GuideFilter, GuideStats};
use super::{pipe, Origin, SourceSpec};
use crate::catalog::epg::{self, GuideChannelIn, GuideOwner, ProgramIn};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::ids::PlaylistId;
use crate::net::{self, RequestProfile};

pub const GUIDE_JOB: &str = "epg.import";
pub const CUSTOM_GUIDE_JOB: &str = "epg.custom";
/// Programmes kept ahead of now.
const KEEP_AHEAD: Duration = Duration::from_secs(14 * 86_400);
const BATCH: usize = 5_000;
const EMIT_EVERY: Duration = Duration::from_millis(250);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum GuidePhase {
    Queued,
    Downloading,
    Ready,
    Failed,
    Cancelled,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GuideProgress {
    pub playlist_id: PlaylistId,
    pub phase: GuidePhase,
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number | null")]
    pub total_bytes: Option<u64>,
    /// Programmes stored so far.
    #[ts(type = "number")]
    pub programmes: u64,
    pub message: Option<String>,
}

impl GuideProgress {
    pub fn idle(playlist: &PlaylistId, phase: GuidePhase) -> Self {
        Self { playlist_id: playlist.clone(), phase, bytes: 0, total_bytes: None, programmes: 0, message: None }
    }
}

pub type GuideProgressFn = Arc<dyn Fn(GuideProgress) + Send + Sync>;

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GuideReport {
    #[serde(flatten)]
    pub stats: GuideStats,
    /// Channels of the playlist that name a guide id.
    pub channels_wanted: u32,
    #[ts(type = "number")]
    pub bytes: u64,
    #[ts(type = "number")]
    pub removed: u64,
    #[ts(type = "number")]
    pub elapsed_ms: u64,
}

/// Where a playlist's guide comes from, and whether the source's secret
/// headers may be sent there (only to the source's own origin).
#[derive(Debug, Clone, PartialEq)]
pub struct GuideUrl {
    pub url: String,
    pub send_secrets: bool,
}

/// Xtream accounts publish `xmltv.php`; M3U playlists may name guides in their
/// header (`url-tvg`, comma separated).
pub fn guide_urls(spec: &SourceSpec, header_url: Option<&str>) -> Vec<GuideUrl> {
    if let SourceSpec::Xtream { account, .. } = spec {
        let mut url = account.base.join("xmltv.php").unwrap_or_else(|_| account.base.clone());
        url.query_pairs_mut().append_pair("username", &account.username).append_pair("password", &account.password);
        return vec![GuideUrl { url: url.into(), send_secrets: true }];
    }
    let source_origin = match spec {
        SourceSpec::M3u { origin: Origin::Url(u), .. } => Url::parse(u).ok().map(|u| u.origin()),
        _ => None,
    };
    header_url
        .unwrap_or("")
        .split(',')
        .filter_map(|s| Url::parse(s.trim()).ok())
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .map(|u| GuideUrl { send_secrets: source_origin.as_ref() == Some(&u.origin()), url: u.into() })
        .collect()
}

pub struct GuideRequest<'a> {
    pub db: &'a Database,
    pub client: &'a Client,
    pub playlist: &'a PlaylistId,
    pub spec: &'a SourceSpec,
    pub cancel: &'a CancellationToken,
    pub progress: GuideProgressFn,
}

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64)
}

/// Imports the playlist's guide. Returns `Ok(None)` when it has none.
pub async fn run(req: GuideRequest<'_>) -> AppResult<Option<GuideReport>> {
    let started = Instant::now();
    let playlist = req.playlist.clone();
    let owner = GuideOwner::Playlist(req.playlist.clone());
    let read_owner = owner.clone();
    let (header_url, wanted, previous, last_stamp) = req
        .db
        .read(move |c| {
            let (url, status): (Option<String>, String) =
                c.query_row("SELECT epg_url, epg_status FROM playlists WHERE id = ?1", [&playlist], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok((url, epg::wanted_guide_ids(c, &playlist)?, status, epg::last_stamp(c, &read_owner)?))
        })
        .await?;
    let urls = guide_urls(req.spec, header_url.as_deref());
    if urls.is_empty() {
        return Ok(None);
    }
    let set_status = |status: &'static str, error: Option<String>, stats: Option<String>| {
        let (db, playlist) = (req.db.clone(), req.playlist.clone());
        async move {
            db.call(move |c| {
                c.execute(
                    "UPDATE playlists SET epg_status = ?2, epg_error = ?3,
                        epg_stats = coalesce(?4, epg_stats),
                        epg_synced_at = CASE WHEN ?2 = 'ok' AND ?4 IS NOT NULL THEN unixepoch() ELSE epg_synced_at END
                     WHERE id = ?1",
                    params![playlist, status, error, stats],
                )?;
                Ok(())
            })
            .await
        }
    };
    if wanted.is_empty() {
        let report = GuideReport { stats: GuideStats::default(), channels_wanted: 0, bytes: 0, removed: 0, elapsed_ms: 0 };
        set_status("ok", Some("No channel in this source names a guide id".into()), Some(serde_json::to_string(&report)?)).await?;
        return Ok(Some(report));
    }
    set_status("syncing", None, None).await?;
    (req.progress)(GuideProgress::idle(req.playlist, GuidePhase::Downloading));

    // Strictly newer than any earlier run, even if the clock went back.
    let stamp = now_ms().max(last_stamp + 1);
    let tick: TickFn = {
        let (progress, playlist) = (Arc::clone(&req.progress), req.playlist.clone());
        Arc::new(move |bytes, total_bytes, programmes| {
            progress(GuideProgress { playlist_id: playlist.clone(), phase: GuidePhase::Downloading, bytes, total_bytes, programmes, message: None })
        })
    };
    let run = ImportRun {
        db: req.db,
        client: req.client,
        cancel: req.cancel,
        owner,
        profile: req.spec.profile().clone(),
        secrets: req.spec.secret_headers().to_vec(),
        tick,
    };
    let result = import_all(&run, &urls, Arc::new(wanted), stamp, started).await;
    match &result {
        Ok(report) => {
            set_status("ok", None, Some(serde_json::to_string(report)?)).await?;
            let mut p = GuideProgress::idle(req.playlist, GuidePhase::Ready);
            p.programmes = report.stats.kept;
            p.bytes = report.bytes;
            (req.progress)(p);
        }
        Err(AppError::Cancelled) => {
            set_status(restored_status(&previous), None, None).await?;
            (req.progress)(GuideProgress::idle(req.playlist, GuidePhase::Cancelled));
        }
        Err(e) => {
            let message = crate::logging::redact(&e.to_string());
            set_status("error", Some(message.clone()), None).await?;
            let mut p = GuideProgress::idle(req.playlist, GuidePhase::Failed);
            p.message = Some(message);
            (req.progress)(p);
        }
    }
    result.map(Some)
}

fn restored_status(previous: &str) -> &'static str {
    match previous {
        "ok" => "ok",
        "error" => "error",
        _ => "never",
    }
}

/// Imports a guide the user added (any XMLTV address). Programmes are kept for
/// every channel of every enabled source (and mapped channels); the guide's
/// channel list is kept whole, for mapping by hand. No source credentials are
/// ever sent to it.
pub async fn run_custom(db: &Database, client: &Client, guide_id: i64, cancel: &CancellationToken) -> AppResult<GuideReport> {
    let started = Instant::now();
    let owner = GuideOwner::Custom(guide_id);
    let read_owner = owner.clone();
    let (url, wanted, previous, last_stamp) = db
        .read(move |c| {
            let (url, status): (String, String) =
                c.query_row("SELECT url, status FROM guide_sources WHERE id = ?1", [guide_id], |r| Ok((r.get(0)?, r.get(1)?)))?;
            Ok((url, epg::wanted_guide_ids_all(c)?, status, epg::last_stamp(c, &read_owner)?))
        })
        .await?;
    let set_status = |status: &'static str, error: Option<String>, stats: Option<String>| {
        let db = db.clone();
        async move {
            db.call(move |c| {
                c.execute(
                    "UPDATE guide_sources SET status = ?2, error = ?3, stats = coalesce(?4, stats),
                        synced_at = CASE WHEN ?2 = 'ok' AND ?4 IS NOT NULL THEN unixepoch() ELSE synced_at END
                     WHERE id = ?1",
                    params![guide_id, status, error, stats],
                )?;
                Ok(())
            })
            .await
        }
    };
    set_status("syncing", None, None).await?;
    let stamp = now_ms().max(last_stamp + 1);
    let run = ImportRun { db, client, cancel, owner, profile: RequestProfile::default(), secrets: Vec::new(), tick: Arc::new(|_, _, _| {}) };
    let result = import_all(&run, &[GuideUrl { url, send_secrets: false }], Arc::new(wanted), stamp, started).await;
    match &result {
        Ok(report) => set_status("ok", None, Some(serde_json::to_string(report)?)).await?,
        Err(AppError::Cancelled) => set_status(restored_status(&previous), None, None).await?,
        Err(e) => set_status("error", Some(crate::logging::redact(&e.to_string())), None).await?,
    }
    result
}

/// Bytes read, total bytes (if known), programmes stored.
type TickFn = Arc<dyn Fn(u64, Option<u64>, u64) + Send + Sync>;

struct ImportRun<'a> {
    db: &'a Database,
    client: &'a Client,
    cancel: &'a CancellationToken,
    owner: GuideOwner,
    profile: RequestProfile,
    secrets: Vec<(String, String)>,
    tick: TickFn,
}

async fn import_all(
    req: &ImportRun<'_>,
    urls: &[GuideUrl],
    wanted: Arc<std::collections::HashMap<String, String>>,
    stamp: i64,
    started: Instant,
) -> AppResult<GuideReport> {
    let now = now_ms();
    // Past programmes ("what was on"), as far back as catch-up reaches.
    let past_days = req.db.read(|c| epg::past_days(c, 1)).await?;
    let (from_ms, to_ms) = (now - past_days * 86_400_000, now + KEEP_AHEAD.as_millis() as i64);
    let bytes = Arc::new(AtomicU64::new(0));
    let stored = Arc::new(AtomicU64::new(0));
    let mut total = GuideStats::default();

    // One writer connection for the whole run.
    let db = req.db.clone();
    let mut conn = Some(tokio::task::spawn_blocking(move || WriteConn::open(&db)).await.map_err(join_error)??);

    for target in urls {
        let headers: &[(String, String)] = if target.send_secrets { &req.secrets } else { &[] };
        let resp = net::send(req.client, &target.url, &req.profile, headers, req.cancel).await?;
        let total_bytes = resp.content_length();
        let (ptx, reader) = pipe::channel(pipe::PIPE_CHUNKS);

        let parse = {
            let (wanted, cancel, owner) = (Arc::clone(&wanted), req.cancel.clone(), req.owner.clone());
            let (stored, bytes_seen, tick) = (Arc::clone(&stored), Arc::clone(&bytes), Arc::clone(&req.tick));
            let mut conn = conn.take().ok_or_else(|| AppError::Internal("guide writer missing".into()))?;
            tokio::task::spawn_blocking(move || {
                let result = (|| -> AppResult<GuideStats> {
                    let input = xmltv::open(reader).map_err(|e| AppError::Provider(format!("could not read the guide: {e}")))?;
                    let filter = GuideFilter { channels: &wanted, from_ms, to_ms };
                    let mut batch: Vec<ProgramIn> = Vec::with_capacity(BATCH);
                    let mut channels: Vec<GuideChannelIn> = Vec::new();
                    let mut last_emit = Instant::now();
                    let flush = |batch: &mut Vec<ProgramIn>, conn: &mut WriteConn| -> AppResult<()> {
                        if batch.is_empty() {
                            return Ok(());
                        }
                        if cancel.is_cancelled() {
                            return Err(AppError::Cancelled);
                        }
                        conn.with(|c| epg::write_guide_batch(c, &owner, stamp, batch))?;
                        stored.fetch_add(batch.len() as u64, Ordering::Relaxed);
                        batch.clear();
                        Ok(())
                    };
                    let stats = xmltv::parse_full(
                        input,
                        &filter,
                        &cancel,
                        |c| {
                            channels.push(c);
                            Ok(())
                        },
                        |p| {
                            batch.push(p);
                            if batch.len() >= BATCH {
                                flush(&mut batch, &mut conn)?;
                                if last_emit.elapsed() >= EMIT_EVERY {
                                    last_emit = Instant::now();
                                    tick(bytes_seen.load(Ordering::Relaxed), total_bytes, stored.load(Ordering::Relaxed));
                                }
                            }
                            Ok(())
                        },
                    )?;
                    flush(&mut batch, &mut conn)?;
                    for chunk in channels.chunks(BATCH) {
                        conn.with(|c| epg::write_guide_channels(c, &owner, stamp, chunk))?;
                    }
                    Ok(stats)
                })();
                (conn, result)
            })
        };
        let counted = Arc::clone(&bytes);
        let base = bytes.load(Ordering::Relaxed);
        let pumped = pipe::pump_response(resp, ptx, net::PLAYLIST_LIMIT, req.cancel, &move |n| counted.store(base + n, Ordering::Relaxed)).await;
        let (back, parsed) = parse.await.map_err(join_error)?;
        conn = Some(back);
        pumped?;
        let stats = parsed?;
        total.channels += stats.channels;
        total.programmes += stats.programmes;
        total.kept += stats.kept;
        total.other_channels += stats.other_channels;
        total.outside_window += stats.outside_window;
        total.malformed += stats.malformed;
    }
    if req.cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    let owner = req.owner.clone();
    let mut conn = conn.ok_or_else(|| AppError::Internal("guide writer missing".into()))?;
    let removed = tokio::task::spawn_blocking(move || conn.with(|c| epg::finish_guide(c, &owner, stamp, now))).await.map_err(join_error)??;
    Ok(GuideReport {
        stats: total,
        channels_wanted: wanted.len() as u32,
        bytes: bytes.load(Ordering::Relaxed),
        removed: u64::from(removed),
        elapsed_ms: started.elapsed().as_millis() as u64,
    })
}

fn join_error(e: tokio::task::JoinError) -> AppError {
    AppError::Internal(format!("guide task failed: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::XtreamAccount;

    #[test]
    fn guide_sources_and_secret_scope() {
        let m3u = SourceSpec::M3u {
            origin: Origin::Url("https://prov.example/get.php".into()),
            profile: RequestProfile::default(),
            secret_headers: vec![],
        };
        let urls = guide_urls(&m3u, Some("https://prov.example/epg.xml.gz, http://other.example/g.xml,ftp://x/y, nonsense"));
        assert_eq!(
            urls,
            [
                GuideUrl { url: "https://prov.example/epg.xml.gz".into(), send_secrets: true },
                GuideUrl { url: "http://other.example/g.xml".into(), send_secrets: false },
            ]
        );
        assert!(guide_urls(&m3u, None).is_empty());

        let xt = SourceSpec::Xtream {
            account: XtreamAccount { base: Url::parse("http://srv.example:8080/").unwrap(), username: "u".into(), password: "p&q".into() },
            profile: RequestProfile::default(),
            secret_headers: vec![],
        };
        let urls = guide_urls(&xt, Some("http://ignored.example/x.xml"));
        assert_eq!(urls, [GuideUrl { url: "http://srv.example:8080/xmltv.php?username=u&password=p%26q".into(), send_secrets: true }]);
    }
}
