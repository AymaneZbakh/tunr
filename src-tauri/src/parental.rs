//! Parental lock: categories the user locks disappear everywhere (library,
//! categories, search, home, discovery, favourites, history, playback) while
//! the lock is engaged; the PIN disengages it until the app next starts or
//! the user locks again.
//!
//! What is hidden is materialised in `hidden_items` whenever it can change
//! (a lock toggled, the lock engaged, an import published), so queries only
//! add one indexed `NOT EXISTS` probe. The table is empty while the lock is
//! not engaged.
//!
//! The PIN lives in the system credential vault. It keeps a child from
//! browsing locked content in TUNR; it is not encryption of the library.

use std::sync::Mutex;


use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::connections::SecretVault;
use crate::error::{AppError, AppResult};
use crate::ids::PlaylistId;

/// Credential vault entry holding the PIN.
pub const PIN_ACCOUNT: &str = "tunr:parental-pin";

/// Whether the lock hides anything right now. Queries add their per-row
/// check only then: a probe per row is cheap but not free on a listing that
/// scans a million variants, and the lock is off for most people.
pub fn active(conn: &Connection) -> AppResult<bool> {
    Ok(conn.prepare_cached("SELECT EXISTS (SELECT 1 FROM hidden_items)")?.query_row([], |r| r.get(0))?)
}

fn when_active(conn: &Connection, clause: impl FnOnce() -> String) -> AppResult<String> {
    Ok(if active(conn)? { clause() } else { String::new() })
}

/// ` AND NOT EXISTS …`: `expr` (a channel, movie or series id of `kind`) is not hidden.
/// Empty while nothing is hidden.
pub fn visible(conn: &Connection, kind: &str, expr: &str) -> AppResult<String> {
    when_active(conn, || format!(" AND NOT EXISTS (SELECT 1 FROM hidden_items hi WHERE hi.kind = '{kind}' AND hi.item_id = {expr})"))
}

/// ` AND NOT EXISTS …`: the series of episode `expr` is not hidden. Empty while nothing is hidden.
pub fn visible_episode(conn: &Connection, expr: &str) -> AppResult<String> {
    when_active(conn, || format!(
        " AND NOT EXISTS (SELECT 1 FROM episodes he JOIN seasons hs ON hs.id = he.season_id
                          JOIN hidden_items hi ON hi.kind = 'series' AND hi.item_id = hs.series_id WHERE he.id = {expr})"
    ))
}

/// ` AND NOT EXISTS …`: search index row `alias` (kinds channel, movie, series) is not hidden.
pub fn visible_search_hit(conn: &Connection, alias: &str) -> AppResult<String> {
    when_active(conn, || format!(
        " AND NOT EXISTS (SELECT 1 FROM hidden_items hi
                          WHERE hi.kind = CASE {alias}.kind WHEN 'channel' THEN 'live' ELSE {alias}.kind END AND hi.item_id = {alias}.item_id)"
    ))
}

pub fn is_hidden(conn: &Connection, kind: &str, id: i64) -> AppResult<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM hidden_items WHERE kind = ?1 AND item_id = ?2)", params![kind, id], |r| r.get(0))?)
}

pub fn engaged(conn: &Connection) -> AppResult<bool> {
    Ok(conn.query_row("SELECT engaged FROM parental_state WHERE id = 1", [], |r| r.get(0))?)
}

/// Engages or releases the lock, and updates what it hides.
pub fn set_engaged(conn: &mut Connection, on: bool) -> AppResult<()> {
    let tx = conn.transaction()?;
    tx.execute("UPDATE parental_state SET engaged = ?1 WHERE id = 1", [on])?;
    refresh(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Recomputes `hidden_items` from the locks and the active generations.
/// Call inside the transaction that changes either, so no reader ever sees
/// a locked item in between.
pub fn refresh(conn: &Connection) -> AppResult<()> {
    conn.execute("DELETE FROM hidden_items", [])?;
    if !engaged(conn)? {
        return Ok(());
    }
    conn.execute_batch(
        "INSERT INTO hidden_items (kind, item_id)
           SELECT 'category', c.id FROM categories c
           JOIN playlists p ON p.id = c.playlist_id AND c.generation = p.active_generation
           JOIN category_locks l ON l.playlist_id = c.playlist_id AND l.kind = c.kind AND l.source_id = c.source_id;
         INSERT OR IGNORE INTO hidden_items (kind, item_id)
           SELECT 'live', v.channel_id FROM hidden_items h JOIN channel_variants v ON v.category_id = h.item_id WHERE h.kind = 'category';
         INSERT OR IGNORE INTO hidden_items (kind, item_id)
           SELECT 'movie', v.movie_id FROM hidden_items h JOIN movie_variants v ON v.category_id = h.item_id WHERE h.kind = 'category';
         INSERT OR IGNORE INTO hidden_items (kind, item_id)
           SELECT 'series', v.series_id FROM hidden_items h JOIN series_sources v ON v.category_id = h.item_id WHERE h.kind = 'category';",
    )?;
    Ok(())
}

/* ------------------------------------------------------------ categories */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct LockableCategory {
    pub playlist_id: PlaylistId,
    /// Source name, for telling apart categories with the same name.
    pub source: String,
    pub kind: String,
    pub source_id: String,
    pub name: String,
    pub locked: bool,
}

/// Every category of the enabled sources, with its lock. Refused while the
/// lock is engaged: the list itself names what is locked.
pub fn categories(conn: &Connection) -> AppResult<Vec<LockableCategory>> {
    if engaged(conn)? {
        return Err(AppError::InvalidInput("unlock with the PIN to manage locked categories".into()));
    }
    let mut stmt = conn.prepare(
        "SELECT c.playlist_id, pr.name, c.kind, c.source_id, c.name,
                EXISTS (SELECT 1 FROM category_locks l WHERE l.playlist_id = c.playlist_id AND l.kind = c.kind AND l.source_id = c.source_id)
         FROM categories c
         JOIN playlists p ON p.id = c.playlist_id AND c.generation = p.active_generation
         JOIN providers pr ON pr.id = p.provider_id
         WHERE pr.enabled
         ORDER BY pr.is_default DESC, pr.created_at, c.kind, c.position, c.name",
    )?;
    let rows = stmt.query_map([], |r| {
        Ok(LockableCategory { playlist_id: r.get(0)?, source: r.get(1)?, kind: r.get(2)?, source_id: r.get(3)?, name: r.get(4)?, locked: r.get(5)? })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CategoryLock {
    pub playlist_id: PlaylistId,
    pub kind: String,
    pub source_id: String,
    pub locked: bool,
}

/// Locks or unlocks categories. Refused while the lock is engaged.
pub fn set_locks(conn: &mut Connection, changes: &[CategoryLock]) -> AppResult<()> {
    let tx = conn.transaction()?;
    if engaged(&tx)? {
        return Err(AppError::InvalidInput("unlock with the PIN to change locked categories".into()));
    }
    for c in changes {
        if !matches!(c.kind.as_str(), "live" | "movie" | "series") {
            return Err(AppError::InvalidInput("unknown category kind".into()));
        }
        if c.locked {
            tx.execute("INSERT OR IGNORE INTO category_locks (playlist_id, kind, source_id) VALUES (?1, ?2, ?3)", params![c.playlist_id, c.kind, c.source_id])?;
        } else {
            tx.execute("DELETE FROM category_locks WHERE playlist_id = ?1 AND kind = ?2 AND source_id = ?3", params![c.playlist_id, c.kind, c.source_id])?;
        }
    }
    refresh(&tx)?;
    tx.commit()?;
    Ok(())
}

/* ------------------------------------------------------------------- PIN */

#[derive(Debug, Clone, Copy, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ParentalStatus {
    pub pin_set: bool,
    pub engaged: bool,
    #[ts(type = "number")]
    pub locked_categories: u32,
}

pub fn status(conn: &Connection, vault: &dyn SecretVault) -> AppResult<ParentalStatus> {
    Ok(ParentalStatus {
        pin_set: vault.get(PIN_ACCOUNT)?.is_some(),
        engaged: engaged(conn)?,
        locked_categories: conn.query_row("SELECT count(*) FROM category_locks", [], |r| r.get(0))?,
    })
}

fn valid_pin(pin: &str) -> AppResult<()> {
    if (4..=8).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit()) {
        Ok(())
    } else {
        Err(AppError::InvalidInput("the PIN must be 4 to 8 digits".into()))
    }
}

/// Wrong PINs: after a few, further tries wait, so a PIN cannot be guessed
/// by trying them all. The count and the wait are kept in the database, so
/// restarting TUNR does not reset them; the lock only makes checks one at a time.
#[derive(Default)]
pub struct Attempts(Mutex<()>);

const FREE_TRIES: u32 = 5;
const MAX_WAIT_MS: i64 = 3_600_000;

fn now_ms() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Attempts {
    fn check(&self, conn: &Connection, vault: &dyn SecretVault, pin: &str) -> AppResult<()> {
        self.check_at(conn, vault, pin, now_ms())
    }

    fn check_at(&self, conn: &Connection, vault: &dyn SecretVault, pin: &str, now: i64) -> AppResult<()> {
        let _one_at_a_time = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let (fails, until): (u32, i64) = conn.query_row("SELECT pin_fails, pin_wait_until FROM parental_state WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?)))?;
        // A wait is never longer than MAX_WAIT, even if the clock was moved back.
        let until = until.min(now.saturating_add(MAX_WAIT_MS));
        if now < until {
            return Err(AppError::InvalidInput(format!("too many wrong PINs; try again in {} s", (until - now) / 1000 + 1)));
        }
        let stored = vault.get(PIN_ACCOUNT)?.ok_or_else(|| AppError::InvalidInput("no PIN is set".into()))?;
        if constant_time_eq(stored.as_bytes(), pin.as_bytes()) {
            conn.execute("UPDATE parental_state SET pin_fails = 0, pin_wait_until = 0 WHERE id = 1", [])?;
            return Ok(());
        }
        let fails = fails.saturating_add(1);
        // 30 s after the fifth wrong PIN, doubling with each further one, at most an hour.
        let wait = if fails >= FREE_TRIES { (30_000i64 << (fails - FREE_TRIES).min(7)).min(MAX_WAIT_MS) } else { 0 };
        conn.execute("UPDATE parental_state SET pin_fails = ?1, pin_wait_until = ?2 WHERE id = 1", params![fails, if wait > 0 { now + wait } else { 0 }])?;
        Err(AppError::InvalidInput("wrong PIN".into()))
    }
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// Sets or changes the PIN (the current one is required to change it) and
/// engages the lock.
pub fn set_pin(conn: &mut Connection, vault: &dyn SecretVault, attempts: &Attempts, current: Option<&str>, pin: &str) -> AppResult<()> {
    valid_pin(pin)?;
    if vault.get(PIN_ACCOUNT)?.is_some() {
        attempts.check(conn, vault, current.unwrap_or_default())?;
    }
    vault.put(PIN_ACCOUNT, pin)?;
    set_engaged(conn, true)
}

/// Removes the PIN and the lock with it (the locked categories are kept for
/// when a PIN is set again).
pub fn remove_pin(conn: &mut Connection, vault: &dyn SecretVault, attempts: &Attempts, current: &str) -> AppResult<()> {
    attempts.check(conn, vault, current)?;
    vault.remove(PIN_ACCOUNT)?;
    set_engaged(conn, false)
}

pub fn unlock(conn: &mut Connection, vault: &dyn SecretVault, attempts: &Attempts, pin: &str) -> AppResult<()> {
    attempts.check(conn, vault, pin)?;
    set_engaged(conn, false)
}

/// Engages the lock again (needs a PIN, or it could not be released).
pub fn lock(conn: &mut Connection, vault: &dyn SecretVault) -> AppResult<()> {
    if vault.get(PIN_ACCOUNT)?.is_none() {
        return Err(AppError::InvalidInput("set a PIN first".into()));
    }
    set_engaged(conn, true)
}

/// At startup: the lock is engaged whenever a PIN is set. When the system
/// cannot say whether one is, it is engaged too: locked categories stay
/// hidden for this session, and the app opens. Fails only when locked
/// categories would otherwise show.
pub fn on_startup(conn: &mut Connection, vault: &dyn SecretVault) -> AppResult<()> {
    let pin = match vault.get(PIN_ACCOUNT) {
        Ok(pin) => pin.is_some(),
        Err(e) => {
            tracing::warn!("parental PIN not read, locked categories stay hidden: {e}");
            true
        }
    };
    let Err(first) = set_engaged(conn, pin) else { return Ok(()) };
    tracing::warn!("parental lock not applied, trying again: {first}");
    let Err(e) = set_engaged(conn, pin) else { return Ok(()) };
    // Releasing it failed: what was hidden stays hidden. Engaging it failed:
    // that only matters when there is something to hide.
    let locks = conn.query_row("SELECT EXISTS (SELECT 1 FROM category_locks)", [], |r| r.get(0)).unwrap_or(true);
    if pin && locks {
        return Err(e);
    }
    tracing::error!("parental lock not applied: {e}");
    Ok(())
}

#[cfg(test)]
mod startup_tests {
    use super::*;

    /// A credential store that cannot be reached.
    struct NoVault;
    impl SecretVault for NoVault {
        fn accounts(&self, _: &str) -> AppResult<Vec<String>> {
            Ok(Vec::new())
        }
        fn put(&self, _: &str, _: &str) -> AppResult<()> {
            Err(AppError::Internal("unavailable".into()))
        }
        fn get(&self, _: &str) -> AppResult<Option<String>> {
            Err(AppError::Internal("unavailable".into()))
        }
        fn remove(&self, _: &str) -> AppResult<()> {
            Err(AppError::Internal("unavailable".into()))
        }
    }

    #[test]
    fn an_unreachable_credential_store_hides_locked_categories_and_lets_the_app_open() {
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|c| {
            on_startup(c, &NoVault)?;
            assert!(engaged(c)?);
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_lock_that_cannot_be_applied_stops_the_start_only_when_it_protects_something() {
        let db = crate::db::Database::open_in_memory().unwrap();
        db.with_conn(|c| {
            c.execute_batch(
                "CREATE TEMP TRIGGER broken BEFORE UPDATE ON main.parental_state BEGIN SELECT RAISE(ABORT, 'broken'); END;",
            )?;
            on_startup(c, &NoVault).expect("nothing is locked: the app opens");
            c.execute_batch(
                "PRAGMA foreign_keys = OFF; INSERT INTO category_locks (playlist_id, kind, source_id) VALUES ('p', 'live', '1');",
            )?;
            on_startup(c, &NoVault).expect_err("locked categories would show");
            on_startup(c, &crate::connections::MemoryVault::default()).expect("no PIN: nothing to protect");
            Ok(())
        })
        .unwrap();
    }
}
