//! Live TV guide reads: the programme grid, now/next, programme details,
//! reminders, guides the user added, time correction and channel mapping.
//!
//! Programmes are stored as the feeds publish them; time corrections (per
//! source guide and per added guide) are applied here, at read time, so
//! changing one takes effect at once without a re-import.
//!
//! A channel's guide entry is the user's mapping when set, otherwise the guide
//! ids its versions name. When several guides carry the channel, the one with
//! the most programmes in the requested window is shown (a source's own guide
//! wins a tie), so programmes from different feeds never interleave.

use std::collections::HashMap;

use rusqlite::{params, params_from_iter, types::Value as Sql, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::ids::{ChannelId, PlaylistId};

const DAY_MS: i64 = 86_400_000;
/// Widest window one grid request may cover.
const MAX_WINDOW_MS: i64 = 2 * DAY_MS;
/// Channels per grid request (the guide asks for the visible rows only).
const MAX_CHANNELS: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramView {
    #[ts(type = "number")]
    pub id: i64,
    /// Corrected times (UTC milliseconds).
    #[ts(type = "number")]
    pub start_ms: i64,
    #[ts(type = "number")]
    pub end_ms: i64,
    pub title: String,
    pub category: Option<String>,
    pub episode: Option<String>,
    /// The feed has a description for it.
    pub has_details: bool,
    /// Inside the channel's catch-up window (already started, not too old).
    pub catchup: bool,
    /// The user asked to be reminded.
    pub reminder: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GuideRow {
    pub channel_id: ChannelId,
    pub programs: Vec<ProgramView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct NowNext {
    pub channel_id: ChannelId,
    pub now: Option<ProgramView>,
    pub next: Option<ProgramView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProgramDetail {
    #[serde(flatten)]
    pub program: ProgramView,
    pub description: Option<String>,
    pub icon: Option<String>,
    /// The guide it comes from (a source's name, or an added guide's name).
    pub guide: String,
}

/// Where one channel's programmes are looked up.
struct ChannelKeys {
    keys: Vec<String>,
    catchup_days: i64,
}

fn id_list(ids: &[i64]) -> String {
    ids.iter().map(i64::to_string).collect::<Vec<_>>().join(",")
}

/// Guide ids per channel: the mapping, else every id its current versions name.
fn channel_keys(conn: &Connection, channels: &[i64]) -> AppResult<HashMap<i64, ChannelKeys>> {
    let mut out: HashMap<i64, ChannelKeys> = HashMap::new();
    if channels.is_empty() {
        return Ok(out);
    }
    let ids = id_list(channels);
    let mut stmt = conn.prepare(&format!(
        "SELECT v.channel_id, v.epg_id, v.catchup_days FROM channel_variants v
           JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation
           JOIN providers pr ON pr.id = p.provider_id AND pr.enabled = 1
         WHERE v.channel_id IN ({ids})
         UNION ALL SELECT id, epg_id, 0 FROM channels WHERE id IN ({ids})"
    ))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<i64>>(2)?.unwrap_or(0))))?;
    for row in rows {
        let (id, key, days) = row?;
        let e = out.entry(id).or_insert(ChannelKeys { keys: Vec::new(), catchup_days: 0 });
        e.catchup_days = e.catchup_days.max(days);
        if let Some(k) = key.map(|k| k.trim().to_owned()).filter(|k| !k.is_empty()) {
            if !e.keys.contains(&k) {
                e.keys.push(k);
            }
        }
    }
    let mut stmt = conn.prepare(&format!("SELECT channel_id, epg_channel FROM epg_mappings WHERE channel_id IN ({ids})"))?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)))?;
    for row in rows {
        let (id, key) = row?;
        out.entry(id).or_insert(ChannelKeys { keys: Vec::new(), catchup_days: 0 }).keys = vec![key];
    }
    Ok(out)
}

struct Raw {
    owner: (bool, String),
    view: ProgramView,
}

/// Programmes of one channel overlapping [from, to), from its best guide.
fn channel_programs(conn: &Connection, keys: &ChannelKeys, channel: i64, from: i64, to: i64, now: i64) -> AppResult<Vec<ProgramView>> {
    if keys.keys.is_empty() {
        return Ok(Vec::new());
    }
    let mut params: Vec<Sql> = Vec::new();
    let mut alternatives = Vec::new();
    for k in &keys.keys {
        params.push(Sql::Text(k.clone()));
        alternatives.push(format!("?{}", params.len()));
        let low = k.to_lowercase();
        if low != *k {
            params.push(Sql::Text(low));
            alternatives.push(format!("?{}", params.len()));
        }
    }
    // Stored times are uncorrected: widen by the largest possible correction.
    params.push(Sql::Integer(from - DAY_MS));
    params.push(Sql::Integer(to + DAY_MS));
    params.push(Sql::Integer(channel));
    let n = params.len();
    let sql = format!(
        "SELECT e.id, e.guide_id IS NOT NULL, coalesce(e.playlist_id, e.guide_id),
                e.start_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000 AS s,
                e.end_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000,
                e.title, e.category, e.episode_num, e.description IS NOT NULL,
                EXISTS (SELECT 1 FROM reminders r WHERE r.channel_id = ?{n}
                          AND r.start_ms = e.start_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000)
         FROM epg_programs e
         LEFT JOIN playlists pl ON pl.id = e.playlist_id
         LEFT JOIN guide_sources g ON g.id = e.guide_id
         WHERE e.epg_channel IN ({}) AND e.start_ms < ?{} AND e.end_ms > ?{}
           AND (e.guide_id IS NULL OR g.enabled = 1)
         ORDER BY s",
        alternatives.join(","),
        n - 1,
        n - 2,
    );
    let mut stmt = conn.prepare_cached(&sql)?;
    let catchup_from = now - keys.catchup_days * DAY_MS;
    let rows = stmt.query_map(params_from_iter(params), |r| {
        let owner: Sql = r.get(2)?;
        let owner = match owner {
            Sql::Text(t) => t,
            Sql::Integer(i) => i.to_string(),
            _ => String::new(),
        };
        let (start_ms, end_ms): (i64, i64) = (r.get(3)?, r.get(4)?);
        Ok(Raw {
            owner: (r.get(1)?, owner),
            view: ProgramView {
                id: r.get(0)?,
                start_ms,
                end_ms,
                title: r.get(5)?,
                category: r.get(6)?,
                episode: r.get(7)?,
                has_details: r.get(8)?,
                catchup: keys.catchup_days > 0 && start_ms < now && start_ms >= catchup_from,
                reminder: r.get(9)?,
            },
        })
    })?;
    let mut by_owner: Vec<((bool, String), Vec<ProgramView>)> = Vec::new();
    for row in rows {
        let row = row?;
        if row.view.end_ms <= from || row.view.start_ms >= to {
            continue;
        }
        match by_owner.iter_mut().find(|(o, _)| *o == row.owner) {
            Some((_, list)) => list.push(row.view),
            None => by_owner.push((row.owner, vec![row.view])),
        }
    }
    // Most programmes wins; a source's own guide (false) before an added one.
    by_owner.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0 .0.cmp(&b.0 .0)));
    Ok(by_owner.into_iter().next().map(|(_, list)| list).unwrap_or_default())
}

fn check_window(channels: &[i64], from: i64, to: i64) -> AppResult<()> {
    if to <= from || to - from > MAX_WINDOW_MS {
        return Err(AppError::InvalidInput("invalid guide window".into()));
    }
    if channels.len() > MAX_CHANNELS {
        return Err(AppError::InvalidInput("too many channels in one guide request".into()));
    }
    Ok(())
}

/// The guide grid: each channel's programmes overlapping [from, to), in the
/// order the channels were given.
pub fn grid(conn: &Connection, channels: &[i64], from: i64, to: i64, now: i64) -> AppResult<Vec<GuideRow>> {
    check_window(channels, from, to)?;
    let keys = channel_keys(conn, channels)?;
    let mut out = Vec::with_capacity(channels.len());
    for &id in channels {
        let programs = match keys.get(&id) {
            Some(k) => channel_programs(conn, k, id, from, to, now)?,
            None => Vec::new(),
        };
        out.push(GuideRow { channel_id: ChannelId(id), programs });
    }
    Ok(out)
}

/// What is on now and next on each channel.
pub fn now_next(conn: &Connection, channels: &[i64], now: i64) -> AppResult<Vec<NowNext>> {
    let rows = grid(conn, channels, now, now + MAX_WINDOW_MS, now)?;
    Ok(rows
        .into_iter()
        .map(|row| {
            let current = row.programs.iter().position(|p| p.start_ms <= now && p.end_ms > now);
            let next = match current {
                Some(i) => row.programs.iter().skip(i + 1).find(|p| p.start_ms >= row.programs[i].end_ms - 60_000).cloned(),
                None => row.programs.iter().find(|p| p.start_ms > now).cloned(),
            };
            NowNext { channel_id: row.channel_id, now: current.map(|i| row.programs[i].clone()), next }
        })
        .collect())
}

/// Full details of one programme, as shown on `channel`.
pub fn program_detail(conn: &Connection, channel: i64, program: i64, now: i64) -> AppResult<Option<ProgramDetail>> {
    let catchup_days: i64 = conn
        .query_row(
            "SELECT coalesce(max(v.catchup_days), 0) FROM channel_variants v
               JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation
             WHERE v.channel_id = ?1",
            [channel],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    conn.query_row(
        "SELECT e.id, e.start_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000,
                e.end_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000,
                e.title, e.category, e.episode_num, e.description, e.icon,
                coalesce(g.name, pr.name, pl.name, ''),
                EXISTS (SELECT 1 FROM reminders r WHERE r.channel_id = ?2
                          AND r.start_ms = e.start_ms + coalesce(pl.epg_offset_min, g.offset_min, 0) * 60000)
         FROM epg_programs e
         LEFT JOIN playlists pl ON pl.id = e.playlist_id
         LEFT JOIN providers pr ON pr.id = pl.provider_id
         LEFT JOIN guide_sources g ON g.id = e.guide_id
         WHERE e.id = ?1",
        params![program, channel],
        |r| {
            let (start_ms, end_ms): (i64, i64) = (r.get(1)?, r.get(2)?);
            let description: Option<String> = r.get(6)?;
            Ok(ProgramDetail {
                program: ProgramView {
                    id: r.get(0)?,
                    start_ms,
                    end_ms,
                    title: r.get(3)?,
                    category: r.get(4)?,
                    episode: r.get(5)?,
                    has_details: description.is_some(),
                    catchup: catchup_days > 0 && start_ms < now && start_ms >= now - catchup_days * DAY_MS,
                    reminder: r.get(9)?,
                },
                description,
                icon: r.get(7)?,
                guide: r.get(8)?,
            })
        },
    )
    .optional()
    .map_err(Into::into)
}

/* -------------------------------------------------------------- reminders */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Reminder {
    #[ts(type = "number")]
    pub id: i64,
    pub channel_id: ChannelId,
    pub channel_name: String,
    pub title: String,
    #[ts(type = "number")]
    pub start_ms: i64,
    #[ts(type = "number")]
    pub end_ms: i64,
}

/// Sets or clears a reminder for a programme. Returns whether one is set now.
/// Programmes that already ended cannot get one.
pub fn toggle_reminder(conn: &Connection, channel: i64, program: i64, now: i64) -> AppResult<bool> {
    let Some(detail) = program_detail(conn, channel, program, now)? else {
        return Err(AppError::InvalidInput("this programme is no longer in the guide".into()));
    };
    let p = detail.program;
    if p.reminder {
        conn.execute("DELETE FROM reminders WHERE channel_id = ?1 AND start_ms = ?2", params![channel, p.start_ms])?;
        return Ok(false);
    }
    if p.start_ms <= now {
        return Err(AppError::InvalidInput("this programme has already started".into()));
    }
    conn.execute(
        "INSERT INTO reminders (channel_id, title, start_ms, end_ms) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (channel_id, start_ms) DO UPDATE SET title = excluded.title, end_ms = excluded.end_ms",
        params![channel, p.title, p.start_ms, p.end_ms],
    )?;
    Ok(true)
}

/// Reminders for programmes that have not ended, soonest first. Reminders for
/// programmes that ended are removed.
pub fn reminders(conn: &Connection, now: i64) -> AppResult<Vec<Reminder>> {
    conn.execute("DELETE FROM reminders WHERE end_ms <= ?1", [now])?;
    let mut stmt = conn.prepare(
        "SELECT r.id, r.channel_id, c.name, r.title, r.start_ms, r.end_ms FROM reminders r JOIN channels c ON c.id = r.channel_id
         ORDER BY r.start_ms, r.id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(Reminder { id: r.get(0)?, channel_id: ChannelId(r.get(1)?), channel_name: r.get(2)?, title: r.get(3)?, start_ms: r.get(4)?, end_ms: r.get(5)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn remove_reminder(conn: &Connection, id: i64) -> AppResult<()> {
    conn.execute("DELETE FROM reminders WHERE id = ?1", [id])?;
    Ok(())
}

/* ------------------------------------------------------- added guides */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GuideSourceView {
    #[ts(type = "number")]
    pub id: i64,
    pub name: String,
    pub url: String,
    pub enabled: bool,
    /// Minutes added to every programme time.
    pub offset_min: i32,
    /// never, syncing, ok or error.
    pub status: String,
    pub error: Option<String>,
    /// Programmes kept by the last refresh.
    #[ts(type = "number | null")]
    pub programmes: Option<i64>,
    /// Channels the guide lists.
    #[ts(type = "number | null")]
    pub channels: Option<i64>,
    #[ts(type = "number | null")]
    pub synced_at: Option<i64>,
}

#[derive(Debug, Clone, Default, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct GuideSourcePatch {
    pub name: Option<String>,
    pub enabled: Option<bool>,
    pub offset_min: Option<i32>,
}

pub fn guide_sources(conn: &Connection) -> AppResult<Vec<GuideSourceView>> {
    let mut stmt = conn.prepare(
        "SELECT id, name, url, enabled, offset_min, status, error, json_extract(stats, '$.kept'),
                json_extract(stats, '$.channels'), synced_at
         FROM guide_sources ORDER BY created_at, id",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(GuideSourceView {
            id: r.get(0)?,
            name: r.get(1)?,
            url: r.get(2)?,
            enabled: r.get(3)?,
            offset_min: r.get(4)?,
            status: r.get(5)?,
            error: r.get(6)?,
            programmes: r.get(7)?,
            channels: r.get(8)?,
            synced_at: r.get(9)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn valid_offset(min: i32) -> AppResult<i32> {
    if !(-1440..=1440).contains(&min) {
        return Err(AppError::InvalidInput("the time correction must be within 24 hours".into()));
    }
    Ok(min)
}

/// Adds a guide by address (http or https XMLTV, optionally gzipped).
pub fn add_guide_source(conn: &Connection, name: &str, url: &str) -> AppResult<i64> {
    let url = url.trim();
    let parsed = reqwest::Url::parse(url).map_err(|_| AppError::InvalidInput("enter a full guide address (http:// or https://)".into()))?;
    if !matches!(parsed.scheme(), "http" | "https") || parsed.host_str().is_none() {
        return Err(AppError::InvalidInput("enter a full guide address (http:// or https://)".into()));
    }
    let name = match name.trim() {
        "" => parsed.host_str().unwrap_or("Guide").to_owned(),
        n => n.to_owned(),
    };
    let exists: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM guide_sources WHERE url = ?1)", [url], |r| r.get(0))?;
    if exists {
        return Err(AppError::InvalidInput("this guide is already added".into()));
    }
    conn.execute("INSERT INTO guide_sources (name, url) VALUES (?1, ?2)", params![name, url])?;
    Ok(conn.last_insert_rowid())
}

pub fn update_guide_source(conn: &Connection, id: i64, patch: &GuideSourcePatch) -> AppResult<()> {
    let name = patch.name.as_deref().map(str::trim);
    if name == Some("") {
        return Err(AppError::InvalidInput("the guide needs a name".into()));
    }
    let offset = patch.offset_min.map(valid_offset).transpose()?;
    let changed = conn.execute(
        "UPDATE guide_sources SET name = coalesce(?2, name), enabled = coalesce(?3, enabled), offset_min = coalesce(?4, offset_min)
         WHERE id = ?1",
        params![id, name, patch.enabled, offset],
    )?;
    if changed == 0 {
        return Err(AppError::InvalidInput("guide not found".into()));
    }
    Ok(())
}

/// Removes an added guide with its programmes and channel list.
pub fn remove_guide_source(conn: &Connection, id: i64) -> AppResult<()> {
    conn.execute("DELETE FROM epg_programs WHERE guide_id = ?1 AND id NOT IN (SELECT program_id FROM recordings WHERE program_id IS NOT NULL)", [id])?;
    conn.execute("UPDATE epg_programs SET guide_id = NULL WHERE guide_id = ?1", [id])?;
    conn.execute("DELETE FROM guide_sources WHERE id = ?1", [id])?;
    Ok(())
}

/// Time correction for a source's own guide.
pub fn set_playlist_offset(conn: &Connection, playlist: &PlaylistId, minutes: i32) -> AppResult<()> {
    let minutes = valid_offset(minutes)?;
    if conn.execute("UPDATE playlists SET epg_offset_min = ?2 WHERE id = ?1", params![playlist, minutes])? == 0 {
        return Err(AppError::InvalidInput("source not found".into()));
    }
    Ok(())
}

/* ---------------------------------------------------------------- mapping */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GuideChannelView {
    pub epg_channel: String,
    pub display_name: Option<String>,
    pub icon: Option<String>,
    /// The guide listing it.
    pub guide: String,
}

/// Guide entries (from every guide) whose id or name contains `text`.
pub fn search_guide_channels(conn: &Connection, text: &str, limit: u32) -> AppResult<Vec<GuideChannelView>> {
    let text = text.trim();
    if text.is_empty() {
        return Ok(Vec::new());
    }
    let pattern = format!("%{}%", text.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_"));
    let mut stmt = conn.prepare_cached(
        "SELECT ec.epg_channel, ec.display_name, ec.icon, coalesce(g.name, pr.name, pl.name, '')
         FROM epg_channels ec
         LEFT JOIN playlists pl ON pl.id = ec.playlist_id
         LEFT JOIN providers pr ON pr.id = pl.provider_id
         LEFT JOIN guide_sources g ON g.id = ec.guide_id
         WHERE (ec.display_name LIKE ?1 ESCAPE '\\' OR ec.epg_channel LIKE ?1 ESCAPE '\\')
           AND (ec.guide_id IS NULL OR g.enabled = 1)
         ORDER BY ec.display_name IS NULL, length(coalesce(ec.display_name, ec.epg_channel)), ec.display_name, ec.epg_channel
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![pattern, limit.clamp(1, 100)], |r| {
        Ok(GuideChannelView { epg_channel: r.get(0)?, display_name: r.get(1)?, icon: r.get(2)?, guide: r.get(3)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Sets (or with `None`, clears) the guide entry of a channel. Returns the
/// sources whose own guide lists the entry and the added guides that do, so
/// the caller can refresh them (their earlier imports skipped it).
pub fn set_mapping(conn: &Connection, channel: ChannelId, epg_channel: Option<&str>) -> AppResult<(Vec<PlaylistId>, Vec<i64>)> {
    let exists: bool = conn.query_row("SELECT EXISTS (SELECT 1 FROM channels WHERE id = ?1)", [channel.0], |r| r.get(0))?;
    if !exists {
        return Err(AppError::InvalidInput("channel not found".into()));
    }
    let Some(key) = epg_channel.map(str::trim).filter(|k| !k.is_empty()) else {
        conn.execute("DELETE FROM epg_mappings WHERE channel_id = ?1", [channel.0])?;
        return Ok((Vec::new(), Vec::new()));
    };
    conn.execute(
        "INSERT INTO epg_mappings (channel_id, epg_channel) VALUES (?1, ?2)
         ON CONFLICT (channel_id) DO UPDATE SET epg_channel = excluded.epg_channel, created_at = unixepoch()",
        params![channel.0, key],
    )?;
    let mut stmt = conn.prepare("SELECT DISTINCT playlist_id FROM epg_channels WHERE playlist_id IS NOT NULL AND lower(epg_channel) = lower(?1)")?;
    let playlists = stmt.query_map([key], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let mut stmt = conn.prepare(
        "SELECT DISTINCT ec.guide_id FROM epg_channels ec JOIN guide_sources g ON g.id = ec.guide_id
         WHERE g.enabled = 1 AND lower(ec.epg_channel) = lower(?1)",
    )?;
    let guides = stmt.query_map([key], |r| r.get(0))?.collect::<Result<_, _>>()?;
    Ok((playlists, guides))
}

/* ------------------------------------------------------- unmatched channels */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UnmatchedChannel {
    #[ts(type = "number")]
    pub channel_id: i64,
    pub name: String,
    pub logo: Option<String>,
    /// The guide id it looks for (the user's choice when `mapped`).
    pub epg_id: Option<String>,
    /// The user chose a guide entry that no guide lists (any more).
    pub mapped: bool,
    /// The one guide entry whose name matches, when exactly one does.
    pub suggestion: Option<GuideChannelView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UnmatchedChannels {
    /// Channels no guide lists, in all.
    pub total: u32,
    /// Entries in all enabled guides (0: no guide has been read yet).
    pub guide_channels: u32,
    pub items: Vec<UnmatchedChannel>,
}

/// Compares names the way people write them: "UK: BBC One HD", "BBC One" and
/// the guide id "bbcone.uk" all give "bbcone".
fn match_key(name: &str) -> String {
    crate::ids::normalize_title(name).replace(' ', "")
}

/// A guide id without its trailing country code: "bbcone.uk" → "bbcone".
fn id_key(epg_channel: &str) -> String {
    let base = match epg_channel.rsplit_once('.') {
        Some((head, tail)) if (2..=3).contains(&tail.len()) && tail.chars().all(|c| c.is_ascii_alphabetic()) => head,
        _ => epg_channel,
    };
    match_key(base)
}

/// Visible channels whose guide id (or the user's choice) no enabled guide
/// lists, the first `limit` by name, each with a suggestion when exactly one
/// guide entry's name or id matches the channel's name.
pub fn unmatched_channels(conn: &Connection, limit: u32) -> AppResult<UnmatchedChannels> {
    let mut stmt = conn.prepare(
        "SELECT ec.epg_channel, ec.display_name, ec.icon, coalesce(g.name, pr.name, pl.name, '')
         FROM epg_channels ec
         LEFT JOIN playlists pl ON pl.id = ec.playlist_id
         LEFT JOIN providers pr ON pr.id = pl.provider_id
         LEFT JOIN guide_sources g ON g.id = ec.guide_id
         WHERE ec.guide_id IS NULL OR g.enabled = 1
         ORDER BY ec.guide_id IS NOT NULL, ec.id",
    )?;
    let entries: Vec<GuideChannelView> = stmt
        .query_map([], |r| Ok(GuideChannelView { epg_channel: r.get(0)?, display_name: r.get(1)?, icon: r.get(2)?, guide: r.get(3)? }))?
        .collect::<Result<_, _>>()?;
    let known: std::collections::HashSet<String> = entries.iter().map(|e| e.epg_channel.to_lowercase()).collect();
    // Name key → entries; several guides listing the same id count as one choice.
    let mut by_key: HashMap<String, Vec<usize>> = HashMap::new();
    for (i, e) in entries.iter().enumerate() {
        let id = e.epg_channel.to_lowercase();
        for key in [e.display_name.as_deref().map(match_key), Some(id_key(&e.epg_channel))].into_iter().flatten() {
            let list = by_key.entry(key).or_default();
            if !list.iter().any(|&j| entries[j].epg_channel.to_lowercase() == id) {
                list.push(i);
            }
        }
    }

    let visible = crate::parental::visible(conn, "live", "c.id")?;
    let mut stmt = conn.prepare(&format!(
        "SELECT c.id, c.name, c.logo, m.epg_channel, c.epg_id, v.epg_id
         FROM channels c
         JOIN channel_variants v ON v.channel_id = c.id
         JOIN playlists p ON p.id = v.playlist_id AND p.active_generation = v.generation
         JOIN providers pr ON pr.id = p.provider_id AND pr.enabled = 1
         LEFT JOIN epg_mappings m ON m.channel_id = c.id
         WHERE 1 = 1{visible}
         ORDER BY c.sort_key, c.id"
    ))?;
    let mut rows = stmt.query([])?;
    let limit = limit.clamp(1, 500) as usize;
    let mut out = UnmatchedChannels { total: 0, guide_channels: u32::try_from(known.len()).unwrap_or(u32::MAX), items: Vec::new() };
    // The channel being read, and whether one of its guide ids is listed.
    let mut current: Option<(UnmatchedChannel, bool)> = None;
    let finish = |c: Option<(UnmatchedChannel, bool)>, out: &mut UnmatchedChannels| {
        if let Some((mut ch, false)) = c {
            out.total += 1;
            if out.items.len() < limit {
                ch.suggestion = suggest(&by_key, &entries, &ch.name);
                out.items.push(ch);
            }
        }
    };
    while let Some(r) = rows.next()? {
        let id: i64 = r.get(0)?;
        let mapping: Option<String> = r.get(3)?;
        if current.as_ref().map(|(c, _)| c.channel_id) != Some(id) {
            finish(current.take(), &mut out);
            let own: Option<String> = r.get(4)?;
            let epg_id = mapping.clone().or(own).map(|k| k.trim().to_owned()).filter(|k| !k.is_empty());
            let found = epg_id.as_ref().is_some_and(|k| known.contains(&k.to_lowercase()));
            let ch = UnmatchedChannel { channel_id: id, name: r.get(1)?, logo: r.get(2)?, epg_id, mapped: mapping.is_some(), suggestion: None };
            current = Some((ch, found));
        }
        // Without a choice of the user's, any version's guide id will do.
        if mapping.is_none() {
            if let (Some((ch, found)), Some(k)) = (current.as_mut(), r.get::<_, Option<String>>(5)?) {
                let k = k.trim();
                if !k.is_empty() {
                    *found |= known.contains(&k.to_lowercase());
                    ch.epg_id.get_or_insert_with(|| k.to_owned());
                }
            }
        }
    }
    finish(current.take(), &mut out);
    Ok(out)
}

fn suggest(by_key: &HashMap<String, Vec<usize>>, entries: &[GuideChannelView], name: &str) -> Option<GuideChannelView> {
    let key = match_key(name);
    match by_key.get(&key).map(Vec::as_slice) {
        Some([only]) if key.chars().count() >= 2 => Some(entries[*only].clone()),
        _ => None,
    }
}

/* ------------------------------------------------------------ fav order */

/// Stores the user's order of favourite channels (the given ones first, in
/// that order; others keep theirs after them).
pub fn reorder_favorite_channels(conn: &mut Connection, ordered: &[i64]) -> AppResult<()> {
    let tx = conn.transaction()?;
    tx.execute("UPDATE favorites SET position = position + ?1 WHERE channel_id IS NOT NULL AND position IS NOT NULL", [ordered.len() as i64])?;
    {
        let mut stmt = tx.prepare("UPDATE favorites SET position = ?2 WHERE channel_id = ?1")?;
        for (i, id) in ordered.iter().enumerate() {
            stmt.execute(params![id, i as i64])?;
        }
    }
    tx.commit()?;
    Ok(())
}
