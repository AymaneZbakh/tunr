//! From a catalog version to a stream the engine can open: locator, source
//! credentials, request profile and the checks that guard them.

use super::*;

/// A stream ready for the engine.
pub struct Resolved {
    pub req: request::StreamRequest,
    pub target: crate::userdata::PlayTarget,
    pub title: String,
    /// The playlist the stream comes from (its source holds the connection).
    pub playlist: crate::ids::PlaylistId,
}

/// Looks up a version's stream: locator, source credentials and request
/// profile, then the redirect check that keeps secret headers on their origin.
pub async fn resolve_item(
    state: &crate::state::AppState,
    item: crate::catalog::query::PlayableRef,
    cancel: &tokio_util::sync::CancellationToken,
) -> AppResult<Resolved> {
    resolve_stream(&state.db, &state.sources, item, cancel).await
}

/// [`resolve_item`] for services that hold the database and sources themselves.
pub async fn resolve_stream(
    db: &crate::db::Database,
    sources: &crate::sources::service::SourceService,
    item: crate::catalog::query::PlayableRef,
    cancel: &tokio_util::sync::CancellationToken,
) -> AppResult<Resolved> {
    use crate::catalog::{query, ContentKind};
    let stream = db.read(move |c| query::stream_ref(c, item)).await?;
    let spec = sources.spec_for(&stream.playlist).await?;
    let kind = match item {
        query::PlayableRef::Channel(_) => ContentKind::Live,
        query::PlayableRef::Movie(_) => ContentKind::Movie,
        query::PlayableRef::Episode(_) => ContentKind::Series,
    };
    // Portal streams need a fresh link from the portal first.
    let locator = match &spec {
        crate::sources::SourceSpec::Stalker { account, profile, secret_headers } if stream.locator.get("type").and_then(serde_json::Value::as_str) == Some("stalker") => {
            let (url, scrub) = crate::sources::stalker::create_link(sources.http(), account, profile, secret_headers, &stream.locator, cancel).await?;
            serde_json::json!({ "type": "url", "url": url, "scrub": scrub })
        }
        _ => stream.locator.clone(),
    };
    let mut req = request::resolve(&spec, &locator, kind, &stream.title)?;
    if req.live && !req.alternates.is_empty() {
        let playlist = stream.playlist.clone();
        let reported: Option<String> = db
            .read(move |c| {
                use rusqlite::OptionalExtension;
                Ok(c.query_row("SELECT p.reported_formats FROM providers p JOIN playlists l ON l.provider_id = p.id WHERE l.id = ?1", [playlist], |r| r.get(0))
                    .optional()?
                    .flatten())
            })
            .await?;
        let allowed: Vec<String> = reported.and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default();
        request::prefer_allowed_forms(&mut req, &allowed);
    }
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    let req = probe::guard_secret_headers(sources.http(), req, cancel).await;
    if cancel.is_cancelled() {
        return Err(AppError::Cancelled);
    }
    Ok(Resolved { req, target: stream.target, title: stream.title, playlist: stream.playlist })
}
