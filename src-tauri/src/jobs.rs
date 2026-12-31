//! Background job service: persisted queue, scheduling, cancellation.
//!
//! Jobs are rows in `jobs`; a dispatcher claims due rows (atomically, so a job
//! never runs twice), runs the registered handler with a cancellation token
//! under a concurrency limit, and records the outcome. Recurring jobs
//! re-enqueue themselves. Jobs that were running when the app stopped are
//! marked failed ("interrupted") at startup.

use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Notify, Semaphore};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::db::Database;
use crate::error::{AppError, AppResult};
use crate::ids::JobId;

pub type JobFuture = Pin<Box<dyn Future<Output = AppResult<Option<String>>> + Send>>;
pub type Handler = Arc<dyn Fn(JobContext) -> JobFuture + Send + Sync>;
pub type Listener = Arc<dyn Fn(&JobView) + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum JobState {
    Queued,
    Running,
    Succeeded,
    Failed,
    Cancelled,
}

impl JobState {
    fn parse(s: &str) -> Self {
        match s {
            "queued" => Self::Queued,
            "running" => Self::Running,
            "succeeded" => Self::Succeeded,
            "cancelled" => Self::Cancelled,
            _ => Self::Failed,
        }
    }

    pub fn is_finished(self) -> bool {
        matches!(self, Self::Succeeded | Self::Failed | Self::Cancelled)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct JobView {
    pub id: JobId,
    pub kind: String,
    pub state: JobState,
    pub progress: Option<f64>,
    pub message: Option<String>,
    pub error: Option<String>,
    pub attempts: u32,
    #[ts(type = "number")]
    pub scheduled_at: i64,
    #[ts(type = "number | null")]
    pub started_at: Option<i64>,
    #[ts(type = "number | null")]
    pub finished_at: Option<i64>,
}

/// Handed to a running job.
#[derive(Clone)]
pub struct JobContext {
    pub id: JobId,
    pub payload: Value,
    pub cancel: CancellationToken,
    pub db: Database,
    service: Arc<JobService>,
}

impl JobContext {
    /// The service running this job (to queue follow-up work).
    pub fn jobs(&self) -> &JobService {
        &self.service
    }

    /// Reports progress (0–1, or `None` when unknown) with a short message.
    pub async fn progress(&self, fraction: Option<f64>, message: &str) -> AppResult<()> {
        let id = self.id.clone();
        let msg = crate::logging::redact(message);
        let fraction = fraction.map(|f| f.clamp(0.0, 1.0));
        self.db
            .call(move |c| Ok(c.execute("UPDATE jobs SET progress = ?2, message = ?3 WHERE id = ?1", params![id, fraction, msg])?))
            .await?;
        self.service.emit(&self.id).await;
        Ok(())
    }
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub struct JobService {
    db: Database,
    handlers: RwLock<HashMap<String, Handler>>,
    /// Recurring kinds and their interval, seconds.
    every: RwLock<HashMap<String, i64>>,
    tokens: Mutex<HashMap<JobId, CancellationToken>>,
    permits: Arc<Semaphore>,
    wake: Notify,
    shutdown: CancellationToken,
    listener: RwLock<Option<Listener>>,
}

impl JobService {
    pub fn new(db: Database, concurrency: usize) -> Arc<Self> {
        Arc::new(Self {
            db,
            handlers: RwLock::new(HashMap::new()),
            every: RwLock::new(HashMap::new()),
            tokens: Mutex::new(HashMap::new()),
            permits: Arc::new(Semaphore::new(concurrency.max(1))),
            wake: Notify::new(),
            shutdown: CancellationToken::new(),
            listener: RwLock::new(None),
        })
    }

    pub fn register<F, Fut>(&self, kind: &str, handler: F)
    where
        F: Fn(JobContext) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = AppResult<Option<String>>> + Send + 'static,
    {
        let h: Handler = Arc::new(move |ctx| Box::pin(handler(ctx)));
        self.handlers.write().unwrap_or_else(std::sync::PoisonError::into_inner).insert(kind.to_owned(), h);
    }

    /// Makes `kind` recurring: after each run another is scheduled `every_secs` later,
    /// and one is queued now if none is pending.
    pub async fn schedule_every(self: &Arc<Self>, kind: &str, every_secs: i64, first_delay_secs: i64) -> AppResult<()> {
        self.every.write().unwrap_or_else(std::sync::PoisonError::into_inner).insert(kind.to_owned(), every_secs);
        let k = kind.to_owned();
        let pending: bool = self
            .db
            .call(move |c| Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM jobs WHERE kind = ?1 AND state IN ('queued', 'running'))", [k], |r| r.get(0))?))
            .await?;
        if !pending {
            self.enqueue(kind, Value::Null, first_delay_secs).await?;
        }
        Ok(())
    }

    pub fn set_listener(&self, listener: Listener) {
        *self.listener.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(listener);
    }

    /// Marks jobs left running by a previous session as failed.
    pub fn recover(&self) -> AppResult<u32> {
        self.db.with_conn(|c| {
            Ok(c.execute(
                "UPDATE jobs SET state = 'failed', error = 'Interrupted: TUNR closed while this was running', finished_at = unixepoch()
                 WHERE state = 'running'",
                [],
            )? as u32)
        })
    }

    pub async fn enqueue(&self, kind: &str, payload: Value, delay_secs: i64) -> AppResult<JobId> {
        if !self.handlers.read().unwrap_or_else(std::sync::PoisonError::into_inner).contains_key(kind) {
            return Err(AppError::InvalidInput(format!("unknown job kind '{kind}'")));
        }
        let id = JobId::new();
        let (row_id, k, p) = (id.clone(), kind.to_owned(), payload.to_string());
        let at = now() + delay_secs.max(0);
        self.db
            .call(move |c| Ok(c.execute("INSERT INTO jobs (id, kind, payload, scheduled_at) VALUES (?1, ?2, ?3, ?4)", params![row_id, k, p, at])?))
            .await?;
        self.emit(&id).await;
        self.wake.notify_one();
        Ok(id)
    }

    /// Cancels a queued or running job. Returns false if it had already finished.
    pub async fn cancel(&self, id: &JobId) -> AppResult<bool> {
        if let Some(t) = self.tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(id) {
            t.cancel();
            return Ok(true);
        }
        let row = id.clone();
        let changed = self
            .db
            .call(move |c| {
                Ok(c.execute(
                    "UPDATE jobs SET state = 'cancelled', finished_at = unixepoch() WHERE id = ?1 AND state = 'queued'",
                    [row],
                )?)
            })
            .await?;
        self.emit(id).await;
        Ok(changed > 0)
    }

    pub fn cancel_all(&self) {
        self.shutdown.cancel();
        for t in self.tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner).values() {
            t.cancel();
        }
    }

    pub async fn get(&self, id: &JobId) -> AppResult<Option<JobView>> {
        let row = id.clone();
        self.db.call(move |c| Ok(c.query_row(&format!("{SELECT} WHERE id = ?1"), [row], job_view).optional()?)).await
    }

    pub async fn list(&self, limit: u32) -> AppResult<Vec<JobView>> {
        self.db
            .call(move |c| {
                let mut stmt = c.prepare_cached(&format!("{SELECT} ORDER BY created_at DESC, rowid DESC LIMIT ?1"))?;
                let rows = stmt.query_map([limit.clamp(1, 500)], job_view)?;
                Ok(rows.collect::<Result<_, _>>()?)
            })
            .await
    }

    /// Deletes finished jobs older than `days`.
    pub async fn prune(&self, days: i64) -> AppResult<u32> {
        self.db
            .call(move |c| {
                Ok(c.execute(
                    "DELETE FROM jobs WHERE state IN ('succeeded', 'failed', 'cancelled') AND finished_at < unixepoch() - ?1 * 86400",
                    [days],
                )? as u32)
            })
            .await
    }

    /// Starts the dispatcher loop.
    pub fn start(self: &Arc<Self>) {
        let svc = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            loop {
                if svc.shutdown.is_cancelled() {
                    break;
                }
                if let Err(e) = svc.dispatch_due().await {
                    tracing::warn!("job dispatch failed: {e}");
                }
                tokio::select! {
                    () = svc.wake.notified() => {}
                    () = tokio::time::sleep(Duration::from_secs(5)) => {}
                    () = svc.shutdown.cancelled() => break,
                }
            }
        });
    }

    async fn dispatch_due(self: &Arc<Self>) -> AppResult<()> {
        let free = self.permits.available_permits();
        if free == 0 {
            return Ok(());
        }
        let at = now();
        let svc = Arc::clone(self);
        let claimed: Vec<(JobId, String, String)> = self
            .db
            .call(move |c| {
                let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let due: Vec<(JobId, String, String)> = {
                    let mut stmt = tx.prepare_cached(
                        "SELECT id, kind, payload FROM jobs WHERE state = 'queued' AND scheduled_at <= ?1
                         ORDER BY scheduled_at, created_at LIMIT ?2",
                    )?;
                    let rows = stmt.query_map(params![at, free as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
                    rows.collect::<Result<_, _>>()?
                };
                for (id, _, _) in &due {
                    tx.execute(
                        "UPDATE jobs SET state = 'running', started_at = unixepoch(), attempts = attempts + 1, progress = NULL, error = NULL
                         WHERE id = ?1 AND state = 'queued'",
                        [id],
                    )?;
                }
                // Cancellable before anyone can see it running: a cancel in
                // between found nothing to cancel, and the job went on.
                let tokens = || svc.tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                tokens().extend(due.iter().map(|(id, _, _)| (id.clone(), CancellationToken::new())));
                if let Err(e) = tx.commit() {
                    let mut t = tokens();
                    due.iter().for_each(|(id, _, _)| drop(t.remove(id)));
                    return Err(e.into());
                }
                Ok(due)
            })
            .await?;
        for (id, kind, payload) in claimed {
            self.spawn_job(id, kind, serde_json::from_str(&payload).unwrap_or(Value::Null)).await;
        }
        Ok(())
    }

    async fn spawn_job(self: &Arc<Self>, id: JobId, kind: String, payload: Value) {
        let handler = self.handlers.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(&kind).cloned();
        let Ok(permit) = Arc::clone(&self.permits).acquire_owned().await else { return };
        let token = self.tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner).entry(id.clone()).or_default().clone();
        self.emit(&id).await;
        let svc = Arc::clone(self);
        tauri::async_runtime::spawn(async move {
            let ctx = JobContext { id: id.clone(), payload, cancel: token.clone(), db: svc.db.clone(), service: Arc::clone(&svc) };
            let result = match handler {
                Some(h) => {
                    // Cancellation is cooperative: handlers watch `ctx.cancel` and clean up
                    // (an import rolls back its session and reports "cancelled"). Dropping
                    // the future at once would skip that, so it only happens if the handler
                    // overruns the grace period.
                    let fut = h(ctx);
                    tokio::pin!(fut);
                    tokio::select! {
                        r = &mut fut => r,
                        () = token.cancelled() => match tokio::time::timeout(CANCEL_GRACE, &mut fut).await {
                            Ok(r) => r,
                            Err(_) => {
                                tracing::warn!(kind, "job did not stop within the cancel grace period; dropped");
                                Err(AppError::Cancelled)
                            }
                        },
                    }
                }
                None => Err(AppError::Internal(format!("no handler for job kind '{kind}'"))),
            };
            let (state, message, error) = match &result {
                Ok(msg) => ("succeeded", msg.clone(), None),
                Err(AppError::Cancelled) => ("cancelled", None, None),
                Err(e) => ("failed", None, Some(crate::logging::redact(&e.to_string()))),
            };
            let row = id.clone();
            let write = svc
                .db
                .call(move |c| {
                    Ok(c.execute(
                        "UPDATE jobs SET state = ?2, message = coalesce(?3, message), error = ?4, finished_at = unixepoch(),
                            progress = CASE WHEN ?2 = 'succeeded' THEN 1.0 ELSE progress END
                         WHERE id = ?1",
                        params![row, state, message, error],
                    )?)
                })
                .await;
            if let Err(e) = write {
                tracing::error!("could not record job outcome: {e}");
            }
            svc.tokens.lock().unwrap_or_else(std::sync::PoisonError::into_inner).remove(&id);
            drop(permit);
            svc.emit(&id).await;
            // Recurring jobs schedule their next run.
            let every = svc.every.read().unwrap_or_else(std::sync::PoisonError::into_inner).get(&kind).copied();
            if let Some(secs) = every {
                if !svc.shutdown.is_cancelled() {
                    if let Err(e) = svc.enqueue(&kind, Value::Null, secs).await {
                        tracing::warn!("could not reschedule {kind}: {e}");
                    }
                }
            }
            svc.wake.notify_one();
        });
    }

    async fn emit(&self, id: &JobId) {
        let listener = self.listener.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        if let Some(listener) = listener {
            if let Ok(Some(view)) = self.get(id).await {
                listener(&view);
            }
        }
    }
}

/// How long a cancelled job may take to clean up before it is dropped.
const CANCEL_GRACE: Duration = Duration::from_secs(60);

const SELECT: &str ="SELECT id, kind, state, progress, message, error, attempts, scheduled_at, started_at, finished_at FROM jobs";

fn job_view(r: &rusqlite::Row<'_>) -> rusqlite::Result<JobView> {
    Ok(JobView {
        id: r.get(0)?,
        kind: r.get(1)?,
        state: JobState::parse(&r.get::<_, String>(2)?),
        progress: r.get(3)?,
        message: r.get(4)?,
        error: r.get(5)?,
        attempts: r.get(6)?,
        scheduled_at: r.get(7)?,
        started_at: r.get(8)?,
        finished_at: r.get(9)?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn wait_finished(svc: &Arc<JobService>, id: &JobId) -> JobView {
        for _ in 0..200 {
            if let Some(v) = svc.get(id).await.unwrap() {
                if v.state.is_finished() {
                    return v;
                }
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("job {id} did not finish");
    }

    fn service() -> Arc<JobService> {
        let svc = JobService::new(Database::open_in_memory().unwrap(), 2);
        svc.register("ok", |ctx: JobContext| async move {
            ctx.progress(Some(0.5), "half way").await?;
            Ok(Some(format!("payload {}", ctx.payload)))
        });
        svc.register("fails", |_ctx: JobContext| async move { Err(AppError::Provider("boom password=hunter2".into())) });
        svc.register("slow", |ctx: JobContext| async move {
            ctx.cancel.cancelled().await;
            Err(AppError::Cancelled)
        });
        svc.register("tidy", |ctx: JobContext| async move {
            ctx.cancel.cancelled().await;
            // Cleanup after cancellation (an import rolls back its session here).
            tokio::time::sleep(Duration::from_millis(200)).await;
            ctx.db.call(|c| Ok(c.execute("INSERT INTO settings (key, value) VALUES ('tidied', '1')", [])?)).await?;
            Err(AppError::Cancelled)
        });
        svc.start();
        svc
    }

    /// Regression: a job showed as running a moment before it could be
    /// cancelled, and a cancel in that moment did nothing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_job_that_shows_as_running_can_always_be_cancelled() {
        for _ in 0..60 {
            let svc = service();
            let id = svc.enqueue("slow", Value::Null, 0).await.unwrap();
            while svc.get(&id).await.unwrap().unwrap().state != JobState::Running {
                tokio::task::yield_now().await;
            }
            assert!(svc.cancel(&id).await.unwrap());
            assert_eq!(wait_finished(&svc, &id).await.state, JobState::Cancelled);
            svc.cancel_all();
        }
    }

    /// Regression: the runner dropped the handler when the token fired, so an import
    /// never reported "cancelled" and never rolled back its session.
    #[tokio::test]
    async fn a_cancelled_handler_finishes_its_cleanup() {
        let svc = service();
        let id = svc.enqueue("tidy", Value::Null, 0).await.unwrap();
        for _ in 0..100 {
            if svc.get(&id).await.unwrap().unwrap().state == JobState::Running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(svc.cancel(&id).await.unwrap());
        assert_eq!(wait_finished(&svc, &id).await.state, JobState::Cancelled);
        let tidied: i64 = svc.db.with_conn(|c| Ok(c.query_row("SELECT count(*) FROM settings WHERE key = 'tidied'", [], |r| r.get(0))?)).unwrap();
        assert_eq!(tidied, 1, "cleanup ran before the job was marked cancelled");
        svc.cancel_all();
    }

    #[tokio::test]
    async fn runs_jobs_and_records_outcomes() {
        let svc = service();
        let ok = svc.enqueue("ok", serde_json::json!(7), 0).await.unwrap();
        let bad = svc.enqueue("fails", Value::Null, 0).await.unwrap();
        let ok = wait_finished(&svc, &ok).await;
        assert_eq!(ok.state, JobState::Succeeded);
        assert_eq!(ok.message.as_deref(), Some("payload 7"));
        assert_eq!(ok.attempts, 1);
        let bad = wait_finished(&svc, &bad).await;
        assert_eq!(bad.state, JobState::Failed);
        assert!(!bad.error.unwrap().contains("hunter2"), "errors are redacted");
        svc.cancel_all();
    }

    #[tokio::test]
    async fn cancels_running_and_queued_jobs() {
        let svc = service();
        let running = svc.enqueue("slow", Value::Null, 0).await.unwrap();
        let later = svc.enqueue("ok", Value::Null, 3600).await.unwrap();
        for _ in 0..100 {
            if svc.get(&running).await.unwrap().unwrap().state == JobState::Running {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(svc.cancel(&running).await.unwrap());
        assert_eq!(wait_finished(&svc, &running).await.state, JobState::Cancelled);
        assert!(svc.cancel(&later).await.unwrap(), "a scheduled job can be cancelled before it runs");
        assert_eq!(svc.get(&later).await.unwrap().unwrap().state, JobState::Cancelled);
        svc.cancel_all();
    }

    #[tokio::test]
    async fn rejects_unknown_kinds_and_recovers_interrupted() {
        let svc = service();
        assert!(matches!(svc.enqueue("nope", Value::Null, 0).await, Err(AppError::InvalidInput(_))));
        svc.db
            .with_conn(|c| Ok(c.execute("INSERT INTO jobs (id, kind, state) VALUES (?1, 'ok', 'running')", [JobId::new()])?))
            .unwrap();
        assert_eq!(svc.recover().unwrap(), 1);
        svc.cancel_all();
    }
}
