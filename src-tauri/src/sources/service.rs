//! Source service: runs imports as jobs, keeps the live progress of each
//! playlist for the UI, tests connections and loads details on demand.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};

use reqwest::Client;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use super::detect::{self, Strategy};
use super::guide::{self, GuidePhase, GuideProgress, GuideRequest, CUSTOM_GUIDE_JOB, GUIDE_JOB};
use super::import::{self, ImportOptions, ImportPhase, ImportProgress, ImportRequest};
use super::xtream::AccountStatus;
use super::{Origin, Sections, SourceConfig, SourceSpec};
use crate::catalog::ImportSummary;
use crate::connections::{self, ProviderInput, ProviderKind, SecretVault};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::ids::{JobId, PlaylistId, ProviderId, SeriesId};
use crate::jobs::{JobContext, JobService};
use crate::net;

pub const IMPORT_JOB: &str = "source.import";
const VOD_INFO_TTL: i64 = 7 * 86_400;

type Emit = Arc<dyn Fn(&ImportProgress) + Send + Sync>;
type GuideEmit = Arc<dyn Fn(&GuideProgress) + Send + Sync>;

struct GuideLive {
    job: Option<JobId>,
    progress: GuideProgress,
}

struct Live {
    job: Option<JobId>,
    progress: ImportProgress,
}

pub struct SourceService {
    db: Database,
    vault: Arc<dyn SecretVault>,
    http: Client,
    live: Mutex<HashMap<PlaylistId, Live>>,
    emit: RwLock<Option<Emit>>,
    guides: Mutex<HashMap<PlaylistId, GuideLive>>,
    guide_emit: RwLock<Option<GuideEmit>>,
    /// Guides the user added that have a queued or running refresh.
    custom_guides: Mutex<HashMap<i64, JobId>>,
    /// Hosts the sources are on, for artwork from the home network.
    hosts: Arc<crate::images::LocalHosts>,
}

/// Result of "Test connection".
#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourceTest {
    /// "xtream", "m3u" or "stalker".
    pub strategy: String,
    pub account: Option<AccountStatus>,
    pub message: String,
}

/// A playlist the background refresh should update.
#[derive(Debug, Clone, PartialEq)]
pub struct RefreshDue {
    pub playlist: PlaylistId,
    pub catalog: bool,
    pub guide: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ImportPayload {
    playlist_id: PlaylistId,
}

fn idle_progress(playlist: &PlaylistId, phase: ImportPhase) -> ImportProgress {
    ImportProgress {
        playlist_id: playlist.clone(),
        phase,
        strategy: None,
        progressive: false,
        bytes: 0,
        total_bytes: None,
        parsed: 0,
        summary: ImportSummary::default(),
        elapsed_ms: 0,
        bytes_per_sec: 0.0,
        records_per_sec: 0.0,
        sections: Vec::new(),
        message: None,
    }
}

fn is_active(p: ImportPhase) -> bool {
    !matches!(p, ImportPhase::Ready | ImportPhase::Failed | ImportPhase::Cancelled)
}

impl SourceService {
    pub fn new(db: Database, vault: Arc<dyn SecretVault>) -> AppResult<Arc<Self>> {
        Ok(Arc::new(Self { db, vault, http: net::build_client()?, live: Mutex::default(), emit: RwLock::new(None), guides: Mutex::default(), guide_emit: RwLock::new(None), custom_guides: Mutex::default(), hosts: Arc::default() }))
    }

    /// Hosts the sources are on (learned as their settings are loaded).
    pub fn hosts(&self) -> Arc<crate::images::LocalHosts> {
        Arc::clone(&self.hosts)
    }

    /// Loads every enabled source's settings once, to learn their hosts.
    pub async fn learn_hosts(&self) {
        let ids = self.db.read(|c| {
            let mut stmt = c.prepare("SELECT p.id FROM playlists p JOIN providers pr ON pr.id = p.provider_id WHERE pr.enabled = 1")?;
            let ids = stmt.query_map([], |r| r.get::<_, PlaylistId>(0))?.collect::<Result<Vec<_>, _>>()?;
            Ok(ids)
        });
        for id in ids.await.unwrap_or_default() {
            let _ = self.spec_for(&id).await;
        }
    }

    pub fn http(&self) -> &Client {
        &self.http
    }

    pub fn set_emitter(&self, emit: Emit) {
        *self.emit.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(emit);
    }

    fn publish(&self, p: ImportProgress) {
        if let Some(e) = self.emit.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            e(&p);
        }
        let mut live = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match live.get_mut(&p.playlist_id) {
            Some(l) => l.progress = p,
            None => {
                live.insert(p.playlist_id.clone(), Live { job: None, progress: p });
            }
        }
    }

    /// Latest progress of every playlist imported this session.
    pub fn progress(&self) -> Vec<ImportProgress> {
        self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner).values().map(|l| l.progress.clone()).collect()
    }

    /// Loads a playlist's source settings and secrets.
    pub async fn spec_for(&self, playlist: &PlaylistId) -> AppResult<SourceSpec> {
        let (vault, playlist) = (Arc::clone(&self.vault), playlist.clone());
        let spec = self
            .db
            .call(move |c| {
                let row: Option<(ProviderId, String, String, bool)> = c
                    .query_row(
                        "SELECT pr.id, pr.kind, pr.config, pr.enabled FROM playlists p JOIN providers pr ON pr.id = p.provider_id WHERE p.id = ?1",
                        [&playlist],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let Some((provider, kind, config, enabled)) = row else {
                    return Err(AppError::InvalidInput("unknown playlist".into()));
                };
                if !enabled {
                    return Err(AppError::InvalidInput("this source is disabled".into()));
                }
                let kind: ProviderKind = serde_json::from_value(Value::String(kind))?;
                let secret = connections::secret(c, vault.as_ref(), &provider)?;
                SourceSpec::from_provider(kind, &serde_json::from_str(&config)?, secret.as_ref())
            })
            .await?;
        let address = match &spec {
            SourceSpec::M3u { origin: Origin::Url(url), .. } => reqwest::Url::parse(url).ok(),
            SourceSpec::M3u { origin: Origin::File(_), .. } => None,
            SourceSpec::Xtream { account, .. } => Some(account.base.clone()),
            SourceSpec::Stalker { account, .. } => Some(account.portal.clone()),
        };
        if let Some(address) = address {
            self.hosts.learn(&address);
        }
        Ok(spec)
    }

    /// The catalog sections a playlist's source is set to import (all when unreadable).
    async fn sections_for(&self, playlist: &PlaylistId) -> Sections {
        let playlist = playlist.clone();
        let config = self
            .db
            .call(move |c| {
                Ok(c.query_row(
                    "SELECT pr.config FROM playlists p JOIN providers pr ON pr.id = p.provider_id WHERE p.id = ?1",
                    [&playlist],
                    |r| r.get::<_, String>(0),
                )?)
            })
            .await;
        config.ok().and_then(|c| serde_json::from_str::<SourceConfig>(&c).ok()).map(|c| c.sections).unwrap_or_default()
    }

    /// Queues an import (first load or refresh) unless one is already queued or running.
    pub async fn enqueue_import(&self, jobs: &JobService, playlist: &PlaylistId) -> AppResult<JobId> {
        {
            let live = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(l) = live.get(playlist) {
                if is_active(l.progress.phase) {
                    if let Some(job) = &l.job {
                        return Ok(job.clone());
                    }
                }
            }
        }
        let job = jobs.enqueue(IMPORT_JOB, json!({ "playlistId": playlist }), 0).await?;
        let progress = idle_progress(playlist, ImportPhase::Queued);
        {
            let mut live = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // It may have started, or even finished, already: it reports for itself.
            if live.get(playlist).is_some_and(|l| l.job.as_ref() == Some(&job)) {
                return Ok(job);
            }
            live.insert(playlist.clone(), Live { job: Some(job.clone()), progress: progress.clone() });
        }
        if let Some(e) = self.emit.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            e(&progress);
        }
        Ok(job)
    }

    pub async fn cancel(&self, jobs: &JobService, playlist: &PlaylistId) -> AppResult<bool> {
        let job = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(playlist).and_then(|l| l.job.clone());
        match job {
            Some(j) => {
                let cancelled = jobs.cancel(&j).await?;
                // A queued job never runs, so report it here.
                let phase = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(playlist).map(|l| l.progress.phase);
                if cancelled && phase == Some(ImportPhase::Queued) {
                    self.publish(idle_progress(playlist, ImportPhase::Cancelled));
                }
                Ok(cancelled)
            }
            None => Ok(false),
        }
    }

    /// Job handler for [`IMPORT_JOB`].
    pub async fn run_job(self: Arc<Self>, ctx: JobContext) -> AppResult<Option<String>> {
        let payload: ImportPayload =
            serde_json::from_value(ctx.payload.clone()).map_err(|_| AppError::InvalidInput("invalid import payload".into()))?;
        let playlist = payload.playlist_id;
        {
            let mut live = self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let entry = live.entry(playlist.clone()).or_insert_with(|| Live { job: None, progress: idle_progress(&playlist, ImportPhase::Connecting) });
            entry.job = Some(ctx.id.clone());
        }
        let spec = match self.spec_for(&playlist).await {
            Ok(s) => s,
            Err(e) => {
                let mut p = idle_progress(&playlist, ImportPhase::Failed);
                p.message = Some(e.to_string());
                self.publish(p);
                return Err(e);
            }
        };
        let me = Arc::clone(&self);
        let job_ctx = ctx.clone();
        let last_phase = Arc::new(Mutex::new(None::<ImportPhase>));
        let progress: import::ProgressFn = Arc::new(move |p: ImportProgress| {
            // Job rows only record phase changes; the UI gets every event.
            let changed = {
                let mut last = last_phase.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                let changed = *last != Some(p.phase);
                *last = Some(p.phase);
                changed
            };
            if changed {
                let (ctx, label) = (job_ctx.clone(), format!("{:?}", p.phase));
                tokio::spawn(async move {
                    let _ = ctx.progress(None, &label).await;
                });
            }
            me.publish(p);
        });
        let report = import::run(ImportRequest {
            db: &self.db,
            client: &self.http,
            playlist: &playlist,
            spec: &spec,
            cancel: &ctx.cancel,
            progress,
            options: ImportOptions { sections: self.sections_for(&playlist).await, ..ImportOptions::default() },
        })
        .await?;
        if let Err(e) = self.enqueue_guide(ctx.jobs(), &playlist).await {
            tracing::warn!("could not queue the guide import: {e}");
        }
        let s = &report.summary;
        Ok(Some(format!(
            "{} channels, {} movies, {} series, {} episodes in {:.1}s",
            s.channels,
            s.movies,
            s.series,
            s.episodes,
            report.elapsed_ms as f64 / 1000.0
        )))
    }

    pub fn set_guide_emitter(&self, emit: GuideEmit) {
        *self.guide_emit.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(emit);
    }

    fn publish_guide(&self, p: GuideProgress) {
        if let Some(e) = self.guide_emit.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            e(&p);
        }
        let mut guides = self.guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        match guides.get_mut(&p.playlist_id) {
            Some(g) => g.progress = p,
            None => {
                guides.insert(p.playlist_id.clone(), GuideLive { job: None, progress: p });
            }
        }
    }

    /// Latest guide progress of every playlist this session.
    pub fn guide_progress(&self) -> Vec<GuideProgress> {
        self.guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).values().map(|g| g.progress.clone()).collect()
    }

    /// Queues a guide import unless one is already queued or running.
    pub async fn enqueue_guide(&self, jobs: &JobService, playlist: &PlaylistId) -> AppResult<JobId> {
        {
            let guides = self.guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(GuideLive { job: Some(job), progress }) = guides.get(playlist) {
                if matches!(progress.phase, GuidePhase::Queued | GuidePhase::Downloading) {
                    return Ok(job.clone());
                }
            }
        }
        let job = jobs.enqueue(GUIDE_JOB, json!({ "playlistId": playlist }), 0).await?;
        let progress = GuideProgress::idle(playlist, GuidePhase::Queued);
        {
            let mut guides = self.guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            // As above: a job that already started reports for itself.
            if guides.get(playlist).is_some_and(|g| g.job.as_ref() == Some(&job)) {
                return Ok(job);
            }
            guides.insert(playlist.clone(), GuideLive { job: Some(job.clone()), progress: progress.clone() });
        }
        if let Some(e) = self.guide_emit.read().unwrap_or_else(std::sync::PoisonError::into_inner).as_ref() {
            e(&progress);
        }
        Ok(job)
    }

    pub async fn cancel_guide(&self, jobs: &JobService, playlist: &PlaylistId) -> AppResult<bool> {
        let job = self.guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(playlist).and_then(|g| g.job.clone());
        let Some(job) = job else { return Ok(false) };
        let cancelled = jobs.cancel(&job).await?;
        let queued = self.guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(playlist).map(|g| g.progress.phase) == Some(GuidePhase::Queued);
        if cancelled && queued {
            self.publish_guide(GuideProgress::idle(playlist, GuidePhase::Cancelled));
        }
        Ok(cancelled)
    }

    /// Job handler for [`GUIDE_JOB`].
    pub async fn run_guide_job(self: Arc<Self>, ctx: JobContext) -> AppResult<Option<String>> {
        let payload: ImportPayload =
            serde_json::from_value(ctx.payload.clone()).map_err(|_| AppError::InvalidInput("invalid guide payload".into()))?;
        let playlist = payload.playlist_id;
        self.guides
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .entry(playlist.clone())
            .or_insert_with(|| GuideLive { job: None, progress: GuideProgress::idle(&playlist, GuidePhase::Queued) })
            .job = Some(ctx.id.clone());
        let spec = match self.spec_for(&playlist).await {
            Ok(s) => s,
            Err(e) => {
                let mut p = GuideProgress::idle(&playlist, GuidePhase::Failed);
                p.message = Some(e.to_string());
                self.publish_guide(p);
                return Err(e);
            }
        };
        let me = Arc::clone(&self);
        let report = guide::run(GuideRequest {
            db: &self.db,
            client: &self.http,
            playlist: &playlist,
            spec: &spec,
            cancel: &ctx.cancel,
            progress: Arc::new(move |p| me.publish_guide(p)),
        })
        .await;
        // It may have ended without a word (no guide to read): while it seems to
        // be waiting, background refresh holds back every other source.
        if self.guide_active(&playlist) {
            self.publish_guide(match &report {
                Ok(_) => GuideProgress::idle(&playlist, GuidePhase::Ready),
                Err(AppError::Cancelled) => GuideProgress::idle(&playlist, GuidePhase::Cancelled),
                Err(e) => GuideProgress { message: Some(e.to_string()), ..GuideProgress::idle(&playlist, GuidePhase::Failed) },
            });
        }
        Ok(Some(match report? {
            None => "this source has no guide".to_owned(),
            Some(r) => format!(
                "{} programmes for {} channels from {:.1} MB in {:.1}s",
                r.stats.kept,
                r.channels_wanted,
                r.bytes as f64 / 1e6,
                r.elapsed_ms as f64 / 1000.0
            ),
        }))
    }

    /// Queues a refresh of a guide the user added, unless one is pending.
    pub async fn enqueue_custom_guide(&self, jobs: &JobService, guide_id: i64) -> AppResult<JobId> {
        if let Some(job) = self.custom_guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(&guide_id) {
            return Ok(job.clone());
        }
        self.db
            .call(move |c| {
                c.execute("UPDATE guide_sources SET status = 'syncing', error = NULL WHERE id = ?1", [guide_id])?;
                Ok(())
            })
            .await?;
        let job = jobs.enqueue(CUSTOM_GUIDE_JOB, json!({ "guideId": guide_id }), 0).await?;
        self.custom_guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(guide_id, job.clone());
        // Finished before it was noted here: it would seem active for ever.
        if jobs.get(&job).await?.is_some_and(|j| j.state.is_finished()) {
            self.custom_guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&guide_id);
        }
        Ok(job)
    }

    pub fn custom_guide_active(&self, guide_id: i64) -> bool {
        self.custom_guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(&guide_id)
    }

    /// Job handler for [`CUSTOM_GUIDE_JOB`].
    pub async fn run_custom_guide_job(self: Arc<Self>, ctx: JobContext) -> AppResult<Option<String>> {
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Payload {
            guide_id: i64,
        }
        let payload: Payload = serde_json::from_value(ctx.payload.clone()).map_err(|_| AppError::InvalidInput("invalid guide payload".into()))?;
        let id = payload.guide_id;
        self.custom_guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).insert(id, ctx.id.clone());
        let exists = self.db.read(move |c| Ok(c.query_row("SELECT 1 FROM guide_sources WHERE id = ?1", [id], |_| Ok(())).optional()?.is_some())).await;
        let result = match exists {
            Ok(true) => guide::run_custom(&self.db, &self.http, id, &ctx.cancel).await.map(|r| {
                Some(format!("{} programmes, {} channels listed, {:.1} MB in {:.1}s", r.stats.kept, r.stats.channels, r.bytes as f64 / 1e6, r.elapsed_ms as f64 / 1000.0))
            }),
            Ok(false) => Ok(Some("guide was removed".to_owned())),
            Err(e) => Err(e),
        };
        self.custom_guides.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
        result
    }

    /// Enabled guides the user added whose data is older than `max_age_secs`.
    pub async fn custom_guides_due(&self, max_age_secs: i64) -> AppResult<Vec<i64>> {
        self.db
            .read(move |c| {
                let mut stmt = c.prepare(
                    "SELECT id FROM guide_sources WHERE enabled = 1 AND status <> 'syncing'
                       AND (synced_at IS NULL OR synced_at < unixepoch() - ?1) ORDER BY id",
                )?;
                let rows = stmt.query_map([max_age_secs], |r| r.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// Checks a connection without importing anything.
    pub async fn test(&self, input: &ProviderInput, existing: Option<&ProviderId>) -> AppResult<SourceTest> {
        let mut secret = input.secret.clone().filter(|s| !s.is_null());
        if secret.is_none() {
            if let Some(id) = existing.cloned() {
                let vault = Arc::clone(&self.vault);
                secret = self.db.call(move |c| connections::secret(c, vault.as_ref(), &id)).await?;
            }
        }
        let spec = SourceSpec::from_provider(input.kind, &input.config, secret.as_ref())?;
        let cancel = CancellationToken::new();
        let timeout = {
            let c = cancel.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                c.cancel();
            })
        };
        let result = self.test_inner(&spec, &cancel).await;
        timeout.abort();
        match result {
            Err(AppError::Cancelled) => Err(AppError::Provider("the server did not answer within 30 seconds".into())),
            other => other,
        }
    }

    async fn test_inner(&self, spec: &SourceSpec, cancel: &CancellationToken) -> AppResult<SourceTest> {
        match detect::detect(&self.http, spec, cancel).await? {
            Strategy::Stalker { .. } => Ok(SourceTest { strategy: "stalker".into(), account: None, message: "Portal reached · device accepted".into() }),
            Strategy::Xtream { status, .. } => Ok(SourceTest {
                strategy: "xtream".into(),
                message: format!("Account {} · Xtream API verified", status.status.to_lowercase()),
                account: Some(status),
            }),
            Strategy::M3u { origin: Origin::File(path), .. } => {
                let meta = tokio::fs::metadata(&path).await.map_err(|e| AppError::InvalidInput(format!("could not open the playlist file: {e}")))?;
                Ok(SourceTest { strategy: "m3u".into(), account: None, message: format!("Playlist file found ({} KB)", meta.len() / 1024) })
            }
            Strategy::M3u { origin: Origin::Url(url), .. } => {
                // Read the first bytes only: enough to know it's a playlist.
                let resp = net::send(&self.http, &url, spec.profile(), spec.secret_headers(), cancel).await?;
                let mut head = Vec::new();
                let _ = net::stream_body(resp, usize::MAX, cancel, |c| {
                    head.extend_from_slice(&c);
                    if head.len() >= 64 * 1024 {
                        Err(AppError::Cancelled) // enough
                    } else {
                        Ok(())
                    }
                })
                .await;
                let text = net::decode_text(&head);
                let t = text.trim_start();
                if t.starts_with("#EXTM3U") || t.contains("#EXTINF") {
                    Ok(SourceTest { strategy: "m3u".into(), account: None, message: "Playlist reachable".into() })
                } else if t.starts_with('<') {
                    Err(AppError::Provider("the address returned a web page, not a playlist".into()))
                } else if t.is_empty() {
                    Err(AppError::Provider("the playlist is empty".into()))
                } else {
                    Err(AppError::Provider("the address did not return an M3U playlist".into()))
                }
            }
        }
    }

    /// API access for a playlist whose catalog came from an Xtream API or a Stalker portal.
    async fn api_spec(&self, playlist: &PlaylistId) -> AppResult<Option<SourceSpec>> {
        Ok(match self.spec_for(playlist).await? {
            s @ (SourceSpec::Xtream { .. } | SourceSpec::Stalker { .. }) => Some(s),
            SourceSpec::M3u { origin: Origin::Url(url), profile, secret_headers } => detect::xtream_candidate(&url)
                .map(|account| SourceSpec::Xtream { account, profile, secret_headers }),
            SourceSpec::M3u { .. } => None,
        })
    }

    /// Loads missing episodes of a series from every Xtream or Stalker playlist offering it.
    pub async fn load_episodes(&self, series: SeriesId) -> AppResult<u32> {
        let rows: Vec<(PlaylistId, String)> = self
            .db
            .read(move |c| {
                let mut stmt = c.prepare_cached(
                    "SELECT s.playlist_id, s.source_id FROM series_sources s
                     JOIN playlists p ON p.id = s.playlist_id AND s.generation = p.active_generation
                     JOIN providers pr ON pr.id = p.provider_id
                     WHERE s.series_id = ?1 AND s.episodes_loaded = 0 AND p.strategy IN ('xtream', 'stalker') AND pr.enabled = 1",
                )?;
                let rows = stmt.query_map([series.0], |r| Ok((r.get(0)?, r.get(1)?)))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await?;
        let mut total = 0;
        let mut last_error = None;
        for (playlist, source_id) in rows {
            let Some(spec) = self.api_spec(&playlist).await? else { continue };
            match import::load_series_episodes(&self.db, &self.http, &spec, &playlist, &source_id, &CancellationToken::new()).await {
                Ok(n) => total += n,
                Err(e) => last_error = Some(e),
            }
        }
        match (total, last_error) {
            (0, Some(e)) => Err(e),
            _ => Ok(total),
        }
    }

    /// Fetches movie details (plot, runtime…) once per week per source.
    pub async fn load_movie_info(&self, movie_id: i64) -> AppResult<bool> {
        let row: Option<(PlaylistId, String)> = self
            .db
            .read(move |c| {
                Ok(c.query_row(
                    "SELECT v.playlist_id, v.source_id FROM movie_variants v
                     JOIN playlists p ON p.id = v.playlist_id AND v.generation = p.active_generation
                     JOIN providers pr ON pr.id = p.provider_id
                     WHERE v.movie_id = ?1 AND p.strategy = 'xtream' AND pr.enabled = 1
                     ORDER BY pr.is_default DESC LIMIT 1",
                    [movie_id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?)
            })
            .await?;
        let Some((playlist, source_id)) = row else { return Ok(false) };
        let key = format!("{playlist}:{source_id}");
        let k = key.clone();
        if self.db.read(move |c| crate::cache::get(c, "vod_info", &k)).await?.is_some() {
            return Ok(false);
        }
        let Some(spec) = self.api_spec(&playlist).await? else { return Ok(false) };
        let updated = import::load_movie_info(&self.db, &self.http, &spec, movie_id, &source_id, &CancellationToken::new()).await?;
        self.db.call(move |c| crate::cache::put(c, "vod_info", &key, b"1", Some(VOD_INFO_TTL))).await?;
        Ok(updated)
    }

    /// Playlists that were mid-import when the app last closed.
    pub fn recover(&self) -> AppResult<u32> {
        self.db.with_conn(crate::catalog::write::recover)
    }

    /// Playlists of enabled sources whose catalog (or guide) is older than
    /// `max_age_secs`, default source first. Never-imported ones are included.
    pub async fn due_for_refresh(&self, max_age_secs: i64) -> AppResult<Vec<RefreshDue>> {
        self.db
            .read(move |c| {
                let mut stmt = c.prepare(
                    "SELECT p.id,
                            p.last_sync_at IS NULL OR p.last_sync_at < unixepoch() - ?1,
                            (p.epg_url IS NOT NULL OR pr.kind = 'xtream')
                              AND (p.epg_synced_at IS NULL OR p.epg_synced_at < unixepoch() - ?1)
                     FROM playlists p JOIN providers pr ON pr.id = p.provider_id
                     WHERE pr.enabled = 1 AND p.import_state <> 'importing'
                     ORDER BY pr.is_default DESC, pr.created_at, p.created_at",
                )?;
                let rows = stmt.query_map([max_age_secs], |r| Ok(RefreshDue { playlist: r.get(0)?, catalog: r.get(1)?, guide: r.get(2)? }))?;
                Ok(rows.filter(|r| r.as_ref().map_or(true, |d| d.catalog || d.guide)).collect::<Result<_, _>>()?)
            })
            .await
    }

    fn import_active(&self, playlist: &PlaylistId) -> bool {
        self.live.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(playlist).is_some_and(|l| is_active(l.progress.phase))
    }

    fn guide_active(&self, playlist: &PlaylistId) -> bool {
        self.guides
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .get(playlist)
            .is_some_and(|g| matches!(g.progress.phase, GuidePhase::Queued | GuidePhase::Downloading))
    }

    /// Background refresh: shortly after startup and then periodically, refresh
    /// stale sources one at a time through the job queue. The interface works
    /// from the local catalog meanwhile; a refresh publishes atomically and
    /// never touches the player, so playback is not interrupted.
    pub async fn background_refresh(self: Arc<Self>, jobs: Arc<JobService>, first: std::time::Duration, every: std::time::Duration, stop: CancellationToken) {
        let mut wait = first;
        // Last background attempt per playlist, so a failing source is not retried every tick.
        let mut tried: HashMap<(PlaylistId, bool), std::time::Instant> = HashMap::new();
        let mut tried_custom: HashMap<i64, std::time::Instant> = HashMap::new();
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                () = tokio::time::sleep(wait) => {}
            }
            wait = every;
            let settings = match self.db.read(crate::settings::load).await {
                Ok(s) => s,
                Err(e) => {
                    tracing::warn!("background refresh: could not read settings: {e}");
                    continue;
                }
            };
            if !settings.background_refresh {
                continue;
            }
            let max_age = std::time::Duration::from_secs(u64::from(settings.refresh_hours) * 3600);
            let due = match self.due_for_refresh(max_age.as_secs() as i64).await {
                Ok(d) => d,
                Err(e) => {
                    tracing::warn!("background refresh: {e}");
                    continue;
                }
            };
            // Guides the user added: light, independent of the sources.
            match self.custom_guides_due(max_age.as_secs() as i64).await {
                Ok(ids) => {
                    for id in ids {
                        if tried_custom.get(&id).is_some_and(|t| t.elapsed() < max_age) || self.custom_guide_active(id) {
                            continue;
                        }
                        tried_custom.insert(id, std::time::Instant::now());
                        if let Err(e) = self.enqueue_custom_guide(&jobs, id).await {
                            tracing::warn!("background refresh: could not queue a guide: {e}");
                        }
                    }
                }
                Err(e) => tracing::warn!("background refresh: {e}"),
            }
            for d in due {
                let kind_is_catalog = d.catalog;
                if tried.get(&(d.playlist.clone(), kind_is_catalog)).is_some_and(|t| t.elapsed() < max_age) {
                    continue;
                }
                if self.import_active(&d.playlist) || self.guide_active(&d.playlist) {
                    continue;
                }
                tried.insert((d.playlist.clone(), kind_is_catalog), std::time::Instant::now());
                // A catalog refresh queues the guide itself when it succeeds.
                let queued = if d.catalog { self.enqueue_import(&jobs, &d.playlist).await } else { self.enqueue_guide(&jobs, &d.playlist).await };
                if let Err(e) = queued {
                    tracing::warn!("background refresh: could not queue: {e}");
                    continue;
                }
                tracing::info!(playlist = %d.playlist, catalog = d.catalog, "background refresh queued");
                // One source at a time: wait for this one (and its guide) to finish.
                loop {
                    tokio::select! {
                        () = stop.cancelled() => return,
                        () = tokio::time::sleep(std::time::Duration::from_secs(2)) => {}
                    }
                    if !self.import_active(&d.playlist) && !self.guide_active(&d.playlist) {
                        // The guide job is queued right after the import ends.
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                        if !self.guide_active(&d.playlist) {
                            break;
                        }
                    }
                }
            }
        }
    }

    /// Ids of playlists of enabled sources that have never been imported.
    pub async fn never_imported(&self) -> AppResult<Vec<PlaylistId>> {
        self.db
            .read(|c| {
                let mut stmt = c.prepare(
                    "SELECT p.id FROM playlists p JOIN providers pr ON pr.id = p.provider_id
                     WHERE pr.enabled = 1 AND p.last_sync_at IS NULL AND p.import_state = 'idle'",
                )?;
                let rows = stmt.query_map(params![], |r| r.get(0))?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }
}
