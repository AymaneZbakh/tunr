//! Xtream Codes accounts: live, movies and series loaded section by section.

use std::collections::HashSet;
use std::sync::{Mutex, PoisonError};

use super::*;

pub(super) enum XtreamOutcome {
    /// Publish; a refresh keeps the previous lists of the `kept` sections.
    Done { kept: Vec<ContentKind> },
    /// Stop: credentials refused, cancelled, or a refresh could list nothing.
    Failed(AppError),
    /// Nothing could be read through the API; the M3U export may still work.
    Unusable(AppError),
}

#[derive(Clone, Copy)]
pub(super) enum Section {
    Live,
    Movies,
    Series,
}

impl Section {
    pub(super) const ALL: [Section; 3] = [Section::Live, Section::Movies, Section::Series];

    pub(super) fn enabled(self, sections: Sections) -> bool {
        match self {
            Self::Live => sections.live,
            Self::Movies => sections.movies,
            Self::Series => sections.series,
        }
    }

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Live => "Live",
            Self::Movies => "Movies",
            Self::Series => "Series",
        }
    }
    pub(super) fn action(self) -> &'static str {
        match self {
            Self::Live => "get_live_streams",
            Self::Movies => "get_vod_streams",
            Self::Series => "get_series",
        }
    }
    pub(super) fn of_kind(kind: ContentKind) -> Self {
        match kind {
            ContentKind::Live => Self::Live,
            ContentKind::Movie => Self::Movies,
            ContentKind::Series => Self::Series,
        }
    }

    /// Fingerprint key of this section's lists.
    pub(super) fn part(self) -> &'static str {
        match self {
            Self::Live => "xtream:live",
            Self::Movies => "xtream:movies",
            Self::Series => "xtream:series",
        }
    }

    pub(super) fn categories(self) -> (&'static str, ContentKind) {
        match self {
            Self::Live => ("get_live_categories", ContentKind::Live),
            Self::Movies => ("get_vod_categories", ContentKind::Movie),
            Self::Series => ("get_series_categories", ContentKind::Series),
        }
    }
}

pub(super) async fn import_xtream(
    req: &ImportRequest<'_>,
    tracker: &Arc<Tracker>,
    account: &XtreamAccount,
    profile: &RequestProfile,
    headers: &[(String, String)],
    tx: smpsc::SyncSender<CatalogBatch>,
) -> XtreamOutcome {
    let wanted = req.options.sections;
    let sections: Vec<Section> = Section::ALL.into_iter().filter(|s| s.enabled(wanted)).collect();
    for s in &sections {
        tracker.section(s.name(), "pending", 0, None);
    }
    // Each section loads its own categories then its list; sections run
    // concurrently and become ready independently. Skipped ones never call the server.
    let run = |s: Section| {
        let tx = tx.clone();
        async move {
            if !s.enabled(wanted) {
                return Ok(0);
            }
            load_section(req, tracker, account, profile, headers, tx, s).await
        }
    };
    let (live, movies, series) = tokio::join!(run(Section::Live), run(Section::Movies), run(Section::Series));
    let results: Vec<AppResult<u64>> = Section::ALL.into_iter().zip([live, movies, series]).filter(|(s, _)| s.enabled(wanted)).map(|(_, r)| r).collect();

    if let Some(e) = results.iter().find_map(|r| r.as_ref().err().filter(|e| matches!(e, AppError::Cancelled | AppError::Unauthorized(_)))) {
        return XtreamOutcome::Failed(clone_error(e));
    }
    if let Some(e) = results.iter().find_map(|r| r.as_ref().err().filter(|e| is_writer_stopped(e))) {
        return XtreamOutcome::Failed(clone_error(e));
    }
    let failed: Vec<(Section, &AppError)> = sections.iter().zip(&results).filter_map(|(s, r)| r.as_ref().err().map(|e| (*s, e))).collect();
    if failed.len() == sections.len() {
        let parsed = tracker.parsed.load(Ordering::Relaxed);
        if parsed == 0 {
            return XtreamOutcome::Unusable(clone_error(failed[0].1));
        }
    }
    // Sections a refresh found unchanged keep their rows.
    let unchanged: Vec<ContentKind> = sections.iter().filter(|s| tracker.is_unchanged(s.part())).map(|s| s.categories().1).collect();
    if failed.is_empty() {
        return XtreamOutcome::Done { kept: unchanged };
    }
    let names = failed.iter().map(|(s, e)| format!("{} ({e})", s.name())).collect::<Vec<_>>().join(", ");
    let progressive = tracker.lock().progressive;
    if progressive {
        // First import: keep what loaded, say what didn't.
        tracker.warn(format!("Could not load: {names}"));
        XtreamOutcome::Done { kept: Vec::new() }
    } else if failed.len() == sections.len() {
        // Refresh with nothing new: keep the previous catalog as it is.
        XtreamOutcome::Failed(AppError::Provider(format!("could not load {names}")))
    } else {
        // Refresh: publish what loaded; the failed sections keep their previous lists.
        tracker.warn(format!("Could not refresh {names}; the previous list was kept"));
        XtreamOutcome::Done { kept: failed.iter().map(|(s, _)| s.categories().1).chain(unchanged).collect() }
    }
}

/// Waits before a list that was cut short is asked for again.
const LIST_RETRIES: [Duration; 4] = [Duration::from_secs(1), Duration::from_secs(3), Duration::from_secs(8), Duration::from_secs(15)];

fn push<T>(list: &mut Vec<T>, x: T) -> bool {
    list.push(x);
    true
}

pub(super) async fn load_section(
    req: &ImportRequest<'_>,
    tracker: &Arc<Tracker>,
    account: &XtreamAccount,
    profile: &RequestProfile,
    headers: &[(String, String)],
    tx: smpsc::SyncSender<CatalogBatch>,
    section: Section,
) -> AppResult<u64> {
    let name = section.name();
    tracker.section(name, "loading", 0, None);
    let (cat_action, kind) = section.categories();
    // Categories are small; a failure only costs category names (items still
    // reference them by id).
    // Part of the section's fingerprint: renamed categories are a change too.
    let mut categories_fp = String::from("none");
    match xtream::call(req.client, account, profile, headers, req.cancel, cat_action, &[]).await {
        Ok(v) => {
            let mut fp = pipe::Fingerprint::default();
            fp.update(&serde_json::to_vec(&v).unwrap_or_default());
            categories_fp = fp.hex();
            let batch = CatalogBatch {
                categories: crate::sources::json::items(&v).into_iter().filter_map(|c| xtream::category(c, kind)).collect(),
                ..CatalogBatch::default()
            };
            if !batch.categories.is_empty() {
                let tx = tx.clone();
                tokio::task::spawn_blocking(move || tx.send(batch).map_err(|_| writer_stopped())).await.map_err(join_error)??;
            }
        }
        Err(e @ (AppError::Cancelled | AppError::Unauthorized(_))) => {
            tracker.section(name, "failed", 0, Some(e.to_string()));
            return Err(e);
        }
        Err(e) => tracker.warn(format!("{name} categories could not be loaded ({e})")),
    }

    let last = Arc::new(AtomicU64::new(0));
    let bytes_cb = {
        let (t, last) = (Arc::clone(tracker), Arc::clone(&last));
        move |total: u64| {
            let prev = last.swap(total, Ordering::Relaxed);
            t.add_bytes(total.saturating_sub(prev));
        }
    };
    let items = Arc::new(AtomicU64::new(0));
    // Ids already handed to the writer, so a list read again adds only the rest.
    let seen = Arc::new(Mutex::new(HashSet::<String>::new()));
    let part = section.part();
    let mut tries = 0;
    let result = loop {
        items.store(0, Ordering::Relaxed);
        last.store(0, Ordering::Relaxed);
        let mut out = Batcher::new(tx.clone(), req.options, tracker.playlist.clone());
        let t = Arc::clone(tracker);
        let counter = Arc::clone(&items);
        let sent = Arc::clone(&seen);
        let again = tries > 0;
        let on_item = move |v| {
            if !again {
                t.parsed_one();
            }
            let take = |id: &str| sent.lock().unwrap_or_else(PoisonError::into_inner).insert(id.to_owned()) || !again;
            let new = match section {
                Section::Live => xtream::live(v).map(|c| take(&c.source_id) && push(&mut out.batch.channels, c)),
                Section::Movies => xtream::vod(v).map(|m| take(&m.source_id) && push(&mut out.batch.movies, m)),
                Section::Series => xtream::series(v).map(|s| take(&s.source_id) && push(&mut out.batch.series, s)),
            };
            match new {
                None if again => return Ok(()),
                None => {
                    t.malformed(0, "API item without an id", String::new());
                    return Ok(());
                }
                Some(new) => {
                    counter.fetch_add(1, Ordering::Relaxed);
                    if new {
                        out.added()?;
                    }
                }
            }
            Ok(())
        };
        let r = if tracker.refreshing() {
            // A refresh reads the whole list first: an unchanged section keeps its
            // rows (see `ImportSession::keep_previous`) instead of being rewritten.
            match xtream::spool_items(req.client, account, profile, headers, req.cancel, section.action(), &bytes_cb).await {
                Err(e) => Err(e),
                Ok(body) => {
                    let fingerprint = format!("{categories_fp}:{}", body.fingerprint);
                    if tracker.unchanged(part, &fingerprint) {
                        tracker.section(name, "unchanged", 0, None);
                        return Ok(0);
                    }
                    let r = xtream::read_items_file(body.path.clone(), on_item).await;
                    if r.is_ok() {
                        tracker.read(part, fingerprint);
                    }
                    r
                }
            }
        } else {
            let mut fp = pipe::Fingerprint::default();
            let r = xtream::stream_items_hashed(req.client, account, profile, headers, req.cancel, section.action(), &bytes_cb, on_item, Some(&mut fp)).await;
            if r.is_ok() {
                tracker.read(part, format!("{categories_fp}:{}", fp.hex()));
            }
            r
        };
        match r {
            // A long list over a weak connection: start it again a few times.
            Err(e) if tries < LIST_RETRIES.len() && crate::net::is_dropped(&e) => {
                tracing::warn!(section = name, items = items.load(Ordering::Relaxed), "the list was cut short; asking again");
                tokio::select! {
                    () = req.cancel.cancelled() => break Err(AppError::Cancelled),
                    () = tokio::time::sleep(LIST_RETRIES[tries]) => {}
                }
                tries += 1;
            }
            r => break r,
        }
    };
    match &result {
        Ok(_) => tracker.section(name, "ready", items.load(Ordering::Relaxed), None),
        Err(e) => tracker.section(name, "failed", items.load(Ordering::Relaxed), Some(crate::logging::redact(&e.to_string()))),
    }
    result
}
