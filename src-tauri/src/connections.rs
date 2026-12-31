//! Provider connections and their playlists.
//!
//! Non-secret settings live in SQLite (`providers.config`); passwords, MAC
//! addresses and credential-bearing URLs live only in the OS vault, keyed by
//! `providers.secret_ref`. Connection settings that look like secrets are
//! rejected so they can't end up in the database by mistake.

use std::collections::HashMap;
use std::sync::Mutex;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::ids::{PlaylistId, ProviderId};
use crate::secrets::SecretStore;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ProviderKind {
    M3u,
    Xtream,
    Stalker,
}

impl ProviderKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::M3u => "m3u",
            Self::Xtream => "xtream",
            Self::Stalker => "stalker",
        }
    }

    fn parse(s: &str) -> AppResult<Self> {
        match s {
            "m3u" => Ok(Self::M3u),
            "xtream" => Ok(Self::Xtream),
            "stalker" => Ok(Self::Stalker),
            other => Err(AppError::Internal(format!("unknown provider kind {other}"))),
        }
    }
}

/// Where secrets go. The OS vault in the app, an in-memory map in tests.
pub trait SecretVault: Send + Sync {
    fn put(&self, account: &str, secret: &str) -> AppResult<()>;
    fn get(&self, account: &str) -> AppResult<Option<String>>;
    fn remove(&self, account: &str) -> AppResult<()>;
    /// Names of the stored accounts that start with `prefix`.
    fn accounts(&self, prefix: &str) -> AppResult<Vec<String>>;
}

impl SecretVault for SecretStore {
    fn put(&self, account: &str, secret: &str) -> AppResult<()> {
        self.set(account, secret)
    }
    fn get(&self, account: &str) -> AppResult<Option<String>> {
        SecretStore::get(self, account)
    }
    fn remove(&self, account: &str) -> AppResult<()> {
        self.delete(account)
    }
    fn accounts(&self, prefix: &str) -> AppResult<Vec<String>> {
        SecretStore::accounts(self, prefix)
    }
}

#[derive(Default)]
pub struct MemoryVault(Mutex<HashMap<String, String>>);

impl SecretVault for MemoryVault {
    fn put(&self, account: &str, secret: &str) -> AppResult<()> {
        self.0.lock().map_err(|_| AppError::Internal("vault poisoned".into()))?.insert(account.into(), secret.into());
        Ok(())
    }
    fn get(&self, account: &str) -> AppResult<Option<String>> {
        Ok(self.0.lock().map_err(|_| AppError::Internal("vault poisoned".into()))?.get(account).cloned())
    }
    fn remove(&self, account: &str) -> AppResult<()> {
        self.0.lock().map_err(|_| AppError::Internal("vault poisoned".into()))?.remove(account);
        Ok(())
    }
    fn accounts(&self, prefix: &str) -> AppResult<Vec<String>> {
        let all = self.0.lock().map_err(|_| AppError::Internal("vault poisoned".into()))?;
        Ok(all.keys().filter(|k| k.starts_with(prefix)).cloned().collect())
    }
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProviderInput {
    pub kind: ProviderKind,
    pub name: String,
    /// Non-secret settings (server, username, portal, file path…).
    pub config: Value,
    /// Secret settings. `None` on update keeps the stored secret.
    pub secret: Option<Value>,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaylistView {
    pub id: PlaylistId,
    pub name: String,
    pub epg_url: Option<String>,
    #[ts(type = "number | null")]
    pub last_sync_at: Option<i64>,
    pub sync_status: String,
    pub sync_error: Option<String>,
    pub stats: Value,
    /// Guide import: "never", "syncing", "ok" or "error".
    pub epg_status: String,
    #[ts(type = "number | null")]
    pub epg_synced_at: Option<i64>,
    pub epg_error: Option<String>,
    pub epg_stats: Value,
    /// Minutes added to the guide's programme times.
    pub epg_offset_min: i32,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ProviderView {
    pub id: ProviderId,
    pub kind: ProviderKind,
    pub name: String,
    pub config: Value,
    pub has_secret: bool,
    pub enabled: bool,
    pub is_default: bool,
    #[ts(type = "number")]
    pub created_at: i64,
    #[ts(type = "number")]
    pub updated_at: i64,
    pub playlists: Vec<PlaylistView>,
}

const SECRET_KEYS: &[&str] = &["password", "pass", "passwd", "mac", "token", "secret", "apikey", "api_key"];

fn validate(input: &ProviderInput) -> AppResult<()> {
    if input.name.trim().is_empty() {
        return Err(AppError::InvalidInput("name is required".into()));
    }
    let Value::Object(map) = &input.config else {
        return Err(AppError::InvalidInput("config must be an object".into()));
    };
    if let Some(k) = map.keys().find(|k| SECRET_KEYS.contains(&k.to_ascii_lowercase().as_str())) {
        return Err(AppError::InvalidInput(format!("'{k}' is secret and must be sent in `secret`, not `config`")));
    }
    // URLs with credentials must go to the vault too.
    for (k, v) in map {
        if let Some(s) = v.as_str() {
            let lower = s.to_ascii_lowercase();
            if lower.contains("password=") || (lower.contains("://") && s.split("://").nth(1).is_some_and(|r| r.split('/').next().is_some_and(|h| h.contains('@')))) {
                return Err(AppError::InvalidInput(format!("'{k}' contains credentials and must be sent in `secret`")));
            }
        }
    }
    Ok(())
}

const ACCOUNT: &str = "provider:";

fn account(id: &ProviderId) -> String {
    format!("{ACCOUNT}{id}")
}

/// Deletes the logins of sources that no longer exist anywhere: a deletion the
/// system refused at the time, or a source a restored backup did not have.
/// Returns how many.
///
/// A deleted login cannot be brought back, so in any doubt all are kept: when
/// a copy of the library cannot be read (it may need them), or when the
/// library has no source (it may be a new one, started while the user's own is
/// put aside).
///
/// Run it on the database's writing connection: adding a source stores its
/// login just before the source itself, and must not be caught in between.
pub fn forget_unused_logins(conn: &Connection, vault: &dyn SecretVault, data_dir: &std::path::Path) -> AppResult<usize> {
    let mut used = {
        let mut stmt = conn.prepare("SELECT id FROM providers WHERE removing = 0")?;
        let ids = stmt.query_map([], |r| r.get::<_, String>(0))?;
        ids.collect::<Result<std::collections::HashSet<_>, _>>()?
    };
    if used.is_empty() {
        return Ok(0);
    }
    used.extend(crate::backup::kept_source_ids(data_dir)?);
    let mut forgotten = 0;
    for name in vault.accounts(ACCOUNT)? {
        // Only what this module stores: "provider:" and a source's id.
        let Some(id) = name.strip_prefix(ACCOUNT).filter(|id| uuid::Uuid::parse_str(id).is_ok()) else { continue };
        if used.contains(id) {
            continue;
        }
        match vault.remove(&name) {
            Ok(()) => forgotten += 1,
            // Tried again at the next start.
            Err(e) => tracing::warn!("could not delete the login of a source that is gone: {e}"),
        }
    }
    Ok(forgotten)
}

pub fn create(conn: &mut Connection, vault: &dyn SecretVault, input: &ProviderInput) -> AppResult<ProviderView> {
    validate(input)?;
    let id = ProviderId::new();
    let secret_ref = match &input.secret {
        Some(s) if !s.is_null() => {
            vault.put(&account(&id), &s.to_string())?;
            Some(account(&id))
        }
        _ => None,
    };
    let result = (|| {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let has_default: bool = tx.query_row("SELECT EXISTS (SELECT 1 FROM providers WHERE is_default = 1)", [], |r| r.get(0))?;
        let position: i64 = tx.query_row("SELECT coalesce(max(position) + 1, 0) FROM providers", [], |r| r.get(0))?;
        tx.execute(
            "INSERT INTO providers (id, kind, name, config, secret_ref, is_default, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, input.kind.as_str(), input.name.trim(), input.config.to_string(), secret_ref, !has_default, position],
        )?;
        // One playlist per connection today; the schema allows more (e.g. per-profile lists).
        tx.execute("INSERT INTO playlists (id, provider_id, name) VALUES (?1, ?2, ?3)", params![PlaylistId::new(), id, input.name.trim()])?;
        tx.commit()?;
        Ok::<_, AppError>(())
    })();
    if let Err(e) = result {
        // Don't leave an orphaned secret behind.
        if secret_ref.is_some() {
            let _ = vault.remove(&account(&id));
        }
        return Err(e);
    }
    get(conn, &id)
}

pub fn update(conn: &mut Connection, vault: &dyn SecretVault, id: &ProviderId, input: &ProviderInput) -> AppResult<ProviderView> {
    validate(input)?;
    let current = get(conn, id)?;
    if current.kind != input.kind {
        return Err(AppError::InvalidInput("a connection's type can't be changed; add a new one instead".into()));
    }
    let secret_ref = match &input.secret {
        Some(s) if !s.is_null() => {
            vault.put(&account(id), &s.to_string())?;
            Some(account(id))
        }
        _ => current.has_secret.then(|| account(id)),
    };
    conn.execute(
        "UPDATE providers SET name = ?2, config = ?3, secret_ref = ?4, updated_at = unixepoch() WHERE id = ?1",
        params![id, input.name.trim(), input.config.to_string(), secret_ref],
    )?;
    get(conn, id)
}

/// Removes a provider and everything it brought, all at once (see [`hide_for_removal`]
/// for the instant version the app uses).
pub fn remove(conn: &mut Connection, vault: &dyn SecretVault, id: &ProviderId) -> AppResult<()> {
    hide_for_removal(conn, vault, id)?;
    while purge_removed_step(conn)? {}
    Ok(())
}

/// Removes a provider as far as anyone can tell, in one small transaction:
/// hidden from every list, disabled (so its content leaves the library and it
/// is never refreshed again), no longer the default, and its credentials
/// deleted. Its catalog is deleted afterwards by [`purge_removed_step`].
/// Returns its playlists (to cancel their imports).
pub fn hide_for_removal(conn: &mut Connection, vault: &dyn SecretVault, id: &ProviderId) -> AppResult<Vec<PlaylistId>> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE providers SET removing = 1, enabled = 0, is_default = 0, secret_ref = NULL, updated_at = unixepoch()
         WHERE id = ?1 AND removing = 0",
        [id],
    )?;
    if changed == 0 {
        return Err(AppError::InvalidInput("unknown provider".into()));
    }
    promote_default(&tx)?;
    let playlists = {
        let mut stmt = tx.prepare("SELECT id FROM playlists WHERE provider_id = ?1")?;
        let rows = stmt.query_map([id], |r| r.get(0))?;
        rows.collect::<Result<Vec<PlaylistId>, _>>()?
    };
    tx.commit()?;
    vault.remove(&account(id))?;
    Ok(playlists)
}

/// Deletes removed providers' content in the background until none is left.
/// One runner at a time; a provider removed while it runs is picked up by it.
pub fn spawn_purge(db: crate::db::Database) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static RUNNING: AtomicBool = AtomicBool::new(false);
    if RUNNING.swap(true, Ordering::AcqRel) {
        return;
    }
    tauri::async_runtime::spawn(async move {
        let started = std::time::Instant::now();
        let mut steps = 0u32;
        let finished = loop {
            // An import goes first: the two would take turns writing, both slower.
            if db.read(importing).await.unwrap_or(false) {
                tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                continue;
            }
            match db.call(purge_removed_step).await {
                Ok(true) => {
                    steps += 1;
                    // An import waiting for the database retries every 100 ms at most: let it in.
                    tokio::time::sleep(std::time::Duration::from_millis(120)).await;
                }
                Ok(false) => break true,
                Err(e) => {
                    // Left marked: the next start resumes it.
                    tracing::warn!("could not finish deleting a removed source's content: {e}");
                    break false;
                }
            }
        };
        RUNNING.store(false, Ordering::Release);
        if finished && steps > 0 {
            tracing::info!(ms = started.elapsed().as_millis() as u64, steps, "removed sources' content deleted");
        }
    });
}

/// Whether a source is being imported now (one being removed does not count).
fn importing(conn: &Connection) -> AppResult<bool> {
    Ok(conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM playlists p JOIN providers s ON s.id = p.provider_id WHERE p.import_state = 'importing' AND s.removing = 0)",
        [],
        |r| r.get(0),
    )?)
}

/// Deletes one chunk of a removed provider's content, or, once none is left,
/// the provider itself. Each call is a short transaction, so other writes go
/// on between them. Returns whether there may be more to do.
pub fn purge_removed_step(conn: &mut Connection) -> AppResult<bool> {
    use crate::catalog::write::{DELETE_CHUNK, GENERATION_TABLES};
    let Some(id): Option<ProviderId> = conn.query_row("SELECT id FROM providers WHERE removing = 1 LIMIT 1", [], |r| r.get(0)).optional()? else {
        return Ok(false);
    };
    for table in GENERATION_TABLES {
        let n = conn.execute(
            &format!(
                "DELETE FROM {table} WHERE rowid IN
                    (SELECT rowid FROM {table} WHERE playlist_id IN (SELECT id FROM playlists WHERE provider_id = ?1) LIMIT ?2)"
            ),
            params![id, DELETE_CHUNK],
        )?;
        if n > 0 {
            return Ok(true);
        }
    }
    // The guide, then the titles nothing offers any more: in one go, they held
    // the database for many seconds, and adding a source had to wait.
    let n = conn.execute(
        "DELETE FROM epg_programs WHERE rowid IN
            (SELECT rowid FROM epg_programs WHERE playlist_id IN (SELECT id FROM playlists WHERE provider_id = ?1) LIMIT ?2)",
        params![id, DELETE_CHUNK],
    )?;
    if n > 0 || crate::catalog::write::purge_orphans_step(conn)? {
        return Ok(true);
    }
    // The bulk is gone: the rest (playlists, guide channels) cascades from the provider.
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute("DELETE FROM providers WHERE id = ?1", [&id])?;
    crate::catalog::write::purge_orphans(&tx)?;
    tx.commit()?;
    Ok(true)
}

pub fn set_default(conn: &mut Connection, id: &ProviderId) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let enabled: Option<bool> = tx.query_row("SELECT enabled FROM providers WHERE id = ?1 AND removing = 0", [id], |r| r.get(0)).optional()?;
    match enabled {
        None => return Err(AppError::InvalidInput("unknown provider".into())),
        Some(false) => return Err(AppError::InvalidInput("enable the connection before making it the default".into())),
        Some(true) => {}
    }
    tx.execute("UPDATE providers SET is_default = 0 WHERE is_default = 1", [])?;
    tx.execute("UPDATE providers SET is_default = 1 WHERE id = ?1", [id])?;
    tx.commit()?;
    Ok(())
}

pub fn set_enabled(conn: &mut Connection, id: &ProviderId, enabled: bool) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let changed = tx.execute(
        "UPDATE providers SET enabled = ?2, is_default = CASE WHEN ?2 THEN is_default ELSE 0 END, updated_at = unixepoch() WHERE id = ?1 AND removing = 0",
        params![id, enabled],
    )?;
    if changed == 0 {
        return Err(AppError::InvalidInput("unknown provider".into()));
    }
    promote_default(&tx)?;
    tx.commit()?;
    Ok(())
}

/// Ensures some enabled connection is the default when one exists.
fn promote_default(conn: &Connection) -> AppResult<()> {
    conn.execute(
        "UPDATE providers SET is_default = 1 WHERE NOT EXISTS (SELECT 1 FROM providers WHERE is_default = 1)
           AND id = (SELECT id FROM providers WHERE enabled = 1 ORDER BY position LIMIT 1)",
        [],
    )?;
    Ok(())
}

pub fn secret(conn: &Connection, vault: &dyn SecretVault, id: &ProviderId) -> AppResult<Option<Value>> {
    let secret_ref: Option<Option<String>> =
        conn.query_row("SELECT secret_ref FROM providers WHERE id = ?1", [id], |r| r.get(0)).optional()?;
    match secret_ref.flatten() {
        Some(r) => Ok(vault.get(&r)?.map(|s| serde_json::from_str(&s)).transpose()?),
        None => Ok(None),
    }
}

pub fn get(conn: &Connection, id: &ProviderId) -> AppResult<ProviderView> {
    list(conn)?
        .into_iter()
        .find(|p| &p.id == id)
        .ok_or_else(|| AppError::InvalidInput("unknown provider".into()))
}

pub fn list(conn: &Connection) -> AppResult<Vec<ProviderView>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, kind, name, config, secret_ref IS NOT NULL, enabled, is_default, created_at, updated_at
         FROM providers WHERE removing = 0 ORDER BY position, created_at",
    )?;
    let mut providers: Vec<ProviderView> = stmt
        .query_map([], |r| {
            Ok((
                r.get::<_, ProviderId>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, bool>(4)?,
                r.get::<_, bool>(5)?,
                r.get::<_, bool>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
            ))
        })?
        .map(|row| {
            let (id, kind, name, config, has_secret, enabled, is_default, created_at, updated_at) = row?;
            Ok(ProviderView {
                id,
                kind: ProviderKind::parse(&kind)?,
                name,
                config: serde_json::from_str(&config)?,
                has_secret,
                enabled,
                is_default,
                created_at,
                updated_at,
                playlists: Vec::new(),
            })
        })
        .collect::<AppResult<_>>()?;

    let mut pl = conn.prepare_cached(
        "SELECT id, provider_id, name, epg_url, last_sync_at, sync_status, sync_error, stats, epg_status, epg_synced_at, epg_error, epg_stats, epg_offset_min
         FROM playlists ORDER BY created_at",
    )?;
    let rows = pl.query_map([], |r| {
        Ok((
            r.get::<_, ProviderId>(1)?,
            PlaylistView {
                id: r.get(0)?,
                name: r.get(2)?,
                epg_url: r.get(3)?,
                last_sync_at: r.get(4)?,
                sync_status: r.get(5)?,
                sync_error: r.get(6)?,
                stats: serde_json::from_str(&r.get::<_, String>(7)?).unwrap_or(Value::Null),
                epg_status: r.get(8)?,
                epg_synced_at: r.get(9)?,
                epg_error: r.get(10)?,
                epg_stats: serde_json::from_str(&r.get::<_, String>(11)?).unwrap_or(Value::Null),
                epg_offset_min: r.get(12)?,
            },
        ))
    })?;
    for row in rows {
        let (provider, playlist) = row?;
        if let Some(p) = providers.iter_mut().find(|p| p.id == provider) {
            p.playlists.push(playlist);
        }
    }
    Ok(providers)
}

/// Records the outcome of a sync that did not go through `replace_playlist`.
pub fn mark_sync(conn: &Connection, playlist: &PlaylistId, status: &str, error: Option<&str>) -> AppResult<()> {
    conn.execute(
        "UPDATE playlists SET sync_status = ?2, sync_error = ?3, last_sync_at = CASE WHEN ?2 = 'syncing' THEN last_sync_at ELSE unixepoch() END
         WHERE id = ?1",
        params![playlist, status, error.map(crate::logging::redact)],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;
    use serde_json::json;

    fn input(name: &str) -> ProviderInput {
        ProviderInput {
            kind: ProviderKind::Xtream,
            name: name.into(),
            config: json!({"server": "http://example.test:8080", "username": "alice"}),
            secret: Some(json!({"password": "s3cret"})),
        }
    }

    #[test]
    fn secrets_go_to_the_vault_not_the_database() {
        let db = Database::open_in_memory().unwrap();
        let vault = MemoryVault::default();
        let p = db.with_conn(|c| create(c, &vault, &input("Home"))).unwrap();
        assert!(p.has_secret);
        let stored: String = db.with_conn(|c| Ok(c.query_row("SELECT config FROM providers", [], |r| r.get(0))?)).unwrap();
        assert!(!stored.contains("s3cret"));
        assert_eq!(db.with_conn(|c| secret(c, &vault, &p.id)).unwrap().unwrap()["password"], "s3cret");
    }

    /// Logins of A (in the library), B (only in a backup), C (gone everywhere),
    /// and others that are not sources' logins.
    fn with_leftovers(vault: &dyn SecretVault, dir: &std::path::Path) -> (Database, [ProviderId; 3]) {
        let db = Database::open(&dir.join("tunr.db")).unwrap();
        let [a, b, c] = ["A", "B", "C"].map(|n| db.with_conn(|conn| create(conn, vault, &input(n))).unwrap().id);
        let gone = |id: &ProviderId| db.with_conn(|conn| Ok(conn.execute("DELETE FROM providers WHERE id = ?1", [id])?)).unwrap();
        gone(&c);
        db.with_conn(|conn| crate::backup::create(conn, dir)).unwrap();
        gone(&b);
        (db, [a, b, c])
    }

    #[test]
    fn logins_of_sources_that_are_gone_everywhere_are_forgotten() {
        let dir = tempfile::tempdir().unwrap();
        let vault = MemoryVault::default();
        let (db, [a, b, c]) = with_leftovers(&vault, dir.path());
        for other in ["metadata:tmdb-api-key", "parental:pin", "provider:not-an-id"] {
            vault.put(other, "x").unwrap();
        }
        let has = |id: &ProviderId| vault.get(&account(id)).unwrap().is_some();
        assert_eq!(db.with_conn(|conn| forget_unused_logins(conn, &vault, dir.path())).unwrap(), 1);
        assert!(has(&a) && has(&b) && !has(&c), "kept for the library and for a backup");
        for other in ["metadata:tmdb-api-key", "parental:pin", "provider:not-an-id"] {
            assert!(vault.get(other).unwrap().is_some(), "{other} is not a source's login");
        }
        // Once the backup is deleted, nothing needs B's.
        let backup = crate::backup::list(dir.path()).remove(0);
        // A copy made before an upgrade counts as well.
        std::fs::copy(crate::backup::dir(dir.path()).join(&backup.name), dir.path().join("tunr.pre-v3.bak")).unwrap();
        crate::backup::delete(dir.path(), &backup.name).unwrap();
        assert_eq!(db.with_conn(|conn| forget_unused_logins(conn, &vault, dir.path())).unwrap(), 0);
        std::fs::remove_file(dir.path().join("tunr.pre-v3.bak")).unwrap();
        assert_eq!(db.with_conn(|conn| forget_unused_logins(conn, &vault, dir.path())).unwrap(), 1);
        assert!(has(&a) && !has(&b));
    }

    #[test]
    fn logins_are_all_kept_when_in_doubt() {
        let dir = tempfile::tempdir().unwrap();
        let vault = MemoryVault::default();
        let (db, ids) = with_leftovers(&vault, dir.path());
        let all_kept = || ids.iter().all(|id| vault.get(&account(id)).unwrap().is_some());
        // A backup that cannot be read may need any of them.
        let bad = crate::backup::dir(dir.path()).join("tunr-backup-20260101-000000.db");
        std::fs::write(&bad, "damaged").unwrap();
        assert!(db.with_conn(|conn| forget_unused_logins(conn, &vault, dir.path())).is_err());
        assert!(all_kept());
        std::fs::remove_file(&bad).unwrap();
        // So may a library that was put aside for an empty one.
        db.with_conn(|conn| Ok(conn.execute("DELETE FROM providers", [])?)).unwrap();
        assert_eq!(db.with_conn(|conn| forget_unused_logins(conn, &vault, dir.path())).unwrap(), 0);
        assert!(all_kept());
    }

    /// The real credential store, under a service name of its own.
    #[test]
    #[ignore = "uses the OS credential store"]
    fn unused_logins_are_forgotten_in_the_os_vault() {
        let dir = tempfile::tempdir().unwrap();
        let vault = SecretStore::new("app.tunr.player.test");
        let app = SecretStore::default();
        let apps_before = app.accounts(ACCOUNT).unwrap();
        let (db, [a, b, c]) = with_leftovers(&vault, dir.path());
        let forgotten = db.with_conn(|conn| forget_unused_logins(conn, &vault, dir.path()));
        let left: Vec<bool> = [&a, &b, &c].iter().map(|id| vault.get(&account(id)).unwrap().is_some()).collect();
        for id in [&a, &b, &c] {
            vault.delete(&account(id)).unwrap();
        }
        assert_eq!((forgotten.unwrap(), left), (1, vec![true, true, false]));
        assert_eq!(app.accounts(ACCOUNT).unwrap(), apps_before, "the app's own logins are untouched");
    }

    #[test]
    fn rejects_secrets_in_config() {
        let db = Database::open_in_memory().unwrap();
        let vault = MemoryVault::default();
        let mut bad = input("x");
        bad.config = json!({"server": "http://h", "password": "p"});
        assert!(matches!(db.with_conn(|c| create(c, &vault, &bad)), Err(AppError::InvalidInput(_))));
        bad.config = json!({"url": "http://h/get.php?username=a&password=b"});
        assert!(matches!(db.with_conn(|c| create(c, &vault, &bad)), Err(AppError::InvalidInput(_))));
        bad.config = json!({"url": "http://user:pw@h/list.m3u"});
        assert!(matches!(db.with_conn(|c| create(c, &vault, &bad)), Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn exactly_one_default_and_promotion() {
        let db = Database::open_in_memory().unwrap();
        let vault = MemoryVault::default();
        let a = db.with_conn(|c| create(c, &vault, &input("A"))).unwrap();
        let b = db.with_conn(|c| create(c, &vault, &input("B"))).unwrap();
        assert!(a.is_default && !b.is_default, "first connection becomes the default");
        db.with_conn(|c| set_default(c, &b.id)).unwrap();
        let all = db.with_conn(|c| list(c)).unwrap();
        assert_eq!(all.iter().filter(|p| p.is_default).count(), 1);
        assert!(all.iter().find(|p| p.id == b.id).unwrap().is_default);
        // Disabling the default hands it to the next enabled connection.
        db.with_conn(|c| set_enabled(c, &b.id, false)).unwrap();
        assert!(db.with_conn(|c| get(c, &a.id)).unwrap().is_default);
        assert!(matches!(db.with_conn(|c| set_default(c, &b.id)), Err(AppError::InvalidInput(_))));
        // Removing it promotes too, and deletes the secret.
        db.with_conn(|c| remove(c, &vault, &a.id)).unwrap();
        assert!(vault.get(&account(&a.id)).unwrap().is_none());
        assert_eq!(db.with_conn(|c| list(c)).unwrap().len(), 1);
    }

    #[test]
    fn update_keeps_secret_when_omitted_and_kind_is_fixed() {
        let db = Database::open_in_memory().unwrap();
        let vault = MemoryVault::default();
        let p = db.with_conn(|c| create(c, &vault, &input("A"))).unwrap();
        let mut edit = input("Renamed");
        edit.secret = None;
        let updated = db.with_conn(|c| update(c, &vault, &p.id, &edit)).unwrap();
        assert_eq!(updated.name, "Renamed");
        assert!(updated.has_secret);
        assert_eq!(db.with_conn(|c| secret(c, &vault, &p.id)).unwrap().unwrap()["password"], "s3cret");
        edit.kind = ProviderKind::M3u;
        assert!(db.with_conn(|c| update(c, &vault, &p.id, &edit)).is_err());
    }
}
