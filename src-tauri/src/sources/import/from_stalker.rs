//! Stalker portals: paged listings per section.

use super::*;

pub(super) async fn import_stalker(
    req: &ImportRequest<'_>,
    tracker: &Arc<Tracker>,
    account: &stalker::StalkerAccount,
    profile: &RequestProfile,
    headers: &[(String, String)],
    tx: smpsc::SyncSender<CatalogBatch>,
) -> AppResult<()> {
    let portal = stalker::Portal::open(req.client, account, profile, headers, req.cancel).await?;
    let wanted = req.options.sections;
    let sections: Vec<Section> = Section::ALL.into_iter().filter(|s| s.enabled(wanted)).collect();
    for s in &sections {
        tracker.section(s.name(), "pending", 0, None);
    }
    let run = |s: Section| {
        let (tx, portal) = (tx.clone(), &portal);
        async move {
            if !s.enabled(wanted) {
                return Ok(0);
            }
            stalker_section(req, tracker, portal, tx, s).await
        }
    };
    let (live, movies, series) = tokio::join!(run(Section::Live), run(Section::Movies), run(Section::Series));
    let results: Vec<AppResult<u64>> = Section::ALL.into_iter().zip([live, movies, series]).filter(|(s, _)| s.enabled(wanted)).map(|(_, r)| r).collect();
    if let Some(e) = results.iter().find_map(|r| r.as_ref().err().filter(|e| matches!(e, AppError::Cancelled | AppError::Unauthorized(_)) || is_writer_stopped(e))) {
        return Err(clone_error(e));
    }
    let failed: Vec<(Section, &AppError)> = sections.iter().zip(&results).filter_map(|(s, r)| r.as_ref().err().map(|e| (*s, e))).collect();
    if failed.is_empty() {
        return Ok(());
    }
    // Many portals have no separate series module: that alone is not a failure.
    let names = failed.iter().map(|(s, e)| format!("{} ({e})", s.name())).collect::<Vec<_>>().join(", ");
    if failed.len() == sections.len() {
        return Err(clone_error(failed[0].1));
    }
    if tracker.lock().progressive || failed.iter().all(|(s, _)| matches!(s, Section::Series)) {
        tracker.warn(format!("Could not load: {names}"));
        Ok(())
    } else {
        Err(AppError::Provider(format!("could not load {names}")))
    }
}

/// Loads one portal section: its categories, then its items, mapped and
/// batched on a blocking thread while pages download.
pub(super) async fn stalker_section(
    req: &ImportRequest<'_>,
    tracker: &Arc<Tracker>,
    portal: &stalker::Portal,
    tx: smpsc::SyncSender<CatalogBatch>,
    section: Section,
) -> AppResult<u64> {
    let name = section.name();
    tracker.section(name, "loading", 0, None);
    let (module, cat_action, kind) = match section {
        Section::Live => ("itv", "get_genres", ContentKind::Live),
        Section::Movies => ("vod", "get_categories", ContentKind::Movie),
        Section::Series => ("series", "get_categories", ContentKind::Series),
    };
    let categories = match portal.call(&[("type", module), ("action", cat_action)], req.cancel).await {
        Ok(js) => stalker::categories(&js, kind),
        Err(e @ (AppError::Cancelled | AppError::Unauthorized(_))) => {
            tracker.section(name, "failed", 0, Some(crate::logging::redact(&e.to_string())));
            return Err(e);
        }
        Err(e) => {
            if !matches!(section, Section::Series) {
                tracker.warn(format!("{name} categories could not be loaded ({e})"));
            }
            Vec::new()
        }
    };
    let category_ids: Vec<String> = categories.iter().map(|c| c.source_id.clone()).collect();
    if !categories.is_empty() {
        let (tx, batch) = (tx.clone(), CatalogBatch { categories, ..CatalogBatch::default() });
        tokio::task::spawn_blocking(move || tx.send(batch).map_err(|_| writer_stopped())).await.map_err(join_error)??;
    }

    // Items go to a blocking thread that maps and batches them.
    let (items_tx, mut items_rx) = tokio::sync::mpsc::channel::<Value>(2048);
    let (t, opts) = (Arc::clone(tracker), req.options);
    let consumer = tokio::task::spawn_blocking(move || -> AppResult<u64> {
        let mut out = Batcher::new(tx, opts, t.playlist.clone());
        let mut count = 0;
        while let Some(v) = items_rx.blocking_recv() {
            t.parsed_one();
            let ok = match section {
                Section::Live => stalker::channel(v).map(|c| out.batch.channels.push(c)),
                Section::Movies => stalker::vod(v).map(|item| match item {
                    stalker::VodItem::Movie(m) => out.batch.movies.push(m),
                    stalker::VodItem::Series(s, eps) => {
                        out.batch.series.push(s);
                        out.batch.episodes.extend(eps);
                    }
                }),
                Section::Series => stalker::series(v).map(|s| out.batch.series.push(s)),
            };
            if ok.is_none() {
                t.malformed(0, "portal item without an id or stream", String::new());
                continue;
            }
            count += 1;
            out.added()?;
        }
        out.flush()?;
        Ok(count)
    });

    let fetched: AppResult<()> = async {
        let send = |v: Value| {
            let items_tx = items_tx.clone();
            async move { items_tx.send(v).await.map_err(|_| writer_stopped()) }
        };
        match section {
            Section::Live => {
                let js = portal.call(&[("type", "itv"), ("action", "get_all_channels")], req.cancel).await?;
                for v in crate::sources::json::items(js.get("data").unwrap_or(&js)) {
                    send(v.clone()).await?;
                }
            }
            Section::Movies | Section::Series => {
                // "*" lists every category at once; portals that need a category get one at a time.
                let all = vec![("category".to_owned(), "*".to_owned())];
                if stalker_pages(portal, module, all, req.cancel, &items_tx).await? == 0 {
                    for id in category_ids {
                        stalker_pages(portal, module, vec![("category".to_owned(), id)], req.cancel, &items_tx).await?;
                    }
                }
            }
        }
        Ok(())
    }
    .await;
    drop(items_tx);
    let consumed = consumer.await.map_err(join_error)?;
    let result = match (fetched, consumed) {
        (Err(e), Err(w)) if is_writer_stopped(&e) => Err(w),
        (Err(e), _) => Err(e),
        (Ok(()), r) => r,
    };
    match &result {
        Ok(n) => tracker.section(name, "ready", *n, None),
        Err(e) => tracker.section(name, "failed", 0, Some(crate::logging::redact(&e.to_string()))),
    }
    result
}

/// Every page of a paged portal list, a few at a time; returns the item count.
pub(super) async fn stalker_pages(
    portal: &stalker::Portal,
    module: &'static str,
    params: Vec<(String, String)>,
    cancel: &CancellationToken,
    items: &tokio::sync::mpsc::Sender<Value>,
) -> AppResult<u64> {
    let fetch = |page: u32| {
        let (portal, params, cancel) = (portal.clone(), params.clone(), cancel.clone());
        async move {
            let refs: Vec<(&str, &str)> = params.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            portal.page(module, &refs, page, &cancel).await
        }
    };
    let (first, pages) = fetch(1).await?;
    let mut count = first.len() as u64;
    for v in first {
        items.send(v).await.map_err(|_| writer_stopped())?;
    }
    let mut next = 2;
    let mut running = tokio::task::JoinSet::new();
    loop {
        while running.len() < stalker::PAGE_CONCURRENCY && next <= pages {
            running.spawn(fetch(next));
            next += 1;
        }
        let Some(done) = running.join_next().await else { break };
        let (page, _) = done.map_err(join_error)??;
        count += page.len() as u64;
        for v in page {
            items.send(v).await.map_err(|_| writer_stopped())?;
        }
    }
    Ok(count)
}
