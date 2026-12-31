//! M3U groups filed by the user: "everything in this group is Movies".
//!
//! [`super::classify`] guesses what each playlist entry is; a choice made
//! here wins over it for every entry of the group. Choices are kept by group
//! name, so they survive refreshes, and apply from the next one on (they are
//! part of the import fingerprint, so an unchanged playlist is read again).

use std::collections::{BTreeMap, HashMap};

use rusqlite::{params, Connection};
use serde::Serialize;
use ts_rs::TS;

use crate::catalog::ContentKind;
use crate::error::{AppError, AppResult};
use crate::ids::PlaylistId;

/// Group name → what its entries are.
pub type GroupKinds = HashMap<String, ContentKind>;

const KINDS: [ContentKind; 3] = [ContentKind::Live, ContentKind::Movie, ContentKind::Series];

fn parse_kind(s: &str) -> Option<ContentKind> {
    KINDS.into_iter().find(|k| k.as_str() == s)
}

/// The choices made for one playlist.
pub fn kinds(conn: &Connection, playlist: &PlaylistId) -> AppResult<GroupKinds> {
    let mut stmt = conn.prepare("SELECT name, kind FROM group_kinds WHERE playlist_id = ?1")?;
    let rows = stmt.query_map([playlist], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut out = GroupKinds::new();
    for row in rows {
        let (name, kind) = row?;
        if let Some(k) = parse_kind(&kind) {
            out.insert(name, k);
        }
    }
    Ok(out)
}

/// Identifies a set of choices; empty for none, so playlists without any keep
/// the fingerprints they already have.
pub fn salt(kinds: &GroupKinds) -> String {
    if kinds.is_empty() {
        return String::new();
    }
    let sorted: BTreeMap<&str, &str> = kinds.iter().map(|(n, k)| (n.as_str(), k.as_str())).collect();
    format!("groups-{}:", super::stable_id(&format!("{sorted:?}")))
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaylistGroup {
    pub playlist_id: PlaylistId,
    /// Source name, for telling apart groups with the same name.
    pub source: String,
    pub name: String,
    /// What its entries are filed as now (several when mixed).
    pub kinds: Vec<ContentKind>,
    /// What the user chose, if anything.
    pub chosen: Option<ContentKind>,
}

/// Every group of the enabled sources read as M3U, and every choice made for
/// one (its group may be gone, or not imported). While the parental lock is
/// engaged, locked groups are left out: the list would name them.
pub fn list(conn: &Connection) -> AppResult<Vec<PlaylistGroup>> {
    let mut stmt = conn.prepare(
        "WITH m3u AS (
             SELECT p.id, p.active_generation, pr.name AS source, pr.is_default, pr.created_at
             FROM playlists p JOIN providers pr ON pr.id = p.provider_id
             WHERE pr.enabled AND (pr.kind = 'm3u' OR json_extract(p.stats, '$.strategy') = 'xtream-m3u')
               AND coalesce(json_extract(p.stats, '$.strategy'), 'm3u') <> 'xtream'
         ), found AS (
             SELECT m.id, c.name, c.kind FROM m3u m JOIN categories c ON c.playlist_id = m.id AND c.generation = m.active_generation
             UNION SELECT m.id, g.name, NULL FROM m3u m JOIN group_kinds g ON g.playlist_id = m.id
         )
         SELECT f.id, m.source, f.name, group_concat(f.kind),
                (SELECT g.kind FROM group_kinds g WHERE g.playlist_id = f.id AND g.name = f.name)
         FROM found f JOIN m3u m ON m.id = f.id
         WHERE NOT EXISTS (SELECT 1 FROM category_locks l WHERE l.playlist_id = f.id AND l.source_id = f.name
                             AND EXISTS (SELECT 1 FROM parental_state WHERE engaged))
         GROUP BY f.id, f.name
         ORDER BY m.is_default DESC, m.created_at, f.name COLLATE NOCASE",
    )?;
    let rows = stmt.query_map([], |r| {
        let found: Option<String> = r.get(3)?;
        let found = found.unwrap_or_default();
        let chosen: Option<String> = r.get(4)?;
        Ok(PlaylistGroup {
            playlist_id: r.get(0)?,
            source: r.get(1)?,
            name: r.get(2)?,
            kinds: KINDS.into_iter().filter(|k| found.split(',').any(|f| f == k.as_str())).collect(),
            chosen: chosen.as_deref().and_then(parse_kind),
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Chooses what a group's entries are (`None`: work it out again).
pub fn set(conn: &mut Connection, playlist: &PlaylistId, name: &str, kind: Option<ContentKind>) -> AppResult<()> {
    let name = name.trim();
    if name.is_empty() {
        return Err(AppError::InvalidInput("a group name is required".into()));
    }
    let tx = conn.transaction()?;
    match kind {
        Some(k) => tx.execute(
            "INSERT INTO group_kinds (playlist_id, name, kind) VALUES (?1, ?2, ?3) ON CONFLICT (playlist_id, name) DO UPDATE SET kind = excluded.kind",
            params![playlist, name, k.as_str()],
        )?,
        None => tx.execute("DELETE FROM group_kinds WHERE playlist_id = ?1 AND name = ?2", params![playlist, name])?,
    };
    // A parental lock names a group *and* a kind: refiling a locked group
    // must not be a way out of the lock.
    for k in KINDS {
        tx.execute(
            "INSERT OR IGNORE INTO category_locks (playlist_id, kind, source_id)
             SELECT playlist_id, ?3, source_id FROM category_locks WHERE playlist_id = ?1 AND source_id = ?2",
            params![playlist, name, k.as_str()],
        )?;
    }
    crate::parental::refresh(&tx)?;
    tx.commit()?;
    Ok(())
}
