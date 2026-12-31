//! Favorites, watch progress and playback history.
//! All attach to normalized identities, so they survive playlist refreshes.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::ids::{ChannelId, EpisodeId, HistoryId, MovieId, SeriesId};

/// Watched this far (or further) counts as finished.
pub const COMPLETE_AT: f64 = 0.95;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
#[ts(export)]
pub enum FavoriteTarget {
    Channel(ChannelId),
    Movie(MovieId),
    Series(SeriesId),
}

impl FavoriteTarget {
    fn column(self) -> (&'static str, i64) {
        match self {
            Self::Channel(id) => ("channel_id", id.0),
            Self::Movie(id) => ("movie_id", id.0),
            Self::Series(id) => ("series_id", id.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
#[ts(export)]
pub enum ProgressTarget {
    Movie(MovieId),
    Episode(EpisodeId),
}

impl ProgressTarget {
    fn column(self) -> (&'static str, i64) {
        match self {
            Self::Movie(id) => ("movie_id", id.0),
            Self::Episode(id) => ("episode_id", id.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
#[ts(export)]
pub enum PlayTarget {
    Channel(ChannelId),
    Movie(MovieId),
    Episode(EpisodeId),
}

impl PlayTarget {
    fn column(self) -> (&'static str, i64) {
        match self {
            Self::Channel(id) => ("channel_id", id.0),
            Self::Movie(id) => ("movie_id", id.0),
            Self::Episode(id) => ("episode_id", id.0),
        }
    }
}

/* -------------------------------------------------------------- favorites */

/// Adds or removes a favorite. Returns whether it is now a favorite.
pub fn toggle_favorite(conn: &mut Connection, target: FavoriteTarget) -> AppResult<bool> {
    let (col, id) = target.column();
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let removed = tx.execute(&format!("DELETE FROM favorites WHERE {col} = ?1"), [id])?;
    if removed == 0 {
        tx.execute(&format!("INSERT INTO favorites ({col}) VALUES (?1)"), [id]).map_err(not_found)?;
    }
    tx.commit()?;
    Ok(removed == 0)
}

/// Excludes rows whose channel, movie, series or episode the parental lock
/// hides (`prefix` qualifies the columns; absent ones are NULL and pass).
fn hidden_targets_excluded(conn: &Connection, prefix: &str, episodes: bool) -> AppResult<String> {
    use crate::parental::{visible, visible_episode};
    let sql = visible(conn, "live", &format!("{prefix}channel_id"))? + &visible(conn, "movie", &format!("{prefix}movie_id"))?;
    Ok(if episodes {
        sql + &visible_episode(conn, &format!("{prefix}episode_id"))?
    } else {
        sql + &visible(conn, "series", &format!("{prefix}series_id"))?
    })
}

pub fn favorites(conn: &Connection) -> AppResult<Vec<FavoriteTarget>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT channel_id, movie_id, series_id FROM favorites WHERE 1{} ORDER BY created_at DESC, id DESC",
        hidden_targets_excluded(conn, "", false)?
    ))?;
    let rows = stmt.query_map([], |r| {
        Ok(match (r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?) {
            (Some(c), _, _) => FavoriteTarget::Channel(ChannelId(c)),
            (_, Some(m), _) => FavoriteTarget::Movie(MovieId(m)),
            (_, _, Some(s)) => FavoriteTarget::Series(SeriesId(s)),
            _ => unreachable!("CHECK constraint guarantees one target"),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Foreign-key failures on insert mean the item does not exist.
fn not_found(e: rusqlite::Error) -> AppError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_FOREIGNKEY => {
            AppError::InvalidInput("that item no longer exists".into())
        }
        _ => e.into(),
    }
}

/* --------------------------------------------------------------- progress */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Progress {
    pub target: ProgressTarget,
    #[ts(type = "number")]
    pub position_ms: i64,
    #[ts(type = "number | null")]
    pub duration_ms: Option<i64>,
    pub completed: bool,
    #[ts(type = "number")]
    pub updated_at: i64,
}

pub fn set_progress(conn: &Connection, target: ProgressTarget, position_ms: i64, duration_ms: Option<i64>) -> AppResult<Progress> {
    if position_ms < 0 || duration_ms.is_some_and(|d| d <= 0) {
        return Err(AppError::InvalidInput("invalid playback position".into()));
    }
    // Updates often carry only a position; judge completion against the known duration.
    let known = match duration_ms {
        Some(d) => Some(d),
        None => progress(conn, target)?.and_then(|p| p.duration_ms),
    };
    let completed = known.is_some_and(|d| position_ms as f64 >= d as f64 * COMPLETE_AT);
    let (col, id) = target.column();
    conn.execute(
        &format!(
            "INSERT INTO watch_progress ({col}, position_ms, duration_ms, completed) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT ({col}) WHERE {col} IS NOT NULL DO UPDATE SET
                position_ms = excluded.position_ms, duration_ms = coalesce(excluded.duration_ms, watch_progress.duration_ms),
                completed = excluded.completed, updated_at = unixepoch()"
        ),
        params![id, position_ms, duration_ms, completed],
    )
    .map_err(not_found)?;
    progress(conn, target)?.ok_or_else(|| AppError::Internal("progress row missing after write".into()))
}

pub fn progress(conn: &Connection, target: ProgressTarget) -> AppResult<Option<Progress>> {
    let (col, id) = target.column();
    Ok(conn
        .query_row(
            &format!("SELECT position_ms, duration_ms, completed, updated_at FROM watch_progress WHERE {col} = ?1"),
            [id],
            |r| Ok(Progress { target, position_ms: r.get(0)?, duration_ms: r.get(1)?, completed: r.get(2)?, updated_at: r.get(3)? }),
        )
        .optional()?)
}

/// Started but unfinished items, most recent first.
pub fn continue_watching(conn: &Connection, limit: u32) -> AppResult<Vec<Progress>> {
    let mut stmt = conn.prepare_cached(
        "SELECT movie_id, episode_id, position_ms, duration_ms, completed, updated_at FROM watch_progress
         WHERE completed = 0 AND position_ms > 0 ORDER BY updated_at DESC, id DESC LIMIT ?1",
    )?;
    let rows = stmt.query_map([limit.clamp(1, 100)], |r| {
        let target = match (r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?) {
            (Some(m), _) => ProgressTarget::Movie(MovieId(m)),
            (_, Some(e)) => ProgressTarget::Episode(EpisodeId(e)),
            _ => unreachable!("CHECK constraint guarantees one target"),
        };
        Ok(Progress { target, position_ms: r.get(2)?, duration_ms: r.get(3)?, completed: r.get(4)?, updated_at: r.get(5)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/* ---------------------------------------------------------------- history */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HistoryEntry {
    pub id: HistoryId,
    pub target: PlayTarget,
    #[ts(type = "number")]
    pub started_at: i64,
    #[ts(type = "number | null")]
    pub ended_at: Option<i64>,
    #[ts(type = "number | null")]
    pub position_ms: Option<i64>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct HistoryPage {
    pub items: Vec<HistoryEntry>,
    pub next_cursor: Option<String>,
}

pub fn record_start(conn: &Connection, target: PlayTarget, started_at: i64) -> AppResult<HistoryId> {
    let (col, id) = target.column();
    conn.execute(&format!("INSERT INTO playback_history ({col}, started_at) VALUES (?1, ?2)"), params![id, started_at])
        .map_err(not_found)?;
    Ok(HistoryId(conn.last_insert_rowid()))
}

/// As [`record_start`], noting the version that plays (see `library::last_version`).
pub fn record_play(conn: &Connection, target: PlayTarget, version: crate::catalog::query::PlayableRef, started_at: i64) -> AppResult<HistoryId> {
    use crate::catalog::query::PlayableRef;
    let entry = record_start(conn, target, started_at)?;
    let (from, id) = match version {
        PlayableRef::Movie(v) => ("v.language, v.quality FROM movie_variants v", v.0),
        PlayableRef::Episode(v) => (
            "lower(coalesce(v.language, ss.language)), v.quality FROM episode_variants v
             LEFT JOIN series_sources ss ON ss.playlist_id = v.playlist_id AND ss.generation = v.generation AND ss.source_id = v.listing",
            v.0,
        ),
        PlayableRef::Channel(_) => return Ok(entry),
    };
    conn.execute(
        &format!("UPDATE playback_history SET (variant_id, language, quality) = (SELECT v.id, {from} WHERE v.id = ?2) WHERE id = ?1"),
        params![entry, id],
    )?;
    Ok(entry)
}

pub fn record_end(conn: &Connection, entry: HistoryId, ended_at: i64, position_ms: Option<i64>) -> AppResult<()> {
    let changed = conn.execute(
        "UPDATE playback_history SET ended_at = max(?2, started_at), position_ms = ?3 WHERE id = ?1",
        params![entry, ended_at, position_ms],
    )?;
    if changed == 0 {
        return Err(AppError::InvalidInput("unknown history entry".into()));
    }
    Ok(())
}

/// Newest first, keyset-paginated on (started_at, id).
pub fn history(conn: &Connection, cursor: Option<&str>, limit: u32) -> AppResult<HistoryPage> {
    let limit = limit.clamp(1, 500);
    let (before_t, before_id) = match cursor {
        Some(c) => {
            let bad = || AppError::InvalidInput("invalid history cursor".into());
            let (t, i) = c.split_once('.').ok_or_else(bad)?;
            (t.parse::<i64>().map_err(|_| bad())?, i.parse::<i64>().map_err(|_| bad())?)
        }
        None => (i64::MAX, i64::MAX),
    };
    let mut stmt = conn.prepare_cached(
        "SELECT id, channel_id, movie_id, episode_id, started_at, ended_at, position_ms FROM playback_history
         WHERE (started_at, id) < (?1, ?2) ORDER BY started_at DESC, id DESC LIMIT ?3",
    )?;
    let mut items: Vec<HistoryEntry> = stmt
        .query_map(params![before_t, before_id, i64::from(limit) + 1], |r| {
            let target = match (r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Option<i64>>(3)?) {
                (Some(c), _, _) => PlayTarget::Channel(ChannelId(c)),
                (_, Some(m), _) => PlayTarget::Movie(MovieId(m)),
                (_, _, Some(e)) => PlayTarget::Episode(EpisodeId(e)),
                _ => unreachable!("CHECK constraint guarantees one target"),
            };
            Ok(HistoryEntry { id: r.get(0)?, target, started_at: r.get(4)?, ended_at: r.get(5)?, position_ms: r.get(6)? })
        })?
        .collect::<Result<_, _>>()?;
    let more = items.len() > limit as usize;
    items.truncate(limit as usize);
    let next_cursor = if more { items.last().map(|e| format!("{}.{}", e.started_at, e.id.0)) } else { None };
    Ok(HistoryPage { items, next_cursor })
}

pub fn clear_history(conn: &Connection) -> AppResult<u32> {
    Ok(conn.execute("DELETE FROM playback_history", [])? as u32)
}

/// What a history list shows: kinds of item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum HistoryKind {
    Channel,
    Movie,
    Episode,
}

impl HistoryKind {
    fn column(self) -> &'static str {
        match self {
            Self::Channel => "channel_id",
            Self::Movie => "movie_id",
            Self::Episode => "episode_id",
        }
    }
}

/// One watched item, at its latest play.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WatchedItem {
    pub target: PlayTarget,
    /// Channel name, movie title, or the series title for an episode.
    pub title: String,
    /// "S2 · E5 · Episode title" for an episode.
    pub subtitle: Option<String>,
    pub image: Option<String>,
    pub series_id: Option<SeriesId>,
    #[ts(type = "number")]
    pub last_played_at: i64,
    pub plays: u32,
    #[ts(type = "number | null")]
    pub position_ms: Option<i64>,
    #[ts(type = "number | null")]
    pub duration_ms: Option<i64>,
    pub completed: bool,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct WatchedPage {
    pub items: Vec<WatchedItem>,
    /// Offset of the next page, when there is one.
    pub next: Option<u32>,
}

type WatchedRow = (Option<i64>, Option<i64>, Option<i64>, i64, u32);

/// Watched items, most recently played first: each item once, at its latest play.
pub fn watched(conn: &Connection, kind: Option<HistoryKind>, offset: u32, limit: u32) -> AppResult<WatchedPage> {
    let limit = limit.clamp(1, 200);
    let filter = kind.map_or("1".to_owned(), |k| format!("{} IS NOT NULL", k.column()));
    let unlocked = hidden_targets_excluded(conn, "", true)?;
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT channel_id, movie_id, episode_id, max(started_at) AS at, count(*) FROM playback_history
         WHERE {filter}{unlocked} GROUP BY channel_id, movie_id, episode_id ORDER BY at DESC, max(id) DESC LIMIT ?1 OFFSET ?2"
    ))?;
    let rows: Vec<WatchedRow> = stmt
        .query_map(params![i64::from(limit) + 1, offset], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?
        .collect::<Result<_, _>>()?;
    let more = rows.len() > limit as usize;
    let mut items = Vec::with_capacity(rows.len().min(limit as usize));
    for (channel, movie, episode, at, plays) in rows.into_iter().take(limit as usize) {
        let item = match (channel, movie, episode) {
            (Some(c), _, _) => conn
                .query_row("SELECT name, logo FROM channels WHERE id = ?1", [c], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)))
                .optional()?
                .map(|(title, image)| (PlayTarget::Channel(ChannelId(c)), title, None, image, None)),
            (_, Some(m), _) => conn
                .query_row(
                    "SELECT coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.movie_id = t.id AND o.field = 'title'), t.title), t.poster
                     FROM movies t WHERE t.id = ?1",
                    [m],
                    |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
                )
                .optional()?
                .map(|(title, image)| (PlayTarget::Movie(MovieId(m)), title, None, image, None)),
            (_, _, Some(e)) => conn
                .query_row(
                    "SELECT x.id, coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.series_id = x.id AND o.field = 'title'), x.title),
                            s.number, ep.number, ep.title, coalesce(ep.still, x.backdrop, x.poster)
                     FROM episodes ep JOIN seasons s ON s.id = ep.season_id JOIN series x ON x.id = s.series_id WHERE ep.id = ?1",
                    [e],
                    |r| {
                        Ok((
                            r.get::<_, i64>(0)?,
                            r.get::<_, String>(1)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, String>(4)?,
                            r.get::<_, Option<String>>(5)?,
                        ))
                    },
                )
                .optional()?
                .map(|(series, title, season, number, name, image)| {
                    (PlayTarget::Episode(EpisodeId(e)), title, Some(format!("S{season} · E{number} · {name}")), image, Some(SeriesId(series)))
                }),
            _ => None,
        };
        let Some((target, title, subtitle, image, series_id)) = item else { continue };
        let progress = match target {
            PlayTarget::Movie(id) => progress(conn, ProgressTarget::Movie(id))?,
            PlayTarget::Episode(id) => progress(conn, ProgressTarget::Episode(id))?,
            PlayTarget::Channel(_) => None,
        };
        items.push(WatchedItem {
            target,
            title,
            subtitle,
            image,
            series_id,
            last_played_at: at,
            plays,
            position_ms: progress.as_ref().map(|p| p.position_ms),
            duration_ms: progress.as_ref().and_then(|p| p.duration_ms),
            completed: progress.is_some_and(|p| p.completed),
        });
    }
    Ok(WatchedPage { items, next: more.then_some(offset + limit) })
}

/// Removes every play of one item from the history (its resume point stays).
pub fn forget_played(conn: &Connection, target: PlayTarget) -> AppResult<u32> {
    let (col, id) = target.column();
    Ok(conn.execute(&format!("DELETE FROM playback_history WHERE {col} = ?1"), [id])? as u32)
}

/// Clears the history of one kind of item, or all of it.
pub fn clear_history_of(conn: &Connection, kind: Option<HistoryKind>) -> AppResult<u32> {
    Ok(match kind {
        Some(k) => conn.execute(&format!("DELETE FROM playback_history WHERE {} IS NOT NULL", k.column()), [])?,
        None => conn.execute("DELETE FROM playback_history", [])?,
    } as u32)
}

/// Marks a movie or episode watched (finished) or unwatched (no resume point).
pub fn mark_watched(conn: &Connection, target: ProgressTarget, watched: bool) -> AppResult<()> {
    let (col, id) = target.column();
    if watched {
        let duration = progress(conn, target)?.and_then(|p| p.duration_ms);
        conn.execute(
            &format!(
                "INSERT INTO watch_progress ({col}, position_ms, duration_ms, completed) VALUES (?1, coalesce(?2, 0), ?2, 1)
                 ON CONFLICT ({col}) WHERE {col} IS NOT NULL DO UPDATE SET
                    position_ms = coalesce(watch_progress.duration_ms, watch_progress.position_ms), completed = 1, updated_at = unixepoch()"
            ),
            params![id, duration],
        )
        .map_err(not_found)?;
    } else {
        conn.execute(&format!("DELETE FROM watch_progress WHERE {col} = ?1"), [id])?;
    }
    Ok(())
}

/// Clears every resume point and watched mark.
pub fn clear_progress(conn: &Connection) -> AppResult<u32> {
    Ok(conn.execute("DELETE FROM watch_progress", [])? as u32)
}

/* ---------------------------------------------------------- favorite folders */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct FavoriteFolder {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub count: u32,
}

fn folder_name(name: &str) -> AppResult<String> {
    let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
    if name.is_empty() || name.chars().count() > 60 {
        return Err(AppError::InvalidInput("a folder name needs 1 to 60 characters".into()));
    }
    Ok(name)
}

fn name_taken(e: rusqlite::Error) -> AppError {
    match &e {
        rusqlite::Error::SqliteFailure(f, _) if f.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE => {
            AppError::InvalidInput("a folder with that name already exists".into())
        }
        _ => e.into(),
    }
}

/// Folders in the user's order.
pub fn folders(conn: &Connection) -> AppResult<Vec<FavoriteFolder>> {
    let mut stmt = conn.prepare_cached(
        "SELECT f.id, f.name, (SELECT count(*) FROM favorite_folder_items i WHERE i.folder_id = f.id)
         FROM favorite_folders f ORDER BY f.position, f.id",
    )?;
    let rows = stmt.query_map([], |r| Ok(FavoriteFolder { id: r.get(0)?, name: r.get(1)?, count: r.get(2)? }))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn create_folder(conn: &Connection, name: &str) -> AppResult<FavoriteFolder> {
    let name = folder_name(name)?;
    conn.execute(
        "INSERT INTO favorite_folders (name, position) VALUES (?1, (SELECT coalesce(max(position), -1) + 1 FROM favorite_folders))",
        [&name],
    )
    .map_err(name_taken)?;
    Ok(FavoriteFolder { id: conn.last_insert_rowid(), name, count: 0 })
}

pub fn rename_folder(conn: &Connection, id: i64, name: &str) -> AppResult<()> {
    let name = folder_name(name)?;
    if conn.execute("UPDATE favorite_folders SET name = ?2 WHERE id = ?1", params![id, name]).map_err(name_taken)? == 0 {
        return Err(AppError::InvalidInput("that folder no longer exists".into()));
    }
    Ok(())
}

/// Deletes a folder; its favourites stay favourites.
pub fn delete_folder(conn: &Connection, id: i64) -> AppResult<()> {
    conn.execute("DELETE FROM favorite_folders WHERE id = ?1", [id])?;
    Ok(())
}

/// Puts folders in this order (ids not listed keep their place after them).
pub fn reorder_folders(conn: &mut Connection, ids: &[i64]) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    {
        let mut stmt = tx.prepare_cached("UPDATE favorite_folders SET position = ?2 WHERE id = ?1")?;
        for (i, id) in ids.iter().enumerate() {
            stmt.execute(params![id, i as i64])?;
        }
        let n = ids.len() as i64;
        let list = ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",");
        tx.execute(
            &format!("UPDATE favorite_folders SET position = position + ?1 WHERE id NOT IN ({})", if list.is_empty() { "NULL".into() } else { list }),
            [n],
        )?;
    }
    tx.commit()?;
    Ok(())
}

fn favorite_id(conn: &Connection, target: FavoriteTarget) -> AppResult<Option<i64>> {
    let (col, id) = target.column();
    Ok(conn.query_row(&format!("SELECT id FROM favorites WHERE {col} = ?1"), [id], |r| r.get(0)).optional()?)
}

/// Adds an item to a folder (making it a favourite if needed) or takes it out.
pub fn set_in_folder(conn: &mut Connection, folder: i64, target: FavoriteTarget, member: bool) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let exists: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM favorite_folders WHERE id = ?1)", [folder], |r| r.get(0))?;
    if !exists {
        return Err(AppError::InvalidInput("that folder no longer exists".into()));
    }
    let fav = match favorite_id(&tx, target)? {
        Some(id) => id,
        None if member => {
            let (col, id) = target.column();
            tx.execute(&format!("INSERT INTO favorites ({col}) VALUES (?1)"), [id]).map_err(not_found)?;
            tx.last_insert_rowid()
        }
        None => return Ok(()),
    };
    if member {
        tx.execute(
            "INSERT OR IGNORE INTO favorite_folder_items (folder_id, favorite_id, position)
             VALUES (?1, ?2, (SELECT coalesce(max(position), -1) + 1 FROM favorite_folder_items WHERE folder_id = ?1))",
            params![folder, fav],
        )?;
    } else {
        tx.execute("DELETE FROM favorite_folder_items WHERE folder_id = ?1 AND favorite_id = ?2", params![folder, fav])?;
    }
    tx.commit()?;
    Ok(())
}

/// A folder's items, in the order they were added.
pub fn folder_items(conn: &Connection, folder: i64) -> AppResult<Vec<FavoriteTarget>> {
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT f.channel_id, f.movie_id, f.series_id FROM favorite_folder_items i JOIN favorites f ON f.id = i.favorite_id
         WHERE i.folder_id = ?1{} ORDER BY i.position, i.added_at",
        hidden_targets_excluded(conn, "f.", false)?
    ))?;
    let rows = stmt.query_map([folder], |r| {
        Ok(match (r.get::<_, Option<i64>>(0)?, r.get::<_, Option<i64>>(1)?, r.get::<_, Option<i64>>(2)?) {
            (Some(c), _, _) => FavoriteTarget::Channel(ChannelId(c)),
            (_, Some(m), _) => FavoriteTarget::Movie(MovieId(m)),
            (_, _, Some(s)) => FavoriteTarget::Series(SeriesId(s)),
            _ => unreachable!("CHECK constraint guarantees one target"),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// The folders an item is in.
pub fn folders_of(conn: &Connection, target: FavoriteTarget) -> AppResult<Vec<i64>> {
    let Some(fav) = favorite_id(conn, target)? else { return Ok(Vec::new()) };
    let mut stmt = conn.prepare_cached("SELECT folder_id FROM favorite_folder_items WHERE favorite_id = ?1")?;
    let rows = stmt.query_map([fav], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}
