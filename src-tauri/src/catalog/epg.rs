//! Guide programme storage.

use rusqlite::{params, Connection};
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::ids::{PlaylistId, ProgramId};

#[derive(Debug, Clone)]
pub struct ProgramIn {
    pub epg_channel: String,
    pub start_ms: i64,
    pub end_ms: i64,
    pub title: String,
    pub description: Option<String>,
    pub category: Option<String>,
    pub episode_num: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramRow {
    pub id: ProgramId,
    #[ts(type = "number")]
    pub start_ms: i64,
    #[ts(type = "number")]
    pub end_ms: i64,
    pub title: String,
    pub description: Option<String>,
    pub category: Option<String>,
}

/// Replaces a playlist's guide data for the time range covered by `programs`.
/// Returns the number of programmes stored. Invalid entries are skipped.
pub fn store_programs(
    conn: &mut Connection,
    playlist: Option<&PlaylistId>,
    programs: &[ProgramIn],
    cancel: Option<&CancellationToken>,
) -> AppResult<u32> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut stored = 0;
    {
        let mut stmt = tx.prepare_cached(
            "INSERT INTO epg_programs (epg_channel, playlist_id, start_ms, end_ms, title, description, category, episode_num, icon)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
             ON CONFLICT (epg_channel, playlist_id, start_ms) DO UPDATE SET
                end_ms = excluded.end_ms, title = excluded.title, description = excluded.description,
                category = excluded.category, episode_num = excluded.episode_num, icon = excluded.icon",
        )?;
        for (i, p) in programs.iter().enumerate() {
            if i % 1000 == 0 && cancel.is_some_and(CancellationToken::is_cancelled) {
                return Err(AppError::Cancelled);
            }
            if p.end_ms <= p.start_ms || p.title.trim().is_empty() || p.epg_channel.trim().is_empty() {
                continue;
            }
            stored += stmt.execute(params![
                p.epg_channel.trim(),
                playlist,
                p.start_ms,
                p.end_ms,
                p.title.trim(),
                p.description,
                p.category,
                p.episode_num,
                p.icon
            ])? as u32;
        }
    }
    tx.commit()?;
    Ok(stored)
}

/// Programmes overlapping [from, to) for one guide channel, in time order.
pub fn programs_between(conn: &Connection, epg_channel: &str, from_ms: i64, to_ms: i64) -> AppResult<Vec<ProgramRow>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, start_ms, end_ms, title, description, category FROM epg_programs
         WHERE epg_channel = ?1 AND start_ms < ?3 AND end_ms > ?2
         GROUP BY start_ms ORDER BY start_ms LIMIT 500",
    )?;
    let rows = stmt.query_map(params![epg_channel, from_ms, to_ms], |r| {
        Ok(ProgramRow {
            id: r.get(0)?,
            start_ms: r.get(1)?,
            end_ms: r.get(2)?,
            title: r.get(3)?,
            description: r.get(4)?,
            category: r.get(5)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Drops programmes that ended before `cutoff_ms`. Returns rows removed.
pub fn prune_before(conn: &Connection, cutoff_ms: i64) -> AppResult<u32> {
    Ok(conn.execute("DELETE FROM epg_programs WHERE end_ms < ?1 AND id NOT IN (SELECT program_id FROM recordings WHERE program_id IS NOT NULL)", [cutoff_ms])? as u32)
}

/* ------------------------------------------------------------ guide import */

/// Whose guide a run imports: a source's own guide, or a guide the user added.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GuideOwner {
    Playlist(PlaylistId),
    Custom(i64),
}

impl GuideOwner {
    fn column(&self) -> &'static str {
        match self {
            Self::Playlist(_) => "playlist_id",
            Self::Custom(_) => "guide_id",
        }
    }

    fn value(&self) -> rusqlite::types::Value {
        match self {
            Self::Playlist(p) => rusqlite::types::Value::Text(p.to_string()),
            Self::Custom(id) => rusqlite::types::Value::Integer(*id),
        }
    }
}

/// A `<channel>` a guide lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuideChannelIn {
    pub id: String,
    pub display_name: Option<String>,
    pub icon: Option<String>,
}

/// Writes one batch of a guide import in a single transaction. Every row the
/// run touches carries `stamp`, so [`finish_guide`] can drop what the provider
/// no longer lists. Returns the rows written.
pub fn write_guide_batch(conn: &mut Connection, owner: &GuideOwner, stamp: i64, programs: &[ProgramIn]) -> AppResult<u32> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let mut written = 0;
    {
        let (col, target) = match owner {
            GuideOwner::Playlist(_) => ("playlist_id", "(epg_channel, playlist_id, start_ms)"),
            GuideOwner::Custom(_) => ("guide_id", "(epg_channel, guide_id, start_ms) WHERE guide_id IS NOT NULL"),
        };
        let mut stmt = tx.prepare_cached(&format!(
            "INSERT INTO epg_programs (epg_channel, {col}, start_ms, end_ms, title, description, category, episode_num, icon, stamp)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT {target} DO UPDATE SET
                end_ms = excluded.end_ms, title = excluded.title, description = excluded.description,
                category = excluded.category, episode_num = excluded.episode_num, icon = excluded.icon,
                stamp = excluded.stamp"
        ))?;
        let key = owner.value();
        for p in programs {
            if p.end_ms <= p.start_ms || p.title.is_empty() || p.epg_channel.is_empty() {
                continue;
            }
            written += stmt.execute(params![
                p.epg_channel,
                key,
                p.start_ms,
                p.end_ms,
                p.title,
                p.description,
                p.category,
                p.episode_num,
                p.icon,
                stamp
            ])? as u32;
        }
    }
    tx.commit()?;
    Ok(written)
}

/// Records the channels a guide lists (for mapping by hand).
pub fn write_guide_channels(conn: &mut Connection, owner: &GuideOwner, stamp: i64, channels: &[GuideChannelIn]) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    {
        let col = owner.column();
        let mut stmt = tx.prepare_cached(&format!(
            "INSERT INTO epg_channels ({col}, epg_channel, display_name, icon, stamp) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT ({col}, epg_channel) WHERE {col} IS NOT NULL DO UPDATE SET
                display_name = excluded.display_name, icon = excluded.icon, stamp = excluded.stamp"
        ))?;
        let key = owner.value();
        for c in channels.iter().filter(|c| !c.id.trim().is_empty()) {
            stmt.execute(params![key, c.id.trim(), c.display_name, c.icon, stamp])?;
        }
    }
    tx.commit()?;
    Ok(())
}

/// After a complete run: removes the owner's programmes (and listed channels)
/// the run did not write. Programmes linked to recordings are kept, and so are
/// past ones from before what the run lists: feeds mostly look ahead, and
/// catch-up replays them ([`prune_before`] removes them in time). Returns
/// programmes removed.
pub fn finish_guide(conn: &Connection, owner: &GuideOwner, stamp: i64, now_ms: i64) -> AppResult<u32> {
    let col = owner.column();
    let key = owner.value();
    conn.execute(&format!("DELETE FROM epg_channels WHERE {col} = ?1 AND stamp < ?2"), params![key, stamp])?;
    Ok(conn.execute(
        &format!(
            "DELETE FROM epg_programs WHERE id IN (
                 WITH listed AS MATERIALIZED (
                    SELECT epg_channel, min(start_ms) AS first FROM epg_programs WHERE {col} = ?1 AND stamp = ?2 GROUP BY epg_channel)
                 SELECT p.id FROM epg_programs p LEFT JOIN listed l ON l.epg_channel = p.epg_channel
                 WHERE p.{col} = ?1 AND p.stamp < ?2 AND p.end_ms > min(coalesce(l.first, ?3), ?3))
               AND id NOT IN (SELECT program_id FROM recordings WHERE program_id IS NOT NULL)"
        ),
        params![key, stamp, now_ms],
    )? as u32)
}

/// Days of past programmes worth keeping: as long as some channel can replay
/// them, within `least` and two weeks.
pub fn past_days(conn: &Connection, least: i64) -> AppResult<i64> {
    let days: i64 = conn.query_row("SELECT coalesce(max(catchup_days), 0) FROM channel_variants", [], |r| r.get(0))?;
    Ok(days.clamp(least, 14))
}

/// Highest stamp an owner's guide rows carry (runs must stamp above it).
pub fn last_stamp(conn: &Connection, owner: &GuideOwner) -> AppResult<i64> {
    Ok(conn.query_row(&format!("SELECT coalesce(max(stamp), 0) FROM epg_programs WHERE {} = ?1", owner.column()), [owner.value()], |r| r.get(0))?)
}

/// Guide ids the playlist's current channels need, keyed by their lower-case
/// form (guides and playlists often disagree on case): the provider's ids,
/// and ids the user mapped one of its channels to.
pub fn wanted_guide_ids(conn: &Connection, playlist: &PlaylistId) -> AppResult<std::collections::HashMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT v.epg_id FROM channel_variants v JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation
         WHERE v.playlist_id = ?1 AND v.epg_id IS NOT NULL AND v.epg_id <> ''
         UNION
         SELECT DISTINCT m.epg_channel FROM epg_mappings m JOIN channel_variants v ON v.channel_id = m.channel_id
           JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation
         WHERE v.playlist_id = ?1",
    )?;
    let rows = stmt.query_map([playlist], |r| r.get::<_, String>(0))?;
    let mut out = std::collections::HashMap::new();
    for id in rows {
        let id = id?;
        out.entry(id.to_lowercase()).or_insert(id);
    }
    Ok(out)
}

/// Guide ids any channel of an enabled source needs (for guides the user
/// added). Stored lower-case: the playlists may spell an id differently.
pub fn wanted_guide_ids_all(conn: &Connection) -> AppResult<std::collections::HashMap<String, String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT v.epg_id FROM channel_variants v
           JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation
           JOIN providers pr ON pr.id = p.provider_id AND pr.enabled = 1
         WHERE v.epg_id IS NOT NULL AND v.epg_id <> ''
         UNION SELECT epg_channel FROM epg_mappings",
    )?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = std::collections::HashMap::new();
    for id in rows {
        let low = id?.to_lowercase();
        out.insert(low.clone(), low);
    }
    Ok(out)
}
