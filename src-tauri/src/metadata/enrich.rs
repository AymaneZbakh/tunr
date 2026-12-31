//! Identification queue: looks library items up in the allowed online
//! catalogues, one at a time, within each service's rate limit.
//!
//! * Nothing is sent anywhere unless the user turned on online metadata.
//! * Items the user is looking at (an open page, visible Discover rows and
//!   grid cards) jump the queue; the rest of the library follows in the
//!   background, newest first, with a pause between items.
//! * Each item is asked about once per service per [`RETRY_AFTER_S`] (a
//!   correction or "look up again" clears that).

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use reqwest::Client;
use rusqlite::Connection;
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::adapters::{MetadataAdapter, Query, SourceInfo};
use super::matcher::{decide, Candidate, MediaKind};
use super::{tmdb, tvmaze, wikidata, MetaTarget};
use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::ids::{MovieId, SeriesId};
use crate::settings::AppSettings;

/// A service is asked about an item again after this long (new records appear).
pub const RETRY_AFTER_S: i64 = 30 * 24 * 3600;
/// After a failed request (network, rate limit), a shorter wait.
pub const RETRY_FAILED_S: i64 = 24 * 3600;
/// Pause between background items, on top of the per-service limits (which
/// keep each service well under its own published rate).
const BACKGROUND_PAUSE: Duration = Duration::from_millis(250);
const QUEUE_LIMIT: usize = 400;

pub type Emitter = Arc<dyn Fn(MetaTarget) + Send + Sync>;

/// Endpoints (overridable for tests).
#[derive(Debug, Clone)]
pub struct Endpoints {
    pub tvmaze: String,
    pub tmdb: String,
    pub wikidata: String,
    /// For Wikimedia's User-Agent: the app's support page.
    pub contact: Option<String>,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self { tvmaze: tvmaze::BASE.into(), tmdb: tmdb::BASE.into(), wikidata: wikidata::BASE.into(), contact: wikidata::CONTACT.map(str::to_owned) }
    }
}

/// Search answers by (service, query): when each was fetched, and what it returned.
type AnswerCache = HashMap<(String, String), (Instant, Vec<Candidate>)>;

pub struct MetadataService {
    db: Database,
    client: Client,
    endpoints: Endpoints,
    queue: Mutex<VecDeque<MetaTarget>>,
    queued: Mutex<HashSet<MetaTarget>>,
    wake: Notify,
    last_request: tokio::sync::Mutex<HashMap<String, Instant>>,
    emitter: Mutex<Option<Emitter>>,
    /// Recent search answers by service and query. Several library items
    /// often share a title (one show from several sources or languages):
    /// they reuse one answer instead of each costing a request and the
    /// service's rate-limit wait.
    answers: Mutex<AnswerCache>,
    /// The user's TMDB API key (from the credential store), when they added one.
    tmdb_key: Mutex<Option<String>>,
}

/// How long a search answer is reused, and how many are kept.
const ANSWER_TTL: Duration = Duration::from_secs(3600);
const ANSWER_CACHE: usize = 1000;

fn answer_key(service: &str, q: &Query) -> (String, String) {
    (service.to_owned(), format!("{:?}|{}|{:?}", q.kind, q.title.trim().to_lowercase(), q.year))
}

/// The adapters the settings allow, in the order they are asked: those with
/// ratings first (TMDB with the user's key, TVmaze), then Wikidata.
pub fn adapters(client: &Client, endpoints: &Endpoints, tmdb_key: Option<&str>) -> Vec<Box<dyn MetadataAdapter>> {
    let mut list: Vec<Box<dyn MetadataAdapter>> = Vec::new();
    if let Some(key) = tmdb_key {
        list.push(Box::new(tmdb::Tmdb { client: client.clone(), base: endpoints.tmdb.clone(), key: key.to_owned() }));
    }
    list.push(Box::new(tvmaze::TvMaze { client: client.clone(), base: endpoints.tvmaze.clone() }));
    let wiki = wikidata::Wikidata { client: client.clone(), base: endpoints.wikidata.clone(), contact: endpoints.contact.clone() };
    if wiki.info().unavailable.is_none() {
        list.push(Box::new(wiki));
    }
    list
}

/// Every source, available or not, for Settings.
pub fn describe_sources(client: &Client, endpoints: &Endpoints, settings: &AppSettings, tmdb_configured: bool) -> Vec<SourceInfo> {
    let mut out = super::adapters::local_sources();
    out.push(tvmaze::TvMaze { client: client.clone(), base: endpoints.tvmaze.clone() }.info());
    out.push(wikidata::Wikidata { client: client.clone(), base: endpoints.wikidata.clone(), contact: endpoints.contact.clone() }.info());
    out.push(tmdb::info(tmdb_configured));
    for s in &mut out {
        if s.online && s.unavailable.is_none() && !settings.online_metadata {
            s.unavailable = Some("Online metadata is off.".into());
        }
    }
    out
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

/// The next library item not yet asked about (recently added first), for the background pass.
fn next_unidentified(conn: &Connection, services: &[(String, MediaKind)]) -> AppResult<Option<MetaTarget>> {
    let since = now() - RETRY_AFTER_S;
    for (kind, table, variants, col) in
        [(MediaKind::Series, "series", "series_sources", "series_id"), (MediaKind::Movie, "movies", "movie_variants", "movie_id")]
    {
        let wanted: Vec<&String> = services.iter().filter(|(_, k)| *k == kind).map(|(s, _)| s).collect();
        if wanted.is_empty() {
            continue;
        }
        for service in wanted {
            let id: Option<i64> = rusqlite::OptionalExtension::optional(conn.query_row(
                &format!(
                    "SELECT t.id FROM {table} t
                     WHERE EXISTS (SELECT 1 FROM {variants} v WHERE v.{col} = t.id)
                       AND NOT EXISTS (SELECT 1 FROM metadata_attempts a WHERE a.{col} = t.id AND a.service = ?1 AND a.attempted_at >= ?2)
                       AND NOT EXISTS (SELECT 1 FROM metadata_matches m WHERE m.{col} = t.id AND m.service = ?1 AND m.status = 'confirmed')
                     ORDER BY t.added_at DESC, t.id DESC LIMIT 1"
                ),
                rusqlite::params![service, since],
                |r| r.get(0),
            ))?;
            if let Some(id) = id {
                return Ok(Some(match kind {
                    MediaKind::Movie => MetaTarget::Movie(MovieId(id)),
                    MediaKind::Series => MetaTarget::Series(SeriesId(id)),
                }));
            }
        }
    }
    Ok(None)
}

impl MetadataService {
    pub fn new(db: Database, endpoints: Endpoints) -> AppResult<Arc<Self>> {
        Ok(Arc::new(Self {
            db,
            client: crate::net::build_client()?,
            endpoints,
            queue: Mutex::new(VecDeque::new()),
            queued: Mutex::new(HashSet::new()),
            wake: Notify::new(),
            last_request: tokio::sync::Mutex::new(HashMap::new()),
            emitter: Mutex::new(None),
            answers: Mutex::new(HashMap::new()),
            tmdb_key: Mutex::new(None),
        }))
    }

    /// Uses (or stops using) the user's TMDB API key; titles not yet looked up
    /// there are then asked about.
    pub fn set_tmdb_key(&self, key: Option<String>) {
        *self.tmdb_key.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = key;
        self.wake.notify_one();
    }

    pub fn tmdb_key(&self) -> Option<String> {
        self.tmdb_key.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub fn set_emitter(&self, emitter: Emitter) {
        *self.emitter.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(emitter);
    }

    pub fn client(&self) -> &Client {
        &self.client
    }

    pub fn endpoints(&self) -> &Endpoints {
        &self.endpoints
    }

    /// Moves items to the front of the queue (most important first in `targets`).
    /// Re-reads the settings now (online identification switched on or off).
    pub fn nudge(&self) {
        self.wake.notify_one();
    }

    pub fn prioritize(&self, targets: &[MetaTarget]) {
        {
            let mut q = self.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            let mut queued = self.queued.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            for t in targets.iter().rev() {
                if queued.contains(t) {
                    q.retain(|x| x != t);
                }
                q.push_front(*t);
                queued.insert(*t);
            }
            while q.len() > QUEUE_LIMIT {
                if let Some(dropped) = q.pop_back() {
                    queued.remove(&dropped);
                }
            }
        }
        self.wake.notify_one();
    }

    fn pop(&self) -> Option<MetaTarget> {
        let t = self.queue.lock().unwrap_or_else(std::sync::PoisonError::into_inner).pop_front()?;
        self.queued.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&t);
        Some(t)
    }

    /// Waits until the service may be asked again.
    async fn pace(&self, adapter: &dyn MetadataAdapter, cancel: &CancellationToken) -> AppResult<()> {
        let id = adapter.info().id;
        let mut last = self.last_request.lock().await;
        if let Some(at) = last.get(&id) {
            let wait = adapter.min_interval().saturating_sub(at.elapsed());
            if !wait.is_zero() {
                tokio::select! {
                    () = cancel.cancelled() => return Err(AppError::Cancelled),
                    () = tokio::time::sleep(wait) => {}
                }
            }
        }
        last.insert(id, Instant::now());
        Ok(())
    }

    /// Asks `adapter`, within its rate limit, unless it answered the same
    /// question recently.
    async fn search(&self, adapter: &dyn MetadataAdapter, query: &Query, cancel: &CancellationToken) -> AppResult<Vec<Candidate>> {
        let key = answer_key(&adapter.info().id, query);
        let cached = {
            let answers = self.answers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            answers.get(&key).filter(|(at, _)| at.elapsed() < ANSWER_TTL).map(|(_, c)| c.clone())
        };
        if let Some(c) = cached {
            return Ok(c);
        }
        self.pace(adapter, cancel).await?;
        let found = adapter.search(query, cancel).await?;
        let mut answers = self.answers.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if answers.len() >= ANSWER_CACHE {
            answers.retain(|_, (at, _)| at.elapsed() < ANSWER_TTL);
            if answers.len() >= ANSWER_CACHE {
                answers.clear();
            }
        }
        answers.insert(key, (Instant::now(), found.clone()));
        Ok(found)
    }

    /// The TVmaze shows a guide programme may be (the user asked, from the
    /// guide): those with its exact title, best first. Only the title is sent.
    pub async fn programme_shows(&self, title: &str, cancel: &CancellationToken) -> AppResult<Vec<Candidate>> {
        let Some(query) = tvmaze::programme_query(title) else { return Ok(Vec::new()) };
        let tvmaze = tvmaze::TvMaze { client: self.client.clone(), base: self.endpoints.tvmaze.clone() };
        let found = self.search(&tvmaze, &query, cancel).await?;
        Ok(tvmaze::same_title(&query.title, found))
    }

    /// Identifies one item with every allowed service that covers its type.
    /// Returns whether anything was asked.
    pub async fn identify(&self, target: MetaTarget, adapters: &[Box<dyn MetadataAdapter>], cancel: &CancellationToken) -> AppResult<bool> {
        let local = self.db.read(move |c| super::local_item(c, target)).await?;
        let query = Query { kind: local.kind, title: local.title.clone(), year: local.year };
        let mut asked = false;
        for adapter in adapters.iter().filter(|a| a.supports(local.kind)) {
            let service = adapter.info().id;
            let svc = service.clone();
            // Failed lookups are stored backdated, so they come round after a day.
            let recent = now() - RETRY_AFTER_S;
            let (skip, rejected) = self
                .db
                .read(move |c| {
                    let confirmed = super::stored_matches(c, target)?.iter().any(|m| m.service == svc && m.status == super::matcher::MatchStatus::Confirmed);
                    let tried = super::attempted_since(c, target, &svc, recent)?;
                    Ok((confirmed || tried, super::rejected(c, target, &svc)?))
                })
                .await?;
            if skip {
                continue;
            }
            // Wikidata adds no rating or artwork: once a service that does has
            // identified the item, asking it too only slows the queue down.
            if service == wikidata::SERVICE {
                let others = self
                    .db
                    .read(move |c| Ok(super::stored_matches(c, target)?.iter().any(|m| m.service != wikidata::SERVICE && m.verified())))
                    .await?;
                if others {
                    let svc = service.clone();
                    self.db.call(move |c| super::record_attempt(c, target, &svc, "skipped: identified elsewhere")).await?;
                    continue;
                }
            }
            asked = true;
            let found = self.search(adapter.as_ref(), &query, cancel).await;
            let candidates = match found {
                Ok(c) => c,
                Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                Err(e) => {
                    tracing::debug!(service = %service, "metadata lookup failed: {e}");
                    let svc = service.clone();
                    // Logged as failed so it is retried sooner than a clean miss.
                    let at = now() - RETRY_AFTER_S + RETRY_FAILED_S;
                    self.db
                        .call(move |c| {
                            super::record_attempt(c, target, &svc, "error")?;
                            let (col, id) = target.column();
                            c.execute(&format!("UPDATE metadata_attempts SET attempted_at = ?3 WHERE {col} = ?1 AND service = ?2"), rusqlite::params![id, svc, at])?;
                            Ok(())
                        })
                        .await?;
                    continue;
                }
            };
            let mut decision = decide(&local, &candidates, &rejected);
            if let (Some(c), Some(status)) = (decision.candidate.clone(), decision.status) {
                if status.verified() {
                    self.pace(adapter.as_ref(), cancel).await?;
                    match adapter.complete(c, cancel).await {
                        Ok(full) => decision.candidate = Some(full),
                        Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                        Err(e) => tracing::debug!(service = %service, "metadata details failed: {e}"),
                    }
                }
            }
            let outcome = match decision.status {
                Some(s) => s.as_str().to_owned(),
                None => format!("none: {}", decision.reason.clone().unwrap_or_default()),
            };
            let (q, svc) = (query.clone(), service.clone());
            self.db
                .call(move |c| {
                    super::record_decision(c, target, &svc, &decision, &q)?;
                    super::record_attempt(c, target, &svc, &outcome)
                })
                .await?;
        }
        if asked {
            if let Some(emit) = self.emitter.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone() {
                emit(target);
            }
        }
        Ok(asked)
    }

    /// Runs the queue until `stop`.
    pub async fn run(self: Arc<Self>, stop: CancellationToken) {
        loop {
            if stop.is_cancelled() {
                return;
            }
            let settings = self.db.read(crate::settings::load).await.unwrap_or_default();
            if !settings.online_metadata {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = self.wake.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(60)) => {}
                }
                continue;
            }
            let adapters = adapters(&self.client, &self.endpoints, self.tmdb_key().as_deref());
            let (target, background) = match self.pop() {
                Some(t) => (Some(t), false),
                None => {
                    let services: Vec<(String, MediaKind)> =
                        adapters.iter().flat_map(|a| a.info().kinds.into_iter().map(move |k| (a.info().id, k))).collect();
                    (self.db.read(move |c| next_unidentified(c, &services)).await.unwrap_or(None), true)
                }
            };
            let Some(target) = target else {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = self.wake.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(600)) => {}
                }
                continue;
            };
            match self.identify(target, &adapters, &stop).await {
                Err(AppError::Cancelled) => return,
                Err(e) => tracing::warn!("metadata: {e}"),
                Ok(_) => {}
            }
            if background {
                tokio::select! {
                    () = stop.cancelled() => return,
                    () = self.wake.notified() => {}
                    () = tokio::time::sleep(BACKGROUND_PAUSE) => {}
                }
            }
        }
    }
}
