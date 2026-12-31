//! Movies and Series pages: details exactly as the sources publish them, every
//! provider version, resume points, the next episode and "continue watching".
//!
//! Nothing here is inferred: a field a source did not give stays empty, and
//! media attributes (quality, language, format) are what the source states in
//! its listing, labelled as such by the interface.

use rusqlite::{params_from_iter, types::Value as Sql, Connection, OptionalExtension};
use serde::Serialize;
use ts_rs::TS;

use super::library::{self, ItemKind, ItemRef, Scope, VariantView};
use super::query::MovieDetail;
use super::SeriesDetail;
use crate::error::AppResult;
use crate::ids::{EpisodeId, MovieId, SeriesId};

/// Positions closer than this to the start are not worth resuming.
const RESUME_MIN_MS: i64 = 15_000;
/// Nor are positions this close to the end (credits).
const RESUME_TAIL_MS: i64 = 20_000;

/// Splits a source's free-text list ("Drama, Crime / Thriller") into names,
/// keeping the source's order and dropping repeats.
pub fn split_list(s: Option<&str>, max: usize) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for part in s.unwrap_or_default().split([',', '/', '|', ';']) {
        let name = part.trim();
        if name.is_empty() || out.iter().any(|o| o.eq_ignore_ascii_case(name)) {
            continue;
        }
        out.push(name.to_owned());
        if out.len() == max {
            break;
        }
    }
    out
}

fn distinct(values: impl Iterator<Item = Option<String>>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for v in values.flatten() {
        if !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

/// Where playback stopped last time.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Resume {
    #[ts(type = "number")]
    pub position_ms: i64,
    #[ts(type = "number | null")]
    pub duration_ms: Option<i64>,
}

/// A resume point worth offering: started, not finished, not in the credits.
fn resumable(position_ms: i64, duration_ms: Option<i64>, completed: bool) -> Option<Resume> {
    let in_tail = duration_ms.is_some_and(|d| position_ms > d - RESUME_TAIL_MS);
    (!completed && position_ms >= RESUME_MIN_MS && !in_tail).then_some(Resume { position_ms, duration_ms })
}

fn progress_row(conn: &Connection, column: &str, id: i64) -> AppResult<Option<(i64, Option<i64>, bool)>> {
    Ok(conn
        .query_row(&format!("SELECT position_ms, duration_ms, completed FROM watch_progress WHERE {column} = ?1"), [id], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })
        .optional()?)
}

/// Seconds to start `item` at: its resume point, if there is one worth using.
pub fn resume_start(conn: &Connection, item: ItemRef) -> AppResult<Option<f64>> {
    let column = match item.kind {
        ItemKind::Movie => "movie_id",
        ItemKind::Episode => "episode_id",
        ItemKind::Channel => return Ok(None),
    };
    Ok(progress_row(conn, column, item.id)?.and_then(|(p, d, c)| resumable(p, d, c)).map(|r| r.position_ms as f64 / 1000.0))
}

/* ------------------------------------------------------------------ movies */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MoviePage {
    #[serde(flatten)]
    pub detail: MovieDetail,
    pub backdrop: Option<String>,
    pub genres: Vec<String>,
    pub cast: Vec<String>,
    pub director: Option<String>,
    /// Languages the versions are listed in (as the sources name them).
    pub languages: Vec<String>,
    /// The source the details and rating come from (the version that plays first).
    pub source: Option<String>,
    /// Every provider version, best first.
    pub versions: Vec<VariantView>,
    /// The version it was left unfinished in, which "resume" goes on with.
    #[ts(type = "number | null")]
    pub last_version: Option<i64>,
    pub resume: Option<Resume>,
    pub completed: bool,
    /// Identification: verified external records and what they add, with sources.
    pub metadata: crate::metadata::MetadataView,
}

pub fn movie_page(conn: &Connection, id: MovieId) -> AppResult<MoviePage> {
    let detail = library::movie_detail(conn, id)?;
    let versions = library::variants(conn, ItemRef { kind: ItemKind::Movie, id: id.0 })?;
    let (backdrop, genres, cast, director): (Option<String>, Option<String>, Option<String>, Option<String>) = conn.query_row(
        "SELECT coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = m.id AND o.field = 'backdrop'), m.backdrop),
                m.genres, m.cast_names, m.director
         FROM movies m WHERE m.id = ?1",
        [id.0],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    let progress = progress_row(conn, "movie_id", id.0)?;
    Ok(MoviePage {
        backdrop,
        genres: split_list(genres.as_deref(), 6),
        cast: split_list(cast.as_deref(), 12),
        director: director.filter(|d| !d.trim().is_empty()),
        languages: distinct(versions.iter().map(|v| v.language.clone())),
        source: versions.first().map(|v| v.source.clone()),
        last_version: library::last_version(conn, ItemRef { kind: ItemKind::Movie, id: id.0 }, &versions)?.map(|v| v.id),
        resume: progress.and_then(|(p, d, c)| resumable(p, d, c)),
        completed: progress.is_some_and(|(_, _, c)| c),
        metadata: crate::metadata::item_view(conn, crate::metadata::MetaTarget::Movie(id))?,
        versions,
        detail,
    })
}

/* ------------------------------------------------------------------ series */

/// Why an episode is the one to play next.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum UpNextReason {
    /// Nothing watched yet: the first episode.
    Start,
    /// Started and not finished.
    Resume,
    /// The one after the last finished episode.
    Next,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UpNext {
    pub episode_id: EpisodeId,
    pub series_id: SeriesId,
    pub series_title: String,
    pub season: i32,
    pub number: i32,
    pub title: String,
    pub still: Option<String>,
    pub reason: UpNextReason,
    pub resume: Option<Resume>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SeriesPage {
    #[serde(flatten)]
    pub detail: SeriesDetail,
    pub backdrop: Option<String>,
    pub genres: Vec<String>,
    pub cast: Vec<String>,
    pub director: Option<String>,
    pub languages: Vec<String>,
    /// Sources listing the series, best first (their names).
    pub sources: Vec<String>,
    /// The episode the main button plays; none once everything is watched.
    pub up_next: Option<UpNext>,
    pub metadata: crate::metadata::MetadataView,
}

pub fn series_page(conn: &Connection, id: SeriesId) -> AppResult<SeriesPage> {
    let detail = super::query::series_detail(conn, id)?;
    let sources = library::series_sources(conn, id)?;
    let (backdrop, genres, cast, director): (Option<String>, Option<String>, Option<String>, Option<String>) = conn.query_row(
        "SELECT coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.series_id = s.id AND o.field = 'backdrop'), s.backdrop),
                s.genres, s.cast_names, s.director
         FROM series s WHERE s.id = ?1",
        [id.0],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )?;
    Ok(SeriesPage {
        backdrop,
        genres: split_list(genres.as_deref(), 6),
        cast: split_list(cast.as_deref(), 12),
        director: director.filter(|d| !d.trim().is_empty()),
        languages: distinct(sources.iter().map(|v| v.language.clone())),
        sources: distinct(sources.iter().map(|v| Some(v.source.clone()))),
        up_next: series_up_next(conn, id)?,
        metadata: crate::metadata::item_view(conn, crate::metadata::MetaTarget::Series(id))?,
        detail,
    })
}

/// One playable episode in viewing order.
struct Ordered {
    id: i64,
    season: i32,
    number: i32,
    title: String,
    still: Option<String>,
}

/// The series' episodes some enabled source offers, in viewing order:
/// seasons ascending with specials (season 0) last, episodes ascending.
fn playable_episodes(conn: &Connection, series: SeriesId) -> AppResult<Vec<Ordered>> {
    let scope = Scope::enabled(conn)?;
    let mut params = vec![Sql::Integer(series.0)];
    let offered = scope.filter("v", &mut params);
    let sql = format!(
        "SELECT e.id, s.number, e.number, e.title, e.still FROM episodes e JOIN seasons s ON s.id = e.season_id
         WHERE s.series_id = ?1 AND EXISTS (SELECT 1 FROM episode_variants v WHERE v.episode_id = e.id AND {offered})
         ORDER BY s.number = 0, s.number, e.number, e.id"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        Ok(Ordered { id: r.get(0)?, season: r.get(1)?, number: r.get(2)?, title: r.get(3)?, still: r.get(4)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn series_title(conn: &Connection, series: SeriesId) -> AppResult<String> {
    Ok(conn.query_row(
        "SELECT coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.series_id = s.id AND o.field = 'title'), s.title)
         FROM series s WHERE s.id = ?1",
        [series.0],
        |r| r.get(0),
    )?)
}

fn up_next(conn: &Connection, series: SeriesId, title: &str, e: &Ordered, reason: UpNextReason) -> AppResult<UpNext> {
    let resume = progress_row(conn, "episode_id", e.id)?.and_then(|(p, d, c)| resumable(p, d, c));
    Ok(UpNext {
        episode_id: EpisodeId(e.id),
        series_id: series,
        series_title: title.to_owned(),
        season: e.season,
        number: e.number,
        title: crate::metadata::title::episode_name(&e.title).unwrap_or_else(|| format!("Episode {}", e.number)),
        still: e.still.clone(),
        reason,
        resume,
    })
}

/// The episode that follows `episode` in viewing order, if any source offers one.
pub fn next_episode(conn: &Connection, episode: EpisodeId) -> AppResult<Option<UpNext>> {
    let series: Option<i64> = conn
        .query_row("SELECT s.series_id FROM episodes e JOIN seasons s ON s.id = e.season_id WHERE e.id = ?1", [episode.0], |r| r.get(0))
        .optional()?;
    let Some(series) = series.map(SeriesId) else { return Ok(None) };
    let list = playable_episodes(conn, series)?;
    let Some(at) = list.iter().position(|e| e.id == episode.0) else { return Ok(None) };
    let Some(next) = list.get(at + 1) else { return Ok(None) };
    let title = series_title(conn, series)?;
    up_next(conn, series, &title, next, UpNextReason::Next).map(Some)
}

/// What "continue" plays for a series: the episode last left unfinished, else
/// the one after the last finished, else the first. None when all is watched.
pub fn series_up_next(conn: &Connection, series: SeriesId) -> AppResult<Option<UpNext>> {
    let list = playable_episodes(conn, series)?;
    let Some(first) = list.first() else { return Ok(None) };
    let title = series_title(conn, series)?;
    let last: Option<(i64, bool)> = conn
        .query_row(
            "SELECT p.episode_id, p.completed FROM watch_progress p
             JOIN episodes e ON e.id = p.episode_id JOIN seasons s ON s.id = e.season_id
             WHERE s.series_id = ?1 AND (p.position_ms > 0 OR p.completed)
             ORDER BY p.updated_at DESC, p.id DESC LIMIT 1",
            [series.0],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((episode, completed)) = last else { return up_next(conn, series, &title, first, UpNextReason::Start).map(Some) };
    let Some(at) = list.iter().position(|e| e.id == episode) else {
        return up_next(conn, series, &title, first, UpNextReason::Start).map(Some);
    };
    if !completed {
        let e = &list[at];
        let reason = if resumable_row(conn, e.id)? { UpNextReason::Resume } else { UpNextReason::Next };
        return up_next(conn, series, &title, e, reason).map(Some);
    }
    match list.get(at + 1) {
        Some(e) => up_next(conn, series, &title, e, UpNextReason::Next).map(Some),
        None => Ok(None),
    }
}

fn resumable_row(conn: &Connection, episode: i64) -> AppResult<bool> {
    Ok(progress_row(conn, "episode_id", episode)?.and_then(|(p, d, c)| resumable(p, d, c)).is_some())
}

/* -------------------------------------------------------- continue watching */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ContinueItem {
    /// `movie` or `episode`.
    pub kind: ItemKind,
    /// Movie or episode id.
    #[ts(type = "number")]
    pub id: i64,
    pub series_id: Option<SeriesId>,
    /// Movie title, or the series title for an episode.
    pub title: String,
    /// "S2 · E5 · Episode title" for an episode.
    pub subtitle: Option<String>,
    pub poster: Option<String>,
    pub backdrop: Option<String>,
    pub still: Option<String>,
    #[ts(type = "number")]
    pub position_ms: i64,
    #[ts(type = "number | null")]
    pub duration_ms: Option<i64>,
    /// 0–1, when the duration is known.
    pub progress: Option<f64>,
}

/// Unfinished movies and episodes still offered by an enabled source, most
/// recent first. `kind` limits the list to movies or episodes.
pub fn continue_watching(conn: &Connection, kind: Option<ItemKind>, limit: u32) -> AppResult<Vec<ContinueItem>> {
    let scope = Scope::load(conn, None)?;
    let limit = limit.clamp(1, 50) as usize;
    let kind_filter = match kind {
        Some(ItemKind::Movie) => "movie_id IS NOT NULL",
        Some(ItemKind::Episode) => "episode_id IS NOT NULL",
        Some(ItemKind::Channel) => return Ok(Vec::new()),
        None => "1",
    };
    let mut stmt = conn.prepare(&format!(
        "SELECT movie_id, episode_id, position_ms, duration_ms, completed FROM watch_progress
         WHERE {kind_filter} AND completed = 0 AND position_ms >= ?1 ORDER BY updated_at DESC, id DESC LIMIT 200"
    ))?;
    type Row = (Option<i64>, Option<i64>, i64, Option<i64>, bool);
    let rows: Vec<Row> =
        stmt.query_map([RESUME_MIN_MS], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<Result<_, _>>()?;
    let offered = |table: &str, column: &str, id: i64| -> AppResult<bool> {
        let mut params = vec![Sql::Integer(id)];
        let f = scope.filter("v", &mut params);
        Ok(conn.query_row(&format!("SELECT EXISTS (SELECT 1 FROM {table} v WHERE v.{column} = ?1 AND {f})"), params_from_iter(params), |r| r.get(0))?)
    };
    let mut out = Vec::new();
    for (movie, episode, position_ms, duration_ms, completed) in rows {
        if out.len() == limit {
            break;
        }
        let Some(resume) = resumable(position_ms, duration_ms, completed) else { continue };
        let progress = resume.duration_ms.filter(|d| *d > 0).map(|d| (position_ms as f64 / d as f64).clamp(0.0, 1.0));
        if let Some(id) = movie {
            if !offered("movie_variants", "movie_id", id)? {
                continue;
            }
            let (title, poster, backdrop): (String, Option<String>, Option<String>) = conn.query_row(
                "SELECT coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = m.id AND o.field = 'title'), m.title),
                        coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = m.id AND o.field = 'poster'), m.poster),
                        m.backdrop
                 FROM movies m WHERE m.id = ?1",
                [id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )?;
            out.push(ContinueItem {
                kind: ItemKind::Movie,
                id,
                series_id: None,
                title,
                subtitle: None,
                poster,
                backdrop,
                still: None,
                position_ms,
                duration_ms,
                progress,
            });
        } else if let Some(id) = episode {
            if !offered("episode_variants", "episode_id", id)? {
                continue;
            }
            let (series, season, number, ep_title, still, poster, backdrop): (i64, i32, i32, String, Option<String>, Option<String>, Option<String>) =
                conn.query_row(
                    "SELECT s.series_id, s.number, e.number, e.title, e.still, x.poster, x.backdrop
                     FROM episodes e JOIN seasons s ON s.id = e.season_id JOIN series x ON x.id = s.series_id WHERE e.id = ?1",
                    [id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
                )?;
            let series = SeriesId(series);
            out.push(ContinueItem {
                kind: ItemKind::Episode,
                id,
                series_id: Some(series),
                title: series_title(conn, series)?,
                subtitle: Some(match crate::metadata::title::episode_name(&ep_title) {
                    Some(name) => format!("S{season} · E{number} · {name}"),
                    None => format!("S{season} · E{number}"),
                }),
                poster,
                backdrop,
                still,
                position_ms,
                duration_ms,
                progress,
            });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_provider_lists() {
        assert_eq!(split_list(Some("Drama, Crime / Thriller|drama"), 6), vec!["Drama", "Crime", "Thriller"]);
        assert_eq!(split_list(Some(" , "), 6), Vec::<String>::new());
        assert_eq!(split_list(None, 6), Vec::<String>::new());
        assert_eq!(split_list(Some("A, B, C"), 2), vec!["A", "B"]);
    }

    #[test]
    fn resume_points() {
        assert_eq!(resumable(5_000, Some(3_600_000), false), None, "too close to the start");
        assert_eq!(resumable(3_590_000, Some(3_600_000), false), None, "in the credits");
        assert_eq!(resumable(600_000, Some(3_600_000), true), None, "finished");
        assert_eq!(resumable(600_000, None, false), Some(Resume { position_ms: 600_000, duration_ms: None }));
    }
}
