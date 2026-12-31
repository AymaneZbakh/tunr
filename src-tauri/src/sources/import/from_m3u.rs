//! M3U playlists, from an address or a local file.

use super::*;

pub(super) async fn import_m3u(
    req: &ImportRequest<'_>,
    tracker: &Arc<Tracker>,
    origin: &Origin,
    mask: CredentialMask,
    profile: &RequestProfile,
    headers: &[(String, String)],
    tx: smpsc::SyncSender<CatalogBatch>,
) -> AppResult<Option<String>> {
    let playlist = req.playlist.clone();
    let groups = req.db.read(move |c| super::super::groups::kinds(c, &playlist)).await?;
    tracker.lock().salt.push_str(&super::super::groups::salt(&groups));
    let (ptx, reader) = pipe::channel(pipe::PIPE_CHUNKS);
    let t = Arc::clone(tracker);
    let last = Arc::new(AtomicU64::new(0));
    let bytes_cb = {
        let (t, last) = (Arc::clone(tracker), Arc::clone(&last));
        move |total: u64| {
            let prev = last.swap(total, Ordering::Relaxed);
            t.add_bytes(total.saturating_sub(prev));
        }
    };
    // Start the transfer first so a failed request never starts a parser.
    enum Src {
        Http(reqwest::Response),
        File(std::path::PathBuf),
    }
    // A refresh reads the whole body before parsing: an unchanged playlist is
    // recognised by its fingerprint and not parsed or written again.
    let refresh = tracker.refreshing();
    let mut spooled = None;
    let src = match origin {
        Origin::Url(url) => {
            let resp = net::send(req.client, url, profile, headers, req.cancel).await?;
            if let Some(n) = resp.content_length() {
                tracker.total_bytes.store(n, Ordering::Relaxed);
            }
            if refresh {
                let body = pipe::spool_response(resp, net::PLAYLIST_LIMIT, req.cancel, &bytes_cb).await?;
                if tracker.unchanged(M3U_PART, &body.fingerprint) {
                    return Ok(None);
                }
                let path = body.path.clone();
                spooled = Some(body);
                Src::File(path)
            } else {
                Src::Http(resp)
            }
        }
        Origin::File(path) => {
            let meta = tokio::fs::metadata(path).await.map_err(|e| AppError::InvalidInput(format!("could not open the playlist file: {e}")))?;
            tracker.total_bytes.store(meta.len(), Ordering::Relaxed);
            if refresh && tracker.unchanged(M3U_PART, &pipe::fingerprint_file(path, req.cancel).await?) {
                return Ok(None);
            }
            Src::File(path.clone())
        }
    };
    let (opts, cancel) = (req.options, req.cancel.clone());
    let parser = tokio::task::spawn_blocking(move || parse_m3u(reader, mask, &groups, &t, tx, opts, &cancel));
    let mut fp = pipe::Fingerprint::default();
    let pumped = match src {
        Src::Http(resp) => pipe::pump_response_hashed(resp, ptx, net::PLAYLIST_LIMIT, req.cancel, &bytes_cb, Some(&mut fp)).await,
        Src::File(path) => pipe::pump_file_hashed(&path, ptx, req.cancel, &bytes_cb, Some(&mut fp)).await,
    };
    let parsed = parser.await.map_err(join_error)?;
    drop(spooled);
    let result = match (pumped, parsed) {
        (Err(e), _) => Err(e),
        (Ok(_), r) => r,
    };
    if result.is_ok() {
        tracker.read(M3U_PART, fp.hex());
    }
    result
}

/// Version of what an import makes of a body (parsing, classification,
/// stored fields). Bump it when that changes, so the next refresh rewrites
/// catalogs whose source did not change.
pub(super) const IMPORT_FORMAT: u32 = 2;

/// Fingerprint key of a playlist read as one M3U document.
pub(super) const M3U_PART: &str = "m3u";

pub(super) fn sniff_error(chunk: &[u8]) -> Option<AppError> {
    let head: Vec<u8> = chunk.iter().copied().skip_while(|b| b.is_ascii_whitespace() || *b == 0xEF || *b == 0xBB || *b == 0xBF).take(16).collect();
    match head.first() {
        Some(b'<') => Some(AppError::Provider("the server returned a web page instead of a playlist (wrong address, expired account, or the service is down)".into())),
        Some(b'{' | b'[') => Some(AppError::Provider("the server returned JSON data instead of a playlist (check the address and credentials)".into())),
        _ => None,
    }
}

pub(super) fn parse_m3u(
    mut reader: pipe::ChunkReader,
    mask: CredentialMask,
    groups: &super::super::groups::GroupKinds,
    tracker: &Tracker,
    tx: smpsc::SyncSender<CatalogBatch>,
    opts: ImportOptions,
    cancel: &CancellationToken,
) -> AppResult<Option<String>> {
    let mut parser = M3uParser::new();
    let mut out = Batcher::new(tx, opts, tracker.playlist.clone());
    let mut series_seen: HashSet<String> = HashSet::new();
    let mut sniffed = false;
    let mut failure: Option<AppError> = None;
    let mut entries: u64 = 0;
    let mut handle = |item: Item, out: &mut Batcher, failure: &mut Option<AppError>| match item {
        Item::Entry(e) => {
            tracker.parsed_one();
            entries += 1;
            let wanted = opts.sections;
            match m3u::map_entry(&e, &mask, groups) {
                Mapped::Channel(_) if !wanted.live => return,
                Mapped::Movie(_) if !wanted.movies => return,
                Mapped::Episode(..) if !wanted.series => return,
                Mapped::Channel(c) => out.batch.channels.push(c),
                Mapped::Movie(m) => out.batch.movies.push(m),
                Mapped::Episode(s, ep) => {
                    if series_seen.insert(s.source_id.clone()) {
                        out.batch.series.push(s);
                    }
                    out.batch.episodes.push(ep);
                }
            }
            if failure.is_none() {
                if let Err(err) = out.added() {
                    *failure = Some(err);
                }
            }
        }
        Item::Malformed(m) => tracker.malformed(m.line, m.reason, m.snippet),
    };
    while let Some(chunk) = reader.next_chunk() {
        if cancel.is_cancelled() {
            return Err(AppError::Cancelled);
        }
        if !sniffed && chunk.iter().any(|b| !b.is_ascii_whitespace()) {
            sniffed = true;
            if let Some(e) = sniff_error(&chunk) {
                return Err(e);
            }
        }
        parser.feed(&chunk, &mut |item| handle(item, &mut out, &mut failure));
        if let Some(e) = failure.take() {
            return Err(e);
        }
    }
    parser.finish(&mut |item| handle(item, &mut out, &mut failure));
    if let Some(e) = failure.take() {
        return Err(e);
    }
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    if entries == 0 && !parser.has_header && parser.bytes > 0 {
        return Err(AppError::Provider("the file is not an M3U playlist".into()));
    }
    out.flush()?;
    Ok(parser.epg_url.clone())
}
