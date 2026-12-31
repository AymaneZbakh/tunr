//! The library as the user sees it: one row per channel, movie or series across
//! every enabled source, each keeping all of its provider variants.
//!
//! * Rows are keyed by the stable item id (`channel_id`, `movie_id`,
//!   `series_id`), which survives refreshes; variant ids do not (every import
//!   writes a new generation).
//! * Grouping is conservative: it follows the identity rules in [`crate::ids`]
//!   and never merges on similarity alone. Every variant stays available.
//! * Which variant plays first is decided at play time from the user's language
//!   and quality preferences, then source priority (default source first).
//! * Every listing is a keyset page served by an index:
//!   - provider order walks each source's `(playlist, generation, position)`
//!     index in priority order, skipping items an earlier row already showed;
//!   - title / recent order walk the item tables' `sort_key` / `added_at` index.

use std::collections::{HashMap, HashSet};

use rusqlite::{params_from_iter, types::Value as Sql, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use super::query::fts_query;
use super::{ContentKind, Cursor, CursorKey, Page, SortOrder, DEFAULT_PAGE, MAX_PAGE};
use crate::error::{AppError, AppResult};
use crate::ids::PlaylistId;
use crate::settings::{AppSettings, PreferredQuality};

/* ------------------------------------------------------------------ scope */

/// The sources a library view reads, highest priority first.
#[derive(Debug, Clone, PartialEq)]
pub struct Scope(pub Vec<(PlaylistId, i64)>);

impl Scope {
    /// What the library lists: `only` when given, else the active source's
    /// playlists. One source is active at a time (the user switches between
    /// them): the default source, or the first enabled one with a playlist.
    pub fn load(conn: &Connection, only: Option<&PlaylistId>) -> AppResult<Self> {
        let mut stmt = conn.prepare_cached(
            "SELECT p.id, p.active_generation FROM playlists p JOIN providers pr ON pr.id = p.provider_id
             WHERE pr.enabled AND CASE WHEN ?1 IS NULL THEN pr.id = (
                 SELECT a.id FROM providers a WHERE a.enabled AND EXISTS (SELECT 1 FROM playlists ap WHERE ap.provider_id = a.id)
                 ORDER BY a.is_default DESC, a.created_at, a.id LIMIT 1)
               ELSE p.id = ?1 END
             ORDER BY pr.is_default DESC, pr.created_at, p.created_at, p.id",
        )?;
        let rows = stmt.query_map([only], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(Self(rows.collect::<Result<_, _>>()?))
    }

    /// Every enabled source, default first: for finding the versions of an
    /// item already chosen (a favourite or a resume point from another
    /// playlist stays playable after switching).
    pub fn enabled(conn: &Connection) -> AppResult<Self> {
        let mut stmt = conn.prepare_cached(
            "SELECT p.id, p.active_generation FROM playlists p JOIN providers pr ON pr.id = p.provider_id
             WHERE pr.enabled ORDER BY pr.is_default DESC, pr.created_at, p.created_at, p.id",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok(Self(rows.collect::<Result<_, _>>()?))
    }

    /// `(alias.playlist_id, alias.generation) IN (VALUES …)`, binding into `params`.
    pub(super) fn filter(&self, alias: &str, params: &mut Vec<Sql>) -> String {
        Self::filter_of(&self.0, alias, params)
    }

    fn filter_of(sources: &[(PlaylistId, i64)], alias: &str, params: &mut Vec<Sql>) -> String {
        if sources.is_empty() {
            return "0".to_owned();
        }
        let values: Vec<String> = sources
            .iter()
            .map(|(p, g)| {
                params.push(Sql::Text(p.to_string()));
                params.push(Sql::Integer(*g));
                format!("(?{}, ?{})", params.len() - 1, params.len())
            })
            .collect();
        format!("({alias}.playlist_id, {alias}.generation) IN (VALUES {})", values.join(", "))
    }

    fn priority(&self, playlist: &PlaylistId) -> usize {
        self.0.iter().position(|(p, _)| p == playlist).unwrap_or(usize::MAX)
    }
}

/* ------------------------------------------------------------------ kinds */

/// Table layout shared by the three listings (and episodes for playback).
struct Kind {
    content: ContentKind,
    items: &'static str,
    variants: &'static str,
    item_col: &'static str,
    /// Index on (item, playlist, generation, …): per-item probes must use it,
    /// or "listed earlier?" checks degrade into scans of the whole source.
    item_index: &'static str,
    fts: &'static str,
    has_recent: bool,
}

const CHANNELS: Kind =
    Kind { content: ContentKind::Live, items: "channels", variants: "channel_variants", item_col: "channel_id", item_index: "channel_variants_item", fts: "channel", has_recent: false };
const MOVIES: Kind =
    Kind { content: ContentKind::Movie, items: "movies", variants: "movie_variants", item_col: "movie_id", item_index: "movie_variants_item", fts: "movie", has_recent: true };
const SERIES: Kind =
    Kind { content: ContentKind::Series, items: "series", variants: "series_sources", item_col: "series_id", item_index: "series_sources_item", fts: "series", has_recent: true };

/* ------------------------------------------------------------------ query */

#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct LibraryQuery {
    /// One source, or every enabled source when absent.
    pub playlist_id: Option<PlaylistId>,
    /// Category *name*: categories with the same name in several sources are one.
    pub category: Option<String>,
    pub sort: Option<SortOrder>,
    pub search: Option<String>,
    pub favorites_only: bool,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

impl LibraryQuery {
    fn limit(&self) -> u32 {
        self.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE)
    }
}

/// Provider order packs (source index, position) into one cursor integer.
const POSITION_BITS: u32 = 40;

/// Item-level filters shared by both strategies (search, favourites).
fn item_filters(conn: &Connection, kind: &Kind, q: &LibraryQuery, item_expr: &str, params: &mut Vec<Sql>) -> AppResult<String> {
    let mut sql = String::new();
    if let Some(fts) = q.search.as_deref().and_then(fts_query) {
        params.push(Sql::Text(fts));
        sql += &format!(
            " AND {item_expr} IN (SELECT item_id FROM search_index WHERE search_index MATCH ?{} AND kind = '{}')",
            params.len(),
            kind.fts
        );
    }
    if q.favorites_only {
        sql += &format!(" AND EXISTS (SELECT 1 FROM favorites f WHERE f.{} = {item_expr})", kind.item_col);
    }
    sql += &crate::parental::visible(conn, kind.content.as_str(), item_expr)?;
    Ok(sql)
}

/// Ids of the scope's categories named `name` (inlined: integers only).
fn category_ids(conn: &Connection, kind: &Kind, scope: &Scope, name: &str) -> AppResult<String> {
    let mut params = vec![Sql::Text(kind.content.as_str().to_owned()), Sql::Text(name.to_owned())];
    let filter = scope.filter("c", &mut params);
    let sql = format!("SELECT c.id FROM categories c WHERE c.kind = ?1 AND c.name = ?2 AND {filter}");
    let mut stmt = conn.prepare(&sql)?;
    let ids: Vec<i64> = stmt.query_map(params_from_iter(params), |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok(if ids.is_empty() { "NULL".to_owned() } else { ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",") })
}

/// One listed row: the item, and the variant that put it on the page (provider order).
type Listed = (i64, Option<i64>);

fn list(conn: &Connection, kind: &Kind, q: &LibraryQuery) -> AppResult<(Scope, Vec<Listed>, Option<String>)> {
    let scope = Scope::load(conn, q.playlist_id.as_ref())?;
    let limit = q.limit() as usize;
    if scope.0.is_empty() {
        return Ok((scope, Vec::new(), None));
    }
    let categories = q.category.as_deref().map(|n| category_ids(conn, kind, &scope, n)).transpose()?;
    let mut sort = q.sort.unwrap_or_default();
    if sort == SortOrder::Recent && !kind.has_recent {
        sort = SortOrder::Position;
    }
    // The user's order exists only for favourite channels.
    if sort == SortOrder::Custom && !(kind.content == ContentKind::Live && q.favorites_only) {
        sort = SortOrder::Position;
    }
    let cursor = q.cursor.as_deref().map(Cursor::decode).transpose()?;
    let (rows, next) = match sort {
        SortOrder::Position => by_position(conn, kind, q, &scope, categories.as_deref(), cursor, limit)?,
        SortOrder::Title | SortOrder::Recent => by_item(conn, kind, q, &scope, categories.as_deref(), sort, cursor, limit)?,
        SortOrder::Custom => by_favorite_order(conn, kind, q, &scope, categories.as_deref(), cursor, limit)?,
    };
    Ok((scope, rows, next))
}

/// Provider order: each source in priority order, one row per item (its first variant).
fn by_position(
    conn: &Connection,
    kind: &Kind,
    q: &LibraryQuery,
    scope: &Scope,
    categories: Option<&str>,
    cursor: Option<Cursor>,
    limit: usize,
) -> AppResult<(Vec<Listed>, Option<String>)> {
    let (start, after) = match cursor {
        Some(Cursor { key: CursorKey::Int(k), id }) => ((k >> POSITION_BITS) as usize, Some((k & ((1 << POSITION_BITS) - 1), id))),
        Some(_) => return Err(AppError::InvalidInput("page cursor does not match the sort order".into())),
        None => (0, None),
    };
    let (variants, item, by_item) = (kind.variants, kind.item_col, kind.item_index);
    let cat = |alias: &str| categories.map_or(String::new(), |ids| format!(" AND {alias}.category_id IN ({ids})"));
    let mut out: Vec<(Listed, i64, usize)> = Vec::new();
    for (idx, (playlist, generation)) in scope.0.iter().enumerate().skip(start) {
        let want = limit + 1 - out.len();
        let mut params = vec![Sql::Text(playlist.to_string()), Sql::Integer(*generation)];
        let mut sql = format!(
            "SELECT v.id, v.{item}, v.position FROM {variants} v
             WHERE v.playlist_id = ?1 AND v.generation = ?2{}
               AND NOT EXISTS (SELECT 1 FROM {variants} w INDEXED BY {by_item} WHERE w.{item} = v.{item} AND w.playlist_id = ?1 AND w.generation = ?2
                                 AND (w.position, w.id) < (v.position, v.id){})",
            cat("v"),
            cat("w")
        );
        if idx > 0 {
            let earlier = Scope::filter_of(&scope.0[..idx], "w", &mut params);
            sql += &format!(" AND NOT EXISTS (SELECT 1 FROM {variants} w INDEXED BY {by_item} WHERE w.{item} = v.{item} AND {earlier}{})", cat("w"));
        }
        sql += &item_filters(conn, kind, q, &format!("v.{item}"), &mut params)?;
        if idx == start {
            if let Some((pos, id)) = after {
                params.push(Sql::Integer(pos));
                params.push(Sql::Integer(id));
                sql += &format!(" AND (v.position, v.id) > (?{}, ?{})", params.len() - 1, params.len());
            }
        }
        params.push(Sql::Integer(want as i64));
        sql += &format!(" ORDER BY v.position, v.id LIMIT ?{}", params.len());
        let mut stmt = conn.prepare_cached(&sql)?;
        let rows = stmt.query_map(params_from_iter(params), |r| Ok(((r.get::<_, i64>(1)?, Some(r.get(0)?)), r.get::<_, i64>(2)?, idx)))?;
        for row in rows {
            out.push(row?);
        }
        if out.len() > limit {
            break;
        }
    }
    let more = out.len() > limit;
    out.truncate(limit);
    let next = if more {
        out.last().map(|((_, v), pos, idx)| Cursor::int(((*idx as i64) << POSITION_BITS) | pos.max(&0), v.unwrap_or(0)).encode())
    } else {
        None
    };
    Ok((out.into_iter().map(|(l, _, _)| l).collect(), next))
}

/// Title or recent order: walk the item table's index, keep items any scoped source offers.
#[allow(clippy::too_many_arguments)]
fn by_item(
    conn: &Connection,
    kind: &Kind,
    q: &LibraryQuery,
    scope: &Scope,
    categories: Option<&str>,
    sort: SortOrder,
    cursor: Option<Cursor>,
    limit: usize,
) -> AppResult<(Vec<Listed>, Option<String>)> {
    let (items, variants, item) = (kind.items, kind.variants, kind.item_col);
    let recent = sort == SortOrder::Recent;
    let key = if recent { "i.added_at" } else { "i.sort_key" };
    let mut params = Vec::new();
    let in_scope = scope.filter("v", &mut params);
    let cat = categories.map_or(String::new(), |ids| format!(" AND v.category_id IN ({ids})"));
    let by_item = kind.item_index;
    // Favourites are few: from them to their items, not through every item in
    // order looking for them (CROSS JOIN keeps SQLite to that).
    let from = if q.favorites_only { format!("favorites fav CROSS JOIN {items} i ON i.id = fav.{item}") } else { format!("{items} i") };
    let mut sql = format!("SELECT i.id, {key} FROM {from} WHERE EXISTS (SELECT 1 FROM {variants} v INDEXED BY {by_item} WHERE v.{item} = i.id AND {in_scope}{cat})");
    sql += &item_filters(conn, kind, q, "i.id", &mut params)?;
    match (cursor, recent) {
        (None, _) => {}
        (Some(Cursor { key: CursorKey::Text(t), id }), false) => {
            params.push(Sql::Text(t));
            params.push(Sql::Integer(id));
            sql += &format!(" AND (i.sort_key, i.id) > (?{}, ?{})", params.len() - 1, params.len());
        }
        (Some(Cursor { key: CursorKey::Int(k), id }), true) => {
            params.push(Sql::Integer(k));
            params.push(Sql::Integer(id));
            sql += &format!(" AND (i.added_at, i.id) < (?{}, ?{})", params.len() - 1, params.len());
        }
        _ => return Err(AppError::InvalidInput("page cursor does not match the sort order".into())),
    }
    params.push(Sql::Integer(limit as i64 + 1));
    let dir = if recent { "DESC" } else { "ASC" };
    sql += &format!(" ORDER BY {key} {dir}, i.id {dir} LIMIT ?{}", params.len());
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows: Vec<(i64, Cursor)> = stmt
        .query_map(params_from_iter(params), |r| {
            let id: i64 = r.get(0)?;
            Ok((id, if recent { Cursor::int(r.get(1)?, id) } else { Cursor { key: CursorKey::Text(r.get(1)?), id } }))
        })?
        .collect::<Result<_, _>>()?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = if more { rows.last().map(|(_, c)| c.encode()) } else { None };
    Ok((rows.into_iter().map(|(id, _)| (id, None)).collect(), next))
}

/// The user's order of favourite channels (unordered ones last, oldest first).
/// Favourites are few, so the cursor is an offset.
fn by_favorite_order(
    conn: &Connection,
    kind: &Kind,
    q: &LibraryQuery,
    scope: &Scope,
    categories: Option<&str>,
    cursor: Option<Cursor>,
    limit: usize,
) -> AppResult<(Vec<Listed>, Option<String>)> {
    let offset = match cursor {
        Some(Cursor { key: CursorKey::Int(k), .. }) => k.max(0),
        Some(_) => return Err(AppError::InvalidInput("page cursor does not match the sort order".into())),
        None => 0,
    };
    let (variants, by_item) = (kind.variants, kind.item_index);
    let mut params = Vec::new();
    let in_scope = scope.filter("v", &mut params);
    let cat = categories.map_or(String::new(), |ids| format!(" AND v.category_id IN ({ids})"));
    let mut sql = format!(
        "SELECT f.channel_id FROM favorites f WHERE f.channel_id IS NOT NULL
           AND EXISTS (SELECT 1 FROM {variants} v INDEXED BY {by_item} WHERE v.channel_id = f.channel_id AND {in_scope}{cat})"
    );
    sql += &item_filters(conn, kind, q, "f.channel_id", &mut params)?;
    params.push(Sql::Integer(limit as i64 + 1));
    params.push(Sql::Integer(offset));
    sql += &format!(" ORDER BY f.position IS NULL, f.position, f.created_at, f.id LIMIT ?{} OFFSET ?{}", params.len() - 1, params.len());
    let mut stmt = conn.prepare_cached(&sql)?;
    let mut rows: Vec<i64> = stmt.query_map(params_from_iter(params), |r| r.get(0))?.collect::<Result<_, _>>()?;
    let more = rows.len() > limit;
    rows.truncate(limit);
    let next = more.then(|| Cursor::int(offset + limit as i64, 0).encode());
    Ok((rows.into_iter().map(|id| (id, None)).collect(), next))
}

/* --------------------------------------------------------------- variants */

/// One provider offer of an item.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct VariantView {
    #[ts(type = "number")]
    pub id: i64,
    pub playlist_id: PlaylistId,
    /// The source's name, as shown in Sources.
    pub source: String,
    pub name: String,
    pub quality: Option<String>,
    pub language: Option<String>,
    /// File format the source gives for the stream ("mkv", "mp4" …), when it says.
    pub container: Option<String>,
    pub category: Option<String>,
    #[ts(type = "number | null")]
    pub number: Option<i64>,
    #[serde(skip)]
    pub position: i64,
    #[serde(skip)]
    pub item: i64,
    #[serde(skip)]
    extra: Extra,
}

/// Per-kind fields the listings need from a variant.
#[derive(Debug, Clone, Default, PartialEq)]
struct Extra {
    logo: Option<String>,
    epg_id: Option<String>,
    catchup_days: i64,
    added_at: i64,
}

/// Ranking: preferred language, preferred quality, source priority, provider order.
pub struct Prefs {
    language: Option<String>,
    quality: PreferredQuality,
}

impl Prefs {
    pub fn from_settings(s: &AppSettings) -> Self {
        Self { language: s.preferred_language.clone(), quality: s.preferred_quality }
    }

    pub fn load(conn: &Connection) -> AppResult<Self> {
        Ok(Self::from_settings(&crate::settings::load(conn)?))
    }

    fn language_rank(&self, lang: Option<&str>) -> u8 {
        match (self.language.as_deref(), lang) {
            (None, _) => 0,
            (Some(want), Some(have)) if want == have => 0,
            (Some(_), Some("multi")) => 1,
            (Some(_), None) => 2,
            (Some(_), Some(_)) => 3,
        }
    }

    fn quality_rank(&self, q: Option<&str>) -> u8 {
        let order: &[Option<&str>] = match self.quality {
            PreferredQuality::Auto => &[Some("FHD"), Some("HD"), Some("4K"), None, Some("SD")],
            PreferredQuality::Best => &[Some("4K"), Some("FHD"), Some("HD"), None, Some("SD")],
            PreferredQuality::Fhd => &[Some("FHD"), Some("4K"), Some("HD"), None, Some("SD")],
            PreferredQuality::Hd => &[Some("HD"), Some("FHD"), None, Some("SD"), Some("4K")],
            PreferredQuality::Sd => &[Some("SD"), None, Some("HD"), Some("FHD"), Some("4K")],
        };
        order.iter().position(|o| *o == q).unwrap_or(order.len()) as u8
    }

    /// Sorts `variants` best first.
    pub fn rank(&self, scope: &Scope, variants: &mut [VariantView]) {
        variants.sort_by_key(|v| {
            (
                self.language_rank(v.language.as_deref()),
                self.quality_rank(v.quality.as_deref()),
                scope.priority(&v.playlist_id),
                v.position,
                v.id,
            )
        });
    }
}

/// Every scoped variant of `items`, grouped by item and ranked best first.
fn variants_of(conn: &Connection, kind: &Kind, scope: &Scope, prefs: &Prefs, items: &[i64]) -> AppResult<HashMap<i64, Vec<VariantView>>> {
    let mut grouped: HashMap<i64, Vec<VariantView>> = HashMap::new();
    if items.is_empty() || scope.0.is_empty() {
        return Ok(grouped);
    }
    let (variants, item) = (kind.variants, kind.item_col);
    let (name, number, extra, container) = match kind.content {
        ContentKind::Live => ("v.name", "v.number", "coalesce(v.logo, ''), v.epg_id, v.catchup_days, 0", "NULL"),
        ContentKind::Movie => ("v.title", "NULL", "'', NULL, 0, v.added_at", "v.container"),
        ContentKind::Series => ("v.title", "NULL", "'', NULL, 0, v.added_at", "NULL"),
    };
    let quality = if kind.content == ContentKind::Series { "NULL" } else { "v.quality" };
    let mut params = Vec::new();
    let in_scope = scope.filter("v", &mut params);
    let ids = items.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
    // Items the parental lock hides have no playable version.
    let unlocked = if kind.items == "episodes" { crate::parental::visible_episode(conn, "v.episode_id")? } else { crate::parental::visible(conn, kind.content.as_str(), &format!("v.{item}"))? };
    let sql = format!(
        "SELECT v.id, v.{item}, v.playlist_id, pr.name, {name}, {quality}, v.language, c.name, {number}, v.position, {extra}, {container}
         FROM {variants} v
         JOIN playlists p ON p.id = v.playlist_id JOIN providers pr ON pr.id = p.provider_id
         LEFT JOIN categories c ON c.id = v.category_id
         WHERE v.{item} IN ({ids}) AND {in_scope}{unlocked}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        let logo: String = r.get(10)?;
        Ok(VariantView {
            id: r.get(0)?,
            item: r.get(1)?,
            playlist_id: r.get(2)?,
            source: r.get(3)?,
            name: r.get(4)?,
            quality: r.get(5)?,
            language: r.get(6)?,
            container: r.get(14)?,
            category: r.get(7)?,
            number: r.get(8)?,
            position: r.get::<_, Option<i64>>(9)?.unwrap_or(0),
            extra: Extra { logo: (!logo.is_empty()).then_some(logo), epg_id: r.get(11)?, catchup_days: r.get(12)?, added_at: r.get(13)? },
        })
    })?;
    for v in rows {
        let v = v?;
        grouped.entry(v.item).or_default().push(v);
    }
    for list in grouped.values_mut() {
        prefs.rank(scope, list);
    }
    Ok(grouped)
}

fn distinct<'a>(values: impl Iterator<Item = Option<&'a str>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in values.flatten() {
        if !out.iter().any(|o| o == v) {
            out.push(v.to_owned());
        }
    }
    out
}

/* ------------------------------------------------------------------ rows */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LibraryChannel {
    pub channel_id: crate::ids::ChannelId,
    pub name: String,
    #[ts(type = "number | null")]
    pub number: Option<i64>,
    pub logo: Option<String>,
    /// Guide id: the user's mapping when set, else the provider's.
    pub epg_id: Option<String>,
    /// The guide id was chosen by the user.
    pub epg_mapped: bool,
    pub category: Option<String>,
    /// Quality of the version that plays first.
    pub quality: Option<String>,
    pub qualities: Vec<String>,
    pub languages: Vec<String>,
    pub variants: u32,
    #[ts(type = "number")]
    pub catchup_days: i64,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LibraryMovie {
    pub movie_id: crate::ids::MovieId,
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    pub quality: Option<String>,
    pub qualities: Vec<String>,
    pub languages: Vec<String>,
    pub variants: u32,
    #[ts(type = "number | null")]
    pub added_at: Option<i64>,
    pub favorite: bool,
    pub progress: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LibrarySeries {
    pub series_id: crate::ids::SeriesId,
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    pub languages: Vec<String>,
    /// Number of sources listing the series.
    pub variants: u32,
    #[ts(type = "number | null")]
    pub added_at: Option<i64>,
    pub favorite: bool,
}

pub fn channels(conn: &Connection, q: &LibraryQuery) -> AppResult<Page<LibraryChannel>> {
    let (scope, listed, next) = list(conn, &CHANNELS, q)?;
    Ok(Page { items: channel_rows(conn, &scope, listed)?, next_cursor: next })
}

/// Channels played most recently (once each), newest first; only those an
/// enabled source still offers.
pub fn recent_channels(conn: &Connection, limit: u32) -> AppResult<Vec<LibraryChannel>> {
    let scope = Scope::load(conn, None)?;
    let mut stmt = conn.prepare_cached(
        "SELECT channel_id FROM playback_history WHERE channel_id IS NOT NULL
         GROUP BY channel_id ORDER BY max(started_at) DESC, max(id) DESC LIMIT ?1",
    )?;
    let listed: Vec<Listed> = stmt.query_map([i64::from(limit.clamp(1, 200)) * 2], |r| Ok((r.get(0)?, None)))?.collect::<Result<_, _>>()?;
    let mut rows = channel_rows(conn, &scope, listed)?;
    rows.truncate(limit as usize);
    Ok(rows)
}

/// Channels by id, in the order given (ids no enabled source offers are left out).
pub fn channels_by_id(conn: &Connection, ids: &[i64]) -> AppResult<Vec<LibraryChannel>> {
    let scope = Scope::enabled(conn)?;
    channel_rows(conn, &scope, ids.iter().map(|i| (*i, None)).collect())
}

fn channel_rows(conn: &Connection, scope: &Scope, listed: Vec<Listed>) -> AppResult<Vec<LibraryChannel>> {
    let prefs = Prefs::load(conn)?;
    let ids: Vec<i64> = listed.iter().map(|(i, _)| *i).collect();
    let variants = variants_of(conn, &CHANNELS, scope, &prefs, &ids)?;
    let mut head = conn.prepare_cached(
        "SELECT c.name, c.logo, c.epg_id, EXISTS (SELECT 1 FROM favorites f WHERE f.channel_id = c.id),
                (SELECT m.epg_channel FROM epg_mappings m WHERE m.channel_id = c.id)
         FROM channels c WHERE c.id = ?1",
    )?;
    let mut items = Vec::with_capacity(listed.len());
    for (id, listed_variant) in listed {
        let Some(vs) = variants.get(&id) else { continue };
        let best = &vs[0];
        // Number and category come from the row that placed the item in this list.
        let shown = listed_variant.and_then(|lv| vs.iter().find(|v| v.id == lv)).unwrap_or(best);
        let (name, logo, epg, favorite, mapped): (String, Option<String>, Option<String>, bool, Option<String>) =
            head.query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?;
        items.push(LibraryChannel {
            channel_id: crate::ids::ChannelId(id),
            name: if best.name.is_empty() { name } else { best.name.clone() },
            number: shown.number,
            logo: best.extra.logo.clone().or(logo),
            epg_mapped: mapped.is_some(),
            epg_id: mapped.or_else(|| best.extra.epg_id.clone()).or(epg),
            category: shown.category.clone(),
            quality: best.quality.clone(),
            qualities: distinct(vs.iter().map(|v| v.quality.as_deref())),
            languages: distinct(vs.iter().map(|v| v.language.as_deref())),
            variants: vs.len() as u32,
            catchup_days: vs.iter().map(|v| v.extra.catchup_days).max().unwrap_or(0),
            favorite,
        });
    }
    Ok(items)
}

pub fn movies(conn: &Connection, q: &LibraryQuery) -> AppResult<Page<LibraryMovie>> {
    let (scope, listed, next) = list(conn, &MOVIES, q)?;
    let prefs = Prefs::load(conn)?;
    let ids: Vec<i64> = listed.iter().map(|(i, _)| *i).collect();
    let variants = variants_of(conn, &MOVIES, &scope, &prefs, &ids)?;
    let sql = format!(
        "SELECT {}, EXISTS (SELECT 1 FROM favorites f WHERE f.movie_id = m.id), {} FROM movies m WHERE m.id = ?1",
        super::query::EFFECTIVE_MOVIE,
        super::query::PROGRESS
    );
    let mut head = conn.prepare_cached(&sql)?;
    let mut items = Vec::with_capacity(listed.len());
    for (id, _) in listed {
        let Some(vs) = variants.get(&id) else { continue };
        let row = head.query_row([id], |r| {
            Ok(LibraryMovie {
                movie_id: crate::ids::MovieId(id),
                title: r.get(0)?,
                year: r.get(1)?,
                poster: r.get(2)?,
                rating: r.get(3)?,
                quality: vs[0].quality.clone(),
                qualities: distinct(vs.iter().map(|v| v.quality.as_deref())),
                languages: distinct(vs.iter().map(|v| v.language.as_deref())),
                variants: vs.len() as u32,
                added_at: vs.iter().map(|v| v.extra.added_at).max().filter(|a| *a > 0),
                favorite: r.get(4)?,
                progress: r.get(5)?,
            })
        })?;
        items.push(row);
    }
    Ok(Page { items, next_cursor: next })
}

pub fn series(conn: &Connection, q: &LibraryQuery) -> AppResult<Page<LibrarySeries>> {
    let (scope, listed, next) = list(conn, &SERIES, q)?;
    let prefs = Prefs::load(conn)?;
    let ids: Vec<i64> = listed.iter().map(|(i, _)| *i).collect();
    let variants = variants_of(conn, &SERIES, &scope, &prefs, &ids)?;
    let mut head = conn.prepare_cached(
        "SELECT coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.series_id = s.id AND o.field = 'title'), s.title),
                s.year, s.poster, s.rating, EXISTS (SELECT 1 FROM favorites f WHERE f.series_id = s.id)
         FROM series s WHERE s.id = ?1",
    )?;
    let mut items = Vec::with_capacity(listed.len());
    for (id, _) in listed {
        let Some(vs) = variants.get(&id) else { continue };
        let row = head.query_row([id], |r| {
            Ok(LibrarySeries {
                series_id: crate::ids::SeriesId(id),
                title: r.get(0)?,
                year: r.get(1)?,
                poster: r.get(2)?,
                rating: r.get(3)?,
                languages: distinct(vs.iter().map(|v| v.language.as_deref())),
                variants: vs.len() as u32,
                added_at: vs.iter().map(|v| v.extra.added_at).max().filter(|a| *a > 0),
                favorite: r.get(4)?,
            })
        })?;
        items.push(row);
    }
    Ok(Page { items, next_cursor: next })
}

/* ------------------------------------------------------- categories, totals */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LibraryCategory {
    pub name: String,
    /// Distinct items in the category.
    pub items: u32,
}

fn kind_of(kind: ContentKind) -> &'static Kind {
    match kind {
        ContentKind::Live => &CHANNELS,
        ContentKind::Movie => &MOVIES,
        ContentKind::Series => &SERIES,
    }
}

/// Categories merged by name across the scope, in the order sources list them.
/// Counts are distinct items per name (an item two sources file under the same
/// name counts once). Two passes, no per-category subqueries.
pub fn categories(conn: &Connection, playlist: Option<&PlaylistId>, kind: ContentKind) -> AppResult<Vec<LibraryCategory>> {
    let scope = Scope::load(conn, playlist)?;
    let k = kind_of(kind);
    let mut params = vec![Sql::Text(kind.as_str().to_owned())];
    let in_scope = scope.filter("c", &mut params);
    let unlocked = crate::parental::visible(conn, "category", "c.id")?;
    let mut stmt = conn.prepare(&format!("SELECT c.id, c.name, c.playlist_id, c.position FROM categories c WHERE c.kind = ?1 AND {in_scope}{unlocked}"))?;
    // Category id → name index; name → (source priority, position, distinct items).
    let mut names: Vec<String> = Vec::new();
    let mut by_name: HashMap<String, usize> = HashMap::new();
    // "Other" (what sources never named) last, whichever source it is from.
    let mut order: Vec<(bool, usize, i64)> = Vec::new();
    let mut of_category: HashMap<i64, usize> = HashMap::new();
    let mut rows = stmt.query(params_from_iter(params))?;
    while let Some(r) = rows.next()? {
        let (id, name, playlist, position): (i64, String, PlaylistId, i64) = (r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?);
        let rank = (position >= super::write::OTHER_POSITION, scope.priority(&playlist), position);
        let n = match by_name.get(&name) {
            Some(&n) => {
                order[n] = order[n].min(rank);
                n
            }
            None => {
                by_name.insert(name.clone(), names.len());
                names.push(name);
                order.push(rank);
                names.len() - 1
            }
        };
        of_category.insert(id, n);
    }
    if names.is_empty() {
        return Ok(Vec::new());
    }
    let mut params = Vec::new();
    let in_scope = scope.filter("v", &mut params);
    let mut stmt = conn.prepare(&format!(
        // In the order listed, which is how the rows lie in the file; in title
        // order (SQLite's own choice) it reads all over it, five times slower.
        "SELECT v.category_id, v.{item} FROM {variants} v INDEXED BY {variants}_page WHERE {in_scope} AND v.category_id IS NOT NULL",
        item = k.item_col,
        variants = k.variants
    ))?;
    let mut seen: HashSet<(usize, i64)> = HashSet::new();
    let mut rows = stmt.query(params_from_iter(params))?;
    while let Some(r) = rows.next()? {
        if let Some(&n) = of_category.get(&r.get::<_, i64>(0)?) {
            seen.insert((n, r.get(1)?));
        }
    }
    let mut counts = vec![0u32; names.len()];
    for (n, _) in &seen {
        counts[*n] += 1;
    }
    let mut out: Vec<(LibraryCategory, (bool, usize, i64))> =
        names.into_iter().zip(counts).zip(order).filter(|((_, c), _)| *c > 0).map(|((name, items), rank)| (LibraryCategory { name, items }, rank)).collect();
    out.sort_by_key(|(_, rank)| *rank);
    Ok(out.into_iter().map(|(c, _)| c).collect())
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LibraryTotals {
    pub channels: u32,
    pub movies: u32,
    pub series: u32,
}

/// Distinct items the scope offers.
pub fn totals(conn: &Connection, playlist: Option<&PlaylistId>) -> AppResult<LibraryTotals> {
    let scope = Scope::load(conn, playlist)?;
    let count = |k: &Kind| -> AppResult<u32> {
        let mut params = Vec::new();
        let in_scope = scope.filter("v", &mut params);
        // Walks the (item, playlist, generation) index: covering and already in item order.
        let sql = format!("SELECT count(DISTINCT v.{}) FROM {} v INDEXED BY {} WHERE {in_scope}", k.item_col, k.variants, k.item_index);
        Ok(conn.query_row(&sql, params_from_iter(params), |r| r.get(0))?)
    };
    Ok(LibraryTotals { channels: count(&CHANNELS)?, movies: count(&MOVIES)?, series: count(&SERIES)? })
}

/* --------------------------------------------------------- items & playback */

/// A playable item by stable id.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ItemRef {
    pub kind: ItemKind,
    #[ts(type = "number")]
    pub id: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ItemKind {
    Channel,
    Movie,
    Episode,
}

const EPISODES: Kind = Kind {
    content: ContentKind::Series,
    items: "episodes",
    variants: "episode_variants",
    item_col: "episode_id",
    item_index: "episode_variants_item",
    fts: "",
    has_recent: false,
};

fn item_kind(kind: ItemKind) -> &'static Kind {
    match kind {
        ItemKind::Channel => &CHANNELS,
        ItemKind::Movie => &MOVIES,
        ItemKind::Episode => &EPISODES,
    }
}

/// Every version of an item across enabled sources, best first.
pub fn variants(conn: &Connection, item: ItemRef) -> AppResult<Vec<VariantView>> {
    let scope = Scope::enabled(conn)?;
    let prefs = Prefs::load(conn)?;
    let kind = item_kind(item.kind);
    if item.kind == ItemKind::Episode {
        return episode_variants(conn, &scope, &prefs, item.id);
    }
    Ok(variants_of(conn, kind, &scope, &prefs, &[item.id])?.remove(&item.id).unwrap_or_default())
}

fn episode_variants(conn: &Connection, scope: &Scope, prefs: &Prefs, episode: i64) -> AppResult<Vec<VariantView>> {
    let mut params = vec![Sql::Integer(episode)];
    let in_scope = scope.filter("v", &mut params);
    // An episode's language is its own listing's when the copy doesn't say.
    let sql = format!(
        "SELECT v.id, v.playlist_id, pr.name, v.title, v.quality, lower(coalesce(v.language, ss.language)), v.container FROM episode_variants v
         JOIN playlists p ON p.id = v.playlist_id JOIN providers pr ON pr.id = p.provider_id
         LEFT JOIN series_sources ss ON ss.playlist_id = v.playlist_id AND ss.generation = v.generation AND ss.source_id = v.listing
         WHERE v.episode_id = ?1 AND {in_scope}"
    );
    let mut stmt = conn.prepare(&sql)?;
    let mut out: Vec<VariantView> = stmt
        .query_map(params_from_iter(params), |r| {
            Ok(VariantView {
                id: r.get(0)?,
                item: episode,
                playlist_id: r.get(1)?,
                source: r.get(2)?,
                name: r.get(3)?,
                quality: r.get(4)?,
                language: r.get(5)?,
                container: r.get(6)?,
                category: None,
                number: None,
                position: 0,
                extra: Extra::default(),
            })
        })?
        .collect::<Result<_, _>>()?;
    prefs.rank(scope, &mut out);
    Ok(out)
}

/// Every source listing a series, best first.
pub fn series_sources(conn: &Connection, id: crate::ids::SeriesId) -> AppResult<Vec<VariantView>> {
    let scope = Scope::enabled(conn)?;
    let prefs = Prefs::load(conn)?;
    Ok(variants_of(conn, &SERIES, &scope, &prefs, &[id.0])?.remove(&id.0).unwrap_or_default())
}

/// The variant to play: `wanted` if it is still offered, else the best one.
/// Refreshes replace variant rows, so a remembered variant id may be gone; the
/// item id is stable, so playback (and "Try again") keeps working.
pub fn resolve(conn: &Connection, item: ItemRef, wanted: Option<i64>) -> AppResult<super::query::PlayableRef> {
    Ok(resolve_with_fallbacks(conn, item, wanted, 0)?.0)
}

/// The version, of `versions`, to go on with when none is asked for: the one
/// an unfinished film or episode was last played in; for another episode, one
/// in the language its series was last watched in. None: no reason to prefer any.
pub fn last_version<'a>(conn: &Connection, item: ItemRef, versions: &'a [VariantView]) -> AppResult<Option<&'a VariantView>> {
    let column = match item.kind {
        ItemKind::Channel => return Ok(None),
        ItemKind::Movie => "movie_id",
        ItemKind::Episode => "episode_id",
    };
    type Played = (i64, Option<String>, Option<String>);
    let own: Option<Played> = conn
        .query_row(
            &format!(
                "SELECT variant_id, language, quality FROM playback_history
                 WHERE {column} = ?1 AND variant_id IS NOT NULL
                   AND EXISTS (SELECT 1 FROM watch_progress p WHERE p.{column} = ?1 AND p.completed = 0 AND p.position_ms > 0)
                 ORDER BY started_at DESC, id DESC LIMIT 1"
            ),
            [item.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if let Some((id, language, quality)) = own {
        let mut alike = versions.iter().filter(|v| v.language == language && v.quality == quality).peekable();
        let first = alike.peek().copied();
        // The same one, unless a refresh gave it another id; else one like it.
        let found = alike.find(|v| v.id == id).or(first).or_else(|| versions.iter().find(|v| language.is_some() && v.language == language));
        if found.is_some() {
            return Ok(found);
        }
    }
    if item.kind != ItemKind::Episode {
        return Ok(None);
    }
    let language: Option<String> = conn
        .query_row(
            "SELECT h.language FROM playback_history h JOIN episodes e ON e.id = h.episode_id JOIN seasons s ON s.id = e.season_id
             WHERE h.variant_id IS NOT NULL
               AND s.series_id = (SELECT s2.series_id FROM episodes e2 JOIN seasons s2 ON s2.id = e2.season_id WHERE e2.id = ?1)
             ORDER BY h.started_at DESC, h.id DESC LIMIT 1",
            [item.id],
            |r| r.get(0),
        )
        .optional()?
        .flatten();
    Ok(versions.iter().find(|v| language.is_some() && v.language == language))
}

/// The version to play (the one wanted, else the best) plus up to `max`
/// other versions, best first, for controlled failover.
pub fn resolve_with_fallbacks(
    conn: &Connection,
    item: ItemRef,
    wanted: Option<i64>,
    max: usize,
) -> AppResult<(super::query::PlayableRef, Vec<super::query::PlayableRef>)> {
    use super::query::PlayableRef;
    use crate::ids::{ChannelVariantId, EpisodeVariantId, MovieVariantId};
    let all = variants(conn, item)?;
    let chosen = match wanted.and_then(|w| all.iter().find(|v| v.id == w)) {
        Some(v) => Some(v),
        None => last_version(conn, item, &all)?.or_else(|| all.first()),
    };
    let v = chosen.ok_or_else(|| AppError::InvalidInput("no enabled source offers this item any more".into()))?.id;
    let as_ref = |id: i64| match item.kind {
        ItemKind::Channel => PlayableRef::Channel(ChannelVariantId(id)),
        ItemKind::Movie => PlayableRef::Movie(MovieVariantId(id)),
        ItemKind::Episode => PlayableRef::Episode(EpisodeVariantId(id)),
    };
    let fallbacks = all.iter().filter(|x| x.id != v).take(max).map(|x| as_ref(x.id)).collect();
    Ok((as_ref(v), fallbacks))
}

/// Search hits limited to what enabled sources offer.
pub fn search(conn: &Connection, text: &str, limit: u32) -> AppResult<Vec<super::SearchHit>> {
    use super::{SearchHit, SearchKind};
    let Some(query) = fts_query(text) else { return Ok(Vec::new()) };
    let scope = Scope::load(conn, None)?;
    let mut params = vec![Sql::Text(query), Sql::Integer(i64::from(limit.clamp(1, 200)))];
    let mut offered = |k: &Kind| {
        let f = scope.filter("v", &mut params);
        format!("EXISTS (SELECT 1 FROM {} v WHERE v.{} = s.item_id AND {f})", k.variants, k.item_col)
    };
    let (c, m, s) = (offered(&CHANNELS), offered(&MOVIES), offered(&SERIES));
    let sql = format!(
        "SELECT s.kind, s.item_id, s.title FROM
           (SELECT kind, item_id, title, rank FROM search_index WHERE search_index MATCH ?1 ORDER BY rank LIMIT 2000) s
         WHERE ((s.kind = 'channel' AND {c}) OR (s.kind = 'movie' AND {m}) OR (s.kind = 'series' AND {s})){unlocked}
         ORDER BY s.rank LIMIT ?2",
        unlocked = crate::parental::visible_search_hit(conn, "s")?
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        let kind = match r.get::<_, String>(0)?.as_str() {
            "channel" => SearchKind::Channel,
            "movie" => SearchKind::Movie,
            _ => SearchKind::Series,
        };
        Ok(SearchHit { kind, item_id: r.get(1)?, title: r.get(2)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// A movie with the version that plays first.
pub fn movie_detail(conn: &Connection, id: crate::ids::MovieId) -> AppResult<super::query::MovieDetail> {
    let all = variants(conn, ItemRef { kind: ItemKind::Movie, id: id.0 })?;
    let best = all.first().ok_or_else(|| AppError::InvalidInput("no enabled source offers this movie any more".into()))?;
    super::query::movie_detail(conn, &best.playlist_id, id).and_then(|mut d| {
        // movie_detail picks the playlist's first variant; report the ranked one.
        let row: Option<(Option<String>, Option<String>, Option<bool>)> = conn
            .query_row(
                "SELECT quality, container, json_extract(locator, '$.type') = 'xtream' FROM movie_variants WHERE id = ?1",
                [best.id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?;
        if let Some((quality, container, xtream)) = row {
            d.variant_id = crate::ids::MovieVariantId(best.id);
            d.quality = quality;
            d.container = container;
            d.can_enrich = xtream.unwrap_or(false);
        }
        Ok(d)
    })
}
