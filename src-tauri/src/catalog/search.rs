//! Global search: channels, movies, series, episodes and guide programmes,
//! grouped, from the SQLite FTS5 indexes (Unicode-aware, accents folded:
//! "café" finds "Cafe" and the reverse). Nothing is filtered in memory
//! beyond the handful of rows each group returns.
//!
//! Every group only lists what an enabled source offers, or one chosen
//! source when the search is limited to it. Episodes are searchable once
//! their series' episode list has been loaded from the source.

use std::collections::{HashMap, HashSet};

use rusqlite::{params_from_iter, types::Value as Sql, Connection};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::discover::{self, DiscoverItem};
use super::library::{self, LibraryChannel, Scope};
use super::query::fts_query;
use crate::error::{AppError, AppResult};
use crate::ids::PlaylistId;
use crate::metadata::matcher::MediaKind;

const DAY_MS: i64 = 86_400_000;
/// Programmes starting within this window are offered.
const PROGRAM_HORIZON_MS: i64 = 7 * DAY_MS;
pub const MAX_GROUP: u32 = 20;
/// Recent searches kept.
pub const RECENT_LIMIT: u32 = 12;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum SearchGroup {
    Channels,
    Movies,
    Series,
    Episodes,
    Programs,
}

pub const ALL_GROUPS: [SearchGroup; 5] =
    [SearchGroup::Channels, SearchGroup::Movies, SearchGroup::Series, SearchGroup::Episodes, SearchGroup::Programs];

#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchRequest {
    pub text: String,
    /// Groups to search; all when empty.
    #[serde(default)]
    pub groups: Vec<SearchGroup>,
    /// Limit results to one source (a provider's playlist).
    pub playlist_id: Option<PlaylistId>,
    /// Results per group (default 8, at most 20).
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EpisodeHit {
    #[ts(type = "number")]
    pub episode_id: i64,
    #[ts(type = "number")]
    pub series_id: i64,
    pub series_title: String,
    #[ts(type = "number")]
    pub season: i64,
    #[ts(type = "number")]
    pub number: i64,
    pub title: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramHit {
    #[ts(type = "number")]
    pub program_id: i64,
    #[ts(type = "number")]
    pub channel_id: i64,
    pub channel_name: String,
    pub channel_logo: Option<String>,
    pub title: String,
    /// Guide-corrected times, epoch milliseconds.
    #[ts(type = "number")]
    pub start_ms: i64,
    #[ts(type = "number")]
    pub end_ms: i64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchResults {
    pub channels: Vec<LibraryChannel>,
    pub movies: Vec<DiscoverItem>,
    pub series: Vec<DiscoverItem>,
    pub episodes: Vec<EpisodeHit>,
    pub programs: Vec<ProgramHit>,
}

pub fn search(conn: &Connection, req: &SearchRequest, now_ms: i64) -> AppResult<SearchResults> {
    if req.text.chars().count() > 200 {
        return Err(AppError::InvalidInput("search text is too long".into()));
    }
    let Some(query) = fts_query(&req.text) else { return Ok(SearchResults::default()) };
    let scope = Scope::load(conn, req.playlist_id.as_ref())?;
    let limit = req.limit.unwrap_or(8).clamp(1, MAX_GROUP);
    let wants = |g: SearchGroup| req.groups.is_empty() || req.groups.contains(&g);
    let mut out = SearchResults::default();
    if wants(SearchGroup::Channels) {
        let ids = indexed(conn, &scope, &query, "channel", "channel_variants", "channel_id", limit)?;
        // Keep the rank order; the library returns rows in its own order.
        let mut rows: HashMap<i64, LibraryChannel> = library::channels_by_id(conn, &ids)?.into_iter().map(|c| (c.channel_id.0, c)).collect();
        out.channels = ids.iter().filter_map(|id| rows.remove(id)).collect();
    }
    if wants(SearchGroup::Movies) {
        let ids = indexed(conn, &scope, &query, "movie", "movie_variants", "movie_id", limit)?;
        out.movies = discover::cards(conn, MediaKind::Movie, &ids)?;
    }
    if wants(SearchGroup::Series) {
        let ids = indexed(conn, &scope, &query, "series", "series_sources", "series_id", limit)?;
        out.series = discover::cards(conn, MediaKind::Series, &ids)?;
    }
    if wants(SearchGroup::Episodes) {
        out.episodes = episodes(conn, &scope, &query, limit)?;
    }
    if wants(SearchGroup::Programs) {
        out.programs = programs(conn, &scope, &query, limit, now_ms)?;
    }
    Ok(out)
}

/// Best-ranked ids of one kind in `search_index` that a source in scope offers.
fn indexed(conn: &Connection, scope: &Scope, query: &str, kind: &str, variants: &str, col: &str, limit: u32) -> AppResult<Vec<i64>> {
    let mut params = vec![Sql::Text(query.to_owned()), Sql::Text(kind.to_owned())];
    let f = scope.filter("v", &mut params);
    params.push(Sql::Integer(i64::from(limit)));
    let sql = format!(
        "SELECT s.item_id FROM
           (SELECT item_id, rank FROM search_index WHERE search_index MATCH ?1 AND kind = ?2 ORDER BY rank LIMIT 2000) s
         WHERE EXISTS (SELECT 1 FROM {variants} v WHERE v.{col} = s.item_id AND {f})
         ORDER BY s.rank LIMIT ?{}",
        params.len()
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn episodes(conn: &Connection, scope: &Scope, query: &str, limit: u32) -> AppResult<Vec<EpisodeHit>> {
    let mut params = vec![Sql::Text(query.to_owned())];
    let f = scope.filter("v", &mut params);
    params.push(Sql::Integer(i64::from(limit)));
    let sql = format!(
        "SELECT e.id, x.id, x.title, s.number, e.number, e.title FROM
           (SELECT rowid, rank FROM episode_search WHERE episode_search MATCH ?1 ORDER BY rank LIMIT 2000) h
           JOIN episodes e ON e.id = h.rowid
           JOIN seasons s ON s.id = e.season_id
           JOIN series x ON x.id = s.series_id
         WHERE EXISTS (SELECT 1 FROM episode_variants v WHERE v.episode_id = e.id AND {f}){}
         ORDER BY h.rank LIMIT ?{}",
        crate::parental::visible(conn, "series", "x.id")?,
        params.len()
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        Ok(EpisodeHit { episode_id: r.get(0)?, series_id: r.get(1)?, series_title: r.get(2)?, season: r.get(3)?, number: r.get(4)?, title: r.get(5)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Programmes on now or within a week, on a channel a source in scope
/// offers, soonest first. A programme reaches a channel the way the guide
/// does: through the user's mapping, else the guide id the channel's
/// listings name (compared without case).
fn programs(conn: &Connection, scope: &Scope, query: &str, limit: u32, now_ms: i64) -> AppResult<Vec<ProgramHit>> {
    let mut stmt = conn.prepare_cached(
        "SELECT e.id, e.epg_channel, e.title,
                e.start_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000 AS s,
                e.end_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000 AS t
         FROM (SELECT rowid, rank FROM program_search WHERE program_search MATCH ?1 ORDER BY rank LIMIT 500) h
         JOIN epg_programs e ON e.id = h.rowid
         LEFT JOIN playlists pl ON pl.id = e.playlist_id
         LEFT JOIN guide_sources g ON g.id = e.guide_id
         WHERE (e.guide_id IS NULL OR g.enabled = 1)
           AND e.end_ms > ?2 - ?4 AND e.start_ms < ?3 + ?4
         ORDER BY h.rank",
    )?;
    // Stored times are uncorrected: widen by a day, then check corrected times.
    let raw: Vec<(i64, String, String, i64, i64)> = stmt
        .query_map(rusqlite::params![query, now_ms, now_ms + PROGRAM_HORIZON_MS, DAY_MS], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })?
        .collect::<Result<_, _>>()?;
    let raw: Vec<_> = raw.into_iter().filter(|p| p.4 > now_ms && p.3 < now_ms + PROGRAM_HORIZON_MS).collect();
    if raw.is_empty() {
        return Ok(Vec::new());
    }
    let keys: HashSet<String> = raw.iter().map(|p| p.1.to_lowercase()).collect();
    let channels = channels_for_keys(conn, scope, &keys)?;

    let mut hits: Vec<(i64, i64, String, i64, i64)> = Vec::new();
    let mut seen: HashSet<(i64, i64)> = HashSet::new();
    for (id, key, title, start, end) in raw {
        let Some(&channel) = channels.get(&key.to_lowercase()) else { continue };
        if seen.insert((channel, start)) {
            hits.push((id, channel, title, start, end));
        }
    }
    hits.sort_by_key(|h| (h.3, h.1));
    hits.truncate(limit as usize);
    let ids: Vec<i64> = hits.iter().map(|h| h.1).collect::<HashSet<_>>().into_iter().collect();
    let info: HashMap<i64, LibraryChannel> = library::channels_by_id(conn, &ids)?.into_iter().map(|c| (c.channel_id.0, c)).collect();
    Ok(hits
        .into_iter()
        .filter_map(|(program_id, channel_id, title, start_ms, end_ms)| {
            let c = info.get(&channel_id)?;
            Some(ProgramHit { program_id, channel_id, channel_name: c.name.clone(), channel_logo: c.logo.clone(), title, start_ms, end_ms })
        })
        .collect())
}

/// Guide id (lowercase) → the channel it belongs to, among channels in scope.
fn channels_for_keys(conn: &Connection, scope: &Scope, keys: &HashSet<String>) -> AppResult<HashMap<String, i64>> {
    let mut params: Vec<Sql> = keys.iter().map(|k| Sql::Text(k.clone())).collect();
    let list = (1..=params.len()).map(|i| format!("?{i}")).collect::<Vec<_>>().join(",");
    let f = scope.filter("v", &mut params);
    // The user's mapping wins; a mapped channel no longer uses its listings' ids.
    let sql = format!(
        "SELECT lower(m.epg_channel), m.channel_id, 0 FROM epg_mappings m
           WHERE lower(m.epg_channel) IN ({list})
             AND EXISTS (SELECT 1 FROM channel_variants v WHERE v.channel_id = m.channel_id AND {f})
         UNION ALL
         SELECT lower(v.epg_id), v.channel_id, 1 FROM channel_variants v
           WHERE lower(v.epg_id) IN ({list}) AND {f}
             AND NOT EXISTS (SELECT 1 FROM epg_mappings m WHERE m.channel_id = v.channel_id)
         ORDER BY 3, 2"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))?;
    let mut out = HashMap::new();
    for row in rows {
        let (key, channel) = row?;
        out.entry(key).or_insert(channel);
    }
    Ok(out)
}

/* --------------------------------------------------------- recent searches */

/// Remembers a search the user acted on (newest first, a few kept).
pub fn remember(conn: &Connection, text: &str, now: i64) -> AppResult<()> {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.is_empty() || text.chars().count() > 200 {
        return Ok(());
    }
    conn.execute(
        "INSERT INTO recent_searches (text, used_at) VALUES (?1, ?2)
         ON CONFLICT (text) DO UPDATE SET text = excluded.text, used_at = excluded.used_at",
        rusqlite::params![text, now],
    )?;
    conn.execute(
        "DELETE FROM recent_searches WHERE text NOT IN (SELECT text FROM recent_searches ORDER BY used_at DESC LIMIT ?1)",
        [RECENT_LIMIT],
    )?;
    Ok(())
}

pub fn recent(conn: &Connection) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare_cached("SELECT text FROM recent_searches ORDER BY used_at DESC LIMIT ?1")?;
    let rows = stmt.query_map([RECENT_LIMIT], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Forgets one recent search, or all of them.
pub fn forget(conn: &Connection, text: Option<&str>) -> AppResult<u32> {
    Ok(match text {
        Some(t) => conn.execute("DELETE FROM recent_searches WHERE text = ?1", [t])?,
        None => conn.execute("DELETE FROM recent_searches", [])?,
    } as u32)
}
