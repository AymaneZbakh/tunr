//! Glue between the supervisor and the manager: the watchdog, and recovery
//! runs that retry, reconnect or switch to another version of the item.

use super::*;

/// Time-based failure detection for the current stream (open timeouts and
/// stalls), twice a second while the engine exists.
pub(super) fn spawn_watchdog<R: Runtime>(app: AppHandle<R>, stop: tokio_util::sync::CancellationToken) {
    tauri::async_runtime::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_millis(500));
        loop {
            tokio::select! {
                () = stop.cancelled() => return,
                _ = every.tick() => {}
            }
            let Some(state) = app.try_state::<crate::state::AppState>() else { continue };
            let raw = state.playback.raw_state();
            if let Some(trigger) = state.playback.supervisor.tick(std::time::Instant::now(), &raw) {
                state.playback.publish();
                let app = app.clone();
                tauri::async_runtime::spawn(async move { recover(app, trigger).await });
            }
        }
    });
}

/// Called for every engine state: starts a recovery when the supervisor asks.
pub(super) fn recover_if_needed<R: Runtime>(app: &AppHandle<R>, state: &PlayerState) {
    let Some(app_state) = app.try_state::<crate::state::AppState>() else { return };
    if let Some(trigger) = app_state.playback.supervisor.observe(state) {
        let app = app.clone();
        tauri::async_runtime::spawn(async move { recover(app, trigger).await });
    }
}

/// Diagnoses the failure, applies the bounded recovery decision and reports
/// each step to the UI (`player://issue`).
/// Resolves another version of an item into a stream (the app reads the
/// catalog; tools and tests map it themselves).
pub type ResolveFn = dyn Fn(crate::catalog::query::PlayableRef, tokio_util::sync::CancellationToken) -> std::pin::Pin<Box<dyn std::future::Future<Output = AppResult<request::StreamRequest>> + Send>>
    + Send
    + Sync;

async fn recover<R: Runtime>(app: AppHandle<R>, trigger: supervisor::Trigger) {
    let Some(state) = app.try_state::<crate::state::AppState>() else { return };
    let resolver = app.clone();
    let resolve: Box<ResolveFn> = Box::new(move |item, cancel| {
        let app = resolver.clone();
        Box::pin(async move {
            let state = app.try_state::<crate::state::AppState>().ok_or(AppError::Cancelled)?;
            // The failed stream is closed; the other version may be on another source.
            state.media.claim_playback_for(item, &cancel).await?;
            let r = resolve_item(&state, item, &cancel).await;
            if r.is_err() {
                state.media.release_failed_playback(&cancel);
            }
            r.map(|r| r.req)
        })
    });
    let reporter = app.clone();
    let report = move |i: supervisor::PlaybackIssue| {
        let _ = reporter.emit(PLAYER_ISSUE_EVENT, i);
    };
    run_recovery(&state.playback, trigger, state.sources.http(), resolve.as_ref(), &report).await;
}

/// One recovery round for `trigger`: diagnose the stream, decide, then
/// reload, fail over to another version, or give up. Shared by the app and
/// the playback test tools, so both exercise the same path.
#[doc(hidden)]
pub async fn run_recovery(
    pm: &PlaybackManager,
    trigger: supervisor::Trigger,
    client: &reqwest::Client,
    resolve: &ResolveFn,
    report: &(dyn Fn(supervisor::PlaybackIssue) + Send + Sync),
) {
    pm.publish(); // shows Recovering
    let title = trigger.req.title.clone();
    let issue = |status: &str, d: Option<probe::Diagnosis>, action: Option<recovery::Action>, message: String| supervisor::PlaybackIssue {
        title: title.clone(),
        status: status.to_owned(),
        stage: d.as_ref().and_then(|d| d.failed_stage).or(if d.as_ref().is_some_and(probe::Diagnosis::network_ok) { Some(probe::Stage::Decoder) } else { None }),
        message,
        action,
        attempt: trigger.attempt.loads,
        diagnosis: d,
    };
    let (action, diagnosis) = if trigger.live_end() {
        (trigger.decide(None), None)
    } else {
        let checking = match trigger.cause {
            supervisor::Cause::Stall => "Playback stalled; checking the stream…",
            supervisor::Cause::OpenTimeout => "The stream is slow to start; checking it…",
            _ => "Checking the stream…",
        };
        report(issue("diagnosing", None, None, checking.into()));
        // A stalled (or never-starting) stream still holds its connection: the
        // check would be one too many for a source at its limit.
        if matches!(trigger.cause, supervisor::Cause::Stall | supervisor::Cause::OpenTimeout) {
            match pm.close_stream(|| pm.supervisor.is_current(trigger.token)).await {
                Ok(()) => {}
                Err(AppError::Cancelled) => return, // the user started something else
                Err(e) => tracing::warn!("could not close the stalled stream: {e}"),
            }
        }
        let probe_req = request::StreamRequest { url: trigger.url().to_owned(), ..trigger.req.clone() };
        let d = probe::diagnose(client, &probe_req, &tokio_util::sync::CancellationToken::new()).await;
        (trigger.decide(Some(&d)), Some(d))
    };
    if !pm.supervisor.is_current(trigger.token) {
        return; // the user started something else meanwhile
    }
    let message = match (&action, &diagnosis, trigger.cause) {
        (recovery::Action::GiveUp { reason }, _, _) => trigger.req.redact(reason),
        (recovery::Action::Failover { .. }, _, _) => "Switching to another version of this item".into(),
        (_, Some(d), supervisor::Cause::Stall) if d.network_ok() => "Playback stalled; reconnecting".into(),
        (_, Some(d), supervisor::Cause::OpenTimeout) if d.network_ok() => "The stream did not start in time; reconnecting".into(),
        (_, Some(d), _) => d.message.clone(),
        (_, None, _) => "The live stream ended; reconnecting".into(),
    };
    tracing::warn!(title = %trigger.req.title, ?action, cause = ?trigger.cause, "playback recovery: {message}");
    let gave_up = matches!(action, recovery::Action::GiveUp { .. });
    report(issue(if gave_up { "failed" } else { "recovering" }, diagnosis, Some(action.clone()), message));
    if let recovery::Action::Retry { delay_ms } = action {
        tokio::time::sleep(std::time::Duration::from_millis(u64::from(delay_ms))).await;
    }
    let limits = machine::Limits::from_plan(&pm.buffer_plan(&trigger.req));
    match pm.supervisor.apply(trigger.token, &action, trigger.cause, limits) {
        supervisor::Next::Stop => {
            if gave_up {
                pm.flow().step = Step::Failed;
                pm.publish();
            }
        }
        supervisor::Next::Load { req, url, software, start } => {
            let plan = pm.buffer_plan(&req);
            let opts = LoadOptions { software_decode: software, start, properties: plan.properties() };
            if let Err(e) = pm.with_engine(|e| e.load_with(&req, &url, &opts)) {
                tracing::warn!("recovery reload failed: {e}");
            }
            pm.publish();
        }
        supervisor::Next::Failover { item, start } => {
            let cancel = pm.cancel.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
            if !pm.supervisor.is_current(trigger.token) {
                return; // that token may already be a newer request's
            }
            match resolve(item, cancel).await {
                Ok(req) => {
                    let plan = pm.buffer_plan(&req);
                    if !pm.supervisor.switch_to(trigger.token, req.clone(), machine::Limits::from_plan(&plan)) {
                        return;
                    }
                    let opts = LoadOptions { software_decode: false, start, properties: plan.properties() };
                    if let Err(e) = pm.with_engine(|e| e.load_with(&req, &req.url, &opts)) {
                        tracing::warn!("failover load failed: {e}");
                    }
                    {
                        let mut f = pm.flow();
                        f.live = req.live;
                        f.title = Some(req.title.clone());
                    }
                    pm.prefs.lock().unwrap_or_else(std::sync::PoisonError::into_inner).effective_buffer = plan.effective;
                    pm.publish();
                }
                Err(e) => {
                    pm.supervisor.abandon(trigger.token);
                    if !matches!(e, AppError::Cancelled) {
                        pm.flow().step = Step::Failed;
                        report(issue("failed", None, None, format!("Another version could not be opened: {}", crate::logging::redact(&e.to_string()))));
                    }
                    pm.publish();
                }
            }
        }
    }
}
