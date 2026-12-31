//! Read side of the catalog: keyset pagination, detail, search, locators.
//!
//! Every query reads only a playlist's `active_generation`, so an import
//! that is still writing (or a refresh not yet published) is never visible.
//! Listings page with a cursor on (sort key, id), never OFFSET: page 500 of
//! a million-row playlist costs the same as page 1.

use rusqlite::{params_from_iter, types::Value as Sql, Connection, OptionalExtension, Row};
use serde::Serialize;
use ts_rs::TS;

use super::{
    CategoryRow, ChannelRow, ContentKind, Cursor, CursorKey, EpisodeRow, MovieRow, Page, PageQuery, SearchHit, SearchKind, SeasonRow,
    SeriesDetail, SeriesRow, SortOrder,
};
use crate::error::{AppError, AppResult};
use crate::ids::{ChannelVariantId, EpisodeVariantId, MovieId, MovieVariantId, PlaylistId, SeriesId};

const ACTIVE: &str = "(SELECT active_generation FROM playlists WHERE id = ?1)";

/// Turns free text into a safe FTS5 query: every word must match as a prefix.
pub fn fts_query(input: &str) -> Option<String> {
    let terms: Vec<String> = input
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .take(8)
        .map(|w| format!("\"{}\"*", w.replace('"', "")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

struct Listing {
    /// Normalized id column, used for search and favorites filters.
    item: &'static str,
    fts_kind: &'static str,
    fav_col: &'static str,
    /// Alphabetical sort expression.
    title_key: &'static str,
    has_recent: bool,
}

const CHANNELS: Listing = Listing {
    item: "channel_id",
    fts_kind: "channel",
    fav_col: "channel_id",
    title_key: "v.name COLLATE NOCASE",
    has_recent: false,
};
const MOVIES: Listing = Listing {
    item: "movie_id",
    fts_kind: "movie",
    fav_col: "movie_id",
    title_key: "v.sort_title",
    has_recent: true,
};
const SERIES: Listing = Listing {
    item: "series_id",
    fts_kind: "series",
    fav_col: "series_id",
    title_key: "v.sort_title",
    has_recent: true,
};

/// Builds WHERE/ORDER for a listing. Returns (where_sql, order_sql, key_expr, params, descending).
fn plan(conn: &Connection, l: &Listing, q: &PageQuery, favorites_only: bool) -> AppResult<(String, String, String, Vec<Sql>, bool)> {
    let mut sort = q.sort.unwrap_or_default();
    if (sort == SortOrder::Recent && !l.has_recent) || sort == SortOrder::Custom {
        sort = SortOrder::Position;
    }
    let (key, desc, text_key) = match sort {
        SortOrder::Position | SortOrder::Custom => ("v.position".to_owned(), false, false),
        SortOrder::Title => (l.title_key.to_owned(), false, true),
        SortOrder::Recent => ("v.added_at".to_owned(), true, false),
    };
    let mut params: Vec<Sql> = vec![Sql::Text(q.playlist_id.to_string())];
    let mut sql = format!("v.playlist_id = ?1 AND v.generation = {ACTIVE}");
    sql += &crate::parental::visible(conn, if l.fts_kind == "channel" { "live" } else { l.fts_kind }, &format!("v.{}", l.item))?;
    if let Some(c) = q.category_id {
        params.push(Sql::Integer(c.0));
        sql += &format!(" AND v.category_id = ?{}", params.len());
    }
    if let Some(fts) = q.search.as_deref().and_then(fts_query) {
        params.push(Sql::Text(fts));
        sql += &format!(
            " AND v.{} IN (SELECT item_id FROM search_index WHERE search_index MATCH ?{} AND kind = '{}')",
            l.item,
            params.len(),
            l.fts_kind
        );
    }
    if favorites_only {
        sql += &format!(" AND EXISTS (SELECT 1 FROM favorites f WHERE f.{} = v.{})", l.fav_col, l.item);
    }
    if let Some(c) = q.cursor.as_deref().map(Cursor::decode).transpose()? {
        match (&c.key, text_key) {
            (CursorKey::Text(t), true) => params.push(Sql::Text(t.clone())),
            (CursorKey::Int(k), false) => params.push(Sql::Integer(*k)),
            _ => return Err(AppError::InvalidInput("page cursor does not match the sort order".into())),
        }
        params.push(Sql::Integer(c.id));
        let (k, i) = (params.len() - 1, params.len());
        sql += &format!(" AND ({key}, v.id) {} (?{k}, ?{i})", if desc { "<" } else { ">" });
    }
    let dir = if desc { "DESC" } else { "ASC" };
    let order = format!("ORDER BY {key} {dir}, v.id {dir}");
    Ok((sql, order, key, params, text_key))
}

fn cursor_of(r: &Row<'_>, key_col: usize, id_col: usize, text_key: bool) -> rusqlite::Result<Cursor> {
    let id: i64 = r.get(id_col)?;
    Ok(if text_key {
        Cursor { key: CursorKey::Text(r.get(key_col)?), id }
    } else {
        Cursor::int(r.get::<_, Option<i64>>(key_col)?.unwrap_or(0), id)
    })
}

fn finish<T: ts_rs::TS>(mut rows: Vec<(T, Cursor)>, limit: u32) -> Page<T> {
    let more = rows.len() > limit as usize;
    rows.truncate(limit as usize);
    let next_cursor = if more { rows.last().map(|(_, c)| c.encode()) } else { None };
    Page { items: rows.into_iter().map(|(t, _)| t).collect(), next_cursor }
}

pub fn categories(conn: &Connection, playlist: &PlaylistId, kind: ContentKind) -> AppResult<Vec<CategoryRow>> {
    let table = match kind {
        ContentKind::Live => "channel_variants",
        ContentKind::Movie => "movie_variants",
        ContentKind::Series => "series_sources",
    };
    let sql = format!(
        "SELECT c.id, c.name, (SELECT count(*) FROM {table} v WHERE v.category_id = c.id)
         FROM categories c WHERE c.playlist_id = ?1 AND c.generation = {ACTIVE} AND c.kind = ?2{} ORDER BY c.position, c.id",
        crate::parental::visible(conn, "category", "c.id")?
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(rusqlite::params![playlist, kind.as_str()], |r| {
        Ok(CategoryRow { id: r.get(0)?, kind, name: r.get(1)?, items: r.get(2)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn channels(conn: &Connection, q: &PageQuery) -> AppResult<Page<ChannelRow>> {
    channels_filtered(conn, q, false)
}

pub fn channels_filtered(conn: &Connection, q: &PageQuery, favorites_only: bool) -> AppResult<Page<ChannelRow>> {
    let (filter, order, key, mut params, text_key) = plan(conn, &CHANNELS, q, favorites_only)?;
    params.push(Sql::Integer(i64::from(q.limit()) + 1));
    let sql = format!(
        "SELECT v.id, v.channel_id, v.name, v.number, coalesce(v.logo, c.logo), coalesce(v.epg_id, c.epg_id),
                v.quality, v.category_id, v.catchup_days,
                EXISTS (SELECT 1 FROM favorites f WHERE f.channel_id = v.channel_id), {key}
         FROM channel_variants v JOIN channels c ON c.id = v.channel_id
         WHERE {filter} {order} LIMIT ?{}",
        params.len()
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        Ok((
            ChannelRow {
                variant_id: r.get(0)?,
                channel_id: r.get(1)?,
                name: r.get(2)?,
                number: r.get(3)?,
                logo: r.get(4)?,
                epg_id: r.get(5)?,
                quality: r.get(6)?,
                category_id: r.get(7)?,
                catchup_days: r.get(8)?,
                favorite: r.get(9)?,
            },
            cursor_of(r, 10, 0, text_key)?,
        ))
    })?;
    Ok(finish(rows.collect::<Result<_, _>>()?, q.limit()))
}

/// Override-aware movie fields.
pub(super) const EFFECTIVE_MOVIE: &str = "
    coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = m.id AND o.field = 'title'), m.title),
    coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = m.id AND o.field = 'year'), m.year),
    coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = m.id AND o.field = 'poster'), m.poster),
    coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = m.id AND o.field = 'rating'), m.rating)";

pub(super) const PROGRESS: &str = "(SELECT CASE WHEN p.completed THEN 1.0 WHEN p.duration_ms > 0 THEN CAST(p.position_ms AS REAL) / p.duration_ms END
                          FROM watch_progress p WHERE p.movie_id = m.id)";

pub fn movies(conn: &Connection, q: &PageQuery) -> AppResult<Page<MovieRow>> {
    movies_filtered(conn, q, false)
}

pub fn movies_filtered(conn: &Connection, q: &PageQuery, favorites_only: bool) -> AppResult<Page<MovieRow>> {
    let (filter, order, key, mut params, text_key) = plan(conn, &MOVIES, q, favorites_only)?;
    params.push(Sql::Integer(i64::from(q.limit()) + 1));
    let sql = format!(
        "SELECT v.id, v.movie_id, {EFFECTIVE_MOVIE}, v.quality, v.category_id, nullif(v.added_at, 0),
                EXISTS (SELECT 1 FROM favorites f WHERE f.movie_id = v.movie_id), {PROGRESS}, {key}
         FROM movie_variants v JOIN movies m ON m.id = v.movie_id
         WHERE {filter} {order} LIMIT ?{}",
        params.len()
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        Ok((
            MovieRow {
                variant_id: r.get(0)?,
                movie_id: r.get(1)?,
                title: r.get(2)?,
                year: r.get(3)?,
                poster: r.get(4)?,
                rating: r.get(5)?,
                quality: r.get(6)?,
                category_id: r.get(7)?,
                added_at: r.get(8)?,
                favorite: r.get(9)?,
                progress: r.get(10)?,
            },
            cursor_of(r, 11, 0, text_key)?,
        ))
    })?;
    Ok(finish(rows.collect::<Result<_, _>>()?, q.limit()))
}

pub fn series(conn: &Connection, q: &PageQuery) -> AppResult<Page<SeriesRow>> {
    series_filtered(conn, q, false)
}

pub fn series_filtered(conn: &Connection, q: &PageQuery, favorites_only: bool) -> AppResult<Page<SeriesRow>> {
    let (filter, order, key, mut params, text_key) = plan(conn, &SERIES, q, favorites_only)?;
    params.push(Sql::Integer(i64::from(q.limit()) + 1));
    let sql = format!(
        "SELECT v.id, v.series_id,
                coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.series_id = s.id AND o.field = 'title'), s.title),
                s.year, s.poster, s.rating, v.category_id, nullif(v.added_at, 0),
                EXISTS (SELECT 1 FROM favorites f WHERE f.series_id = v.series_id), {key}
         FROM series_sources v JOIN series s ON s.id = v.series_id
         WHERE {filter} {order} LIMIT ?{}",
        params.len()
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        Ok((
            SeriesRow {
                source_row_id: r.get(0)?,
                series_id: r.get(1)?,
                title: r.get(2)?,
                year: r.get(3)?,
                poster: r.get(4)?,
                rating: r.get(5)?,
                category_id: r.get(6)?,
                added_at: r.get(7)?,
                favorite: r.get(8)?,
            },
            cursor_of(r, 9, 0, text_key)?,
        ))
    })?;
    Ok(finish(rows.collect::<Result<_, _>>()?, q.limit()))
}

pub fn series_detail(conn: &Connection, id: SeriesId) -> AppResult<SeriesDetail> {
    if crate::parental::is_hidden(conn, "series", id.0)? {
        return Err(AppError::InvalidInput("this series is in a locked category".into()));
    }
    let head = conn
        .query_row(
            "SELECT s.id, s.title, s.year, s.overview, s.poster, s.rating, EXISTS (SELECT 1 FROM favorites f WHERE f.series_id = s.id)
             FROM series s WHERE s.id = ?1",
            [id],
            |r| {
                Ok(SeriesDetail {
                    series_id: r.get(0)?,
                    title: r.get(1)?,
                    year: r.get(2)?,
                    overview: r.get(3)?,
                    poster: r.get(4)?,
                    rating: r.get(5)?,
                    favorite: r.get(6)?,
                    seasons: Vec::new(),
                })
            },
        )
        .optional()?
        .ok_or_else(|| AppError::InvalidInput("unknown series".into()))?;

    let mut seasons_stmt = conn.prepare_cached("SELECT id, number, name FROM seasons WHERE series_id = ?1 ORDER BY number")?;
    let mut episodes_stmt = conn.prepare_cached(
        "SELECT e.id, e.number, e.title, e.overview, e.air_date, e.runtime_min, e.still,
                (SELECT count(*) FROM episode_variants v
                  WHERE v.episode_id = e.id AND EXISTS (SELECT 1 FROM playlists p JOIN providers pr ON pr.id = p.provider_id
                                WHERE p.id = v.playlist_id AND p.active_generation = v.generation AND pr.enabled)),
                (SELECT CASE WHEN p.completed THEN 1.0 WHEN p.duration_ms > 0 THEN CAST(p.position_ms AS REAL) / p.duration_ms END
                   FROM watch_progress p WHERE p.episode_id = e.id)
         FROM episodes e WHERE e.season_id = ?1 ORDER BY e.number",
    )?;
    let mut seasons = Vec::new();
    let season_rows: Vec<(i64, i32, Option<String>)> =
        seasons_stmt.query_map([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<Result<_, _>>()?;
    // An episode's language is its own listing's when the copy doesn't say.
    let mut versions_stmt = conn.prepare_cached(
        "SELECT v.id, lower(coalesce(v.language, ss.language)), v.title FROM episode_variants v
         JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation
         JOIN providers pr ON pr.id = p.provider_id AND pr.enabled
         LEFT JOIN series_sources ss ON ss.playlist_id = v.playlist_id AND ss.generation = v.generation AND ss.source_id = v.listing
         WHERE v.episode_id = ?1 ORDER BY v.id",
    )?;
    for (season_id, number, name) in season_rows {
        let mut episodes: Vec<EpisodeRow> = episodes_stmt.query_map([season_id], episode_row)?.collect::<Result<_, _>>()?;
        for e in &mut episodes {
            e.versions = versions_stmt
                .query_map([e.episode_id.0], |r| {
                    let title: Option<String> = r.get(2)?;
                    Ok(super::EpisodeVersion {
                        variant_id: r.get(0)?,
                        language: r.get(1)?,
                        title: title.as_deref().and_then(crate::metadata::title::episode_name),
                    })
                })?
                .collect::<Result<_, _>>()?;
            // Its own name, the same whichever copy was listed first.
            e.title = crate::metadata::title::episode_name(&e.title)
                .or_else(|| e.versions.iter().find_map(|v| v.title.clone()))
                .unwrap_or_else(|| format!("Episode {}", e.number));
        }
        if episodes.iter().any(|e| e.variants > 0 || e.progress.is_some()) {
            seasons.push(SeasonRow { season_id: crate::ids::SeasonId(season_id), number, name, episodes });
        }
    }
    Ok(SeriesDetail { seasons, ..head })
}

fn episode_row(r: &Row<'_>) -> rusqlite::Result<EpisodeRow> {
    Ok(EpisodeRow {
        episode_id: r.get(0)?,
        number: r.get(1)?,
        title: r.get(2)?,
        overview: r.get(3)?,
        air_date: r.get(4)?,
        runtime_min: r.get(5)?,
        still: r.get(6)?,
        variants: r.get(7)?,
        progress: r.get(8)?,
        versions: Vec::new(),
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MovieDetail {
    pub movie_id: MovieId,
    pub variant_id: MovieVariantId,
    pub title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    pub runtime_min: Option<i32>,
    pub quality: Option<String>,
    pub container: Option<String>,
    pub favorite: bool,
    pub progress: Option<f64>,
    /// Whether the provider can supply more detail on demand.
    pub can_enrich: bool,
}

/// A movie as offered by one playlist (its active generation).
pub fn movie_detail(conn: &Connection, playlist: &PlaylistId, movie: MovieId) -> AppResult<MovieDetail> {
    let sql = format!(
        "SELECT m.id, v.id, {EFFECTIVE_MOVIE}, m.overview, m.runtime_min, v.quality, v.container,
                EXISTS (SELECT 1 FROM favorites f WHERE f.movie_id = m.id), {PROGRESS},
                json_extract(v.locator, '$.type') = 'xtream'
         FROM movie_variants v JOIN movies m ON m.id = v.movie_id
         WHERE v.playlist_id = ?1 AND v.generation = {ACTIVE} AND v.movie_id = ?2
         ORDER BY v.position LIMIT 1"
    );
    conn.query_row(&sql, rusqlite::params![playlist, movie], |r| {
        Ok(MovieDetail {
            movie_id: r.get(0)?,
            variant_id: r.get(1)?,
            title: r.get(2)?,
            year: r.get(3)?,
            poster: r.get(4)?,
            rating: r.get(5)?,
            overview: r.get(6)?,
            runtime_min: r.get(7)?,
            quality: r.get(8)?,
            container: r.get(9)?,
            favorite: r.get(10)?,
            progress: r.get(11)?,
            can_enrich: r.get::<_, Option<bool>>(12)?.unwrap_or(false),
        })
    })
    .optional()?
    .ok_or_else(|| AppError::InvalidInput("this movie is not in the current playlist".into()))
}

/// Full-text search over normalized titles, limited to what `playlist` offers.
pub fn search(conn: &Connection, playlist: Option<&PlaylistId>, text: &str, limit: u32) -> AppResult<Vec<SearchHit>> {
    let Some(query) = fts_query(text) else { return Ok(Vec::new()) };
    let scope = |table: &str, col: &str| {
        format!(
            "EXISTS (SELECT 1 FROM {table} v WHERE v.{col} = s.item_id AND v.playlist_id = ?3
               AND v.generation = (SELECT active_generation FROM playlists WHERE id = ?3))"
        )
    };
    let sql = match playlist {
        Some(_) => format!(
            "SELECT s.kind, s.item_id, s.title FROM
               (SELECT kind, item_id, title, rank FROM search_index WHERE search_index MATCH ?1 ORDER BY rank LIMIT 2000) s
             WHERE ((s.kind = 'channel' AND {}) OR (s.kind = 'movie' AND {}) OR (s.kind = 'series' AND {})){}
             ORDER BY s.rank LIMIT ?2",
            scope("channel_variants", "channel_id"),
            scope("movie_variants", "movie_id"),
            scope("series_sources", "series_id"),
            crate::parental::visible_search_hit(conn, "s")?
        ),
        None => format!(
            "SELECT s.kind, s.item_id, s.title FROM search_index s WHERE search_index MATCH ?1{} ORDER BY rank LIMIT ?2",
            crate::parental::visible_search_hit(conn, "s")?
        ),
    };
    let mut stmt = conn.prepare_cached(&sql)?;
    let map = |r: &Row<'_>| {
        let kind = match r.get::<_, String>(0)?.as_str() {
            "channel" => SearchKind::Channel,
            "movie" => SearchKind::Movie,
            _ => SearchKind::Series,
        };
        Ok(SearchHit { kind, item_id: r.get(1)?, title: r.get(2)? })
    };
    let limit = limit.clamp(1, 200);
    let rows: Vec<SearchHit> = match playlist {
        Some(p) => stmt.query_map(rusqlite::params![query, limit, p], map)?.collect::<Result<_, _>>()?,
        None => stmt.query_map(rusqlite::params![query, limit], map)?.collect::<Result<_, _>>()?,
    };
    Ok(rows)
}

/// What playback needs to know about a variant.
#[derive(Debug, Clone)]
pub struct StreamRef {
    pub playlist: PlaylistId,
    pub title: String,
    pub locator: serde_json::Value,
    pub target: crate::userdata::PlayTarget,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, Serialize, TS)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
#[ts(export)]
pub enum PlayableRef {
    Channel(ChannelVariantId),
    Movie(MovieVariantId),
    Episode(EpisodeVariantId),
}

pub fn stream_ref(conn: &Connection, r: PlayableRef) -> AppResult<StreamRef> {
    use crate::ids::{ChannelId, EpisodeId};
    use crate::userdata::PlayTarget;
    let (sql, id) = match r {
        PlayableRef::Channel(v) => ("SELECT playlist_id, name, locator, channel_id FROM channel_variants WHERE id = ?1", v.0),
        PlayableRef::Movie(v) => ("SELECT playlist_id, title, locator, movie_id FROM movie_variants WHERE id = ?1", v.0),
        PlayableRef::Episode(v) => ("SELECT playlist_id, title, locator, episode_id FROM episode_variants WHERE id = ?1", v.0),
    };
    conn.query_row(sql, [id], |row| {
        let item: i64 = row.get(3)?;
        Ok(StreamRef {
            playlist: row.get(0)?,
            title: row.get(1)?,
            locator: serde_json::from_str(&row.get::<_, String>(2)?).unwrap_or(serde_json::Value::Null),
            target: match r {
                PlayableRef::Channel(_) => PlayTarget::Channel(ChannelId(item)),
                PlayableRef::Movie(_) => PlayTarget::Movie(MovieId(item)),
                PlayableRef::Episode(_) => PlayTarget::Episode(EpisodeId(item)),
            },
        })
    })
    .optional()?
    .ok_or_else(|| AppError::InvalidInput("that item is no longer in the catalog".into()))
}

/// First episode variant per episode of a series in a playlist (for playing an episode).
pub fn episode_variant(conn: &Connection, playlist: &PlaylistId, episode: crate::ids::EpisodeId) -> AppResult<Option<EpisodeVariantId>> {
    Ok(conn
        .query_row(
            &format!("SELECT id FROM episode_variants WHERE playlist_id = ?1 AND generation = {ACTIVE} AND episode_id = ?2 LIMIT 1"),
            rusqlite::params![playlist, episode],
            |r| r.get(0),
        )
        .optional()?)
}
