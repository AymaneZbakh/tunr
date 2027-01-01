//! SQLite access and versioned migrations.
//!
//! Migrations are SQL files compiled into the binary and applied in order,
//! each inside its own transaction. `PRAGMA user_version` records the
//! applied schema version. A database newer than the build is refused
//! rather than silently used.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rusqlite::Connection;

use crate::error::{AppError, AppResult};

pub struct Migration {
    pub version: u32,
    pub name: &'static str,
    pub sql: &'static str,
}

pub const MIGRATIONS: &[Migration] = &[
    Migration { version: 1, name: "init", sql: include_str!("../migrations/0001_init.sql") },
    Migration { version: 2, name: "catalog", sql: include_str!("../migrations/0002_catalog.sql") },
    Migration { version: 3, name: "generations", sql: include_str!("../migrations/0003_generations.sql") },
    Migration { version: 4, name: "search_rowids", sql: include_str!("../migrations/0004_search_rowids.sql") },
    Migration { version: 5, name: "library", sql: include_str!("../migrations/0005_library.sql") },
    Migration { version: 6, name: "live", sql: include_str!("../migrations/0006_live.sql") },
    Migration { version: 7, name: "media", sql: include_str!("../migrations/0007_media.sql") },
    Migration { version: 8, name: "metadata", sql: include_str!("../migrations/0008_metadata.sql") },
    Migration { version: 9, name: "personal", sql: include_str!("../migrations/0009_personal.sql") },
    Migration { version: 10, name: "media", sql: include_str!("../migrations/0010_media.sql") },
    Migration { version: 11, name: "search_deferral", sql: include_str!("../migrations/0011_search_deferral.sql") },
    Migration { version: 12, name: "search_deferral_repair", sql: include_str!("../migrations/0012_search_deferral_repair.sql") },
    Migration { version: 13, name: "provider_removal", sql: include_str!("../migrations/0013_provider_removal.sql") },
    Migration { version: 14, name: "output_formats", sql: include_str!("../migrations/0014_output_formats.sql") },
    Migration { version: 15, name: "content_fingerprints", sql: include_str!("../migrations/0015_content_fingerprints.sql") },
    Migration { version: 16, name: "parental_lock", sql: include_str!("../migrations/0016_parental_lock.sql") },
    Migration { version: 17, name: "group_kinds", sql: include_str!("../migrations/0017_group_kinds.sql") },
    Migration { version: 18, name: "pin_attempts", sql: include_str!("../migrations/0018_pin_attempts.sql") },
    Migration { version: 19, name: "episode_listing", sql: include_str!("../migrations/0019_episode_listing.sql") },
    Migration { version: 20, name: "played_version", sql: include_str!("../migrations/0020_played_version.sql") },
    Migration { version: 21, name: "search_unchanged_titles", sql: include_str!("../migrations/0021_search_unchanged_titles.sql") },
    Migration { version: 22, name: "download_language", sql: include_str!("../migrations/0022_download_language.sql") },
];

/// Read-only connections for UI queries (WAL lets them read while imports write).
const READERS: usize = 3;

struct ReaderPool {
    conns: Vec<Mutex<Connection>>,
    next: AtomicUsize,
}

/// Shared handle to the application database. Cheap to clone.
///
/// * `call` / `with_conn`: the writer connection (short writes, user actions).
/// * `read` / `with_reader`: a pool of read-only connections, so screens keep
///   loading while a long import writes through `import_connection`.
#[derive(Clone)]
pub struct Database {
    conn: Arc<Mutex<Connection>>,
    readers: Option<Arc<ReaderPool>>,
    path: Option<PathBuf>,
}

impl Database {
    pub fn open(path: &Path) -> AppResult<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut conn = Connection::open(path)?;
        // Refuse a newer/foreign schema before any PRAGMA that could write to the file.
        let current = ensure_supported(&conn, MIGRATIONS)?;
        configure(&conn, true)?;
        let latest = MIGRATIONS.last().map_or(0, |m| m.version);
        if current > 0 && current < latest {
            backup_before_migration(&conn, path, latest)?;
        }
        migrate(&mut conn, MIGRATIONS)?;
        let conns = (0..READERS)
            .map(|_| {
                let r = Connection::open(path)?;
                configure(&r, true)?;
                r.pragma_update(None, "query_only", true)?;
                Ok(Mutex::new(r))
            })
            .collect::<AppResult<Vec<_>>>()?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            readers: Some(Arc::new(ReaderPool { conns, next: AtomicUsize::new(0) })),
            path: Some(path.to_owned()),
        })
    }

    pub fn open_in_memory() -> AppResult<Self> {
        let mut conn = Connection::open_in_memory()?;
        configure(&conn, false)?;
        migrate(&mut conn, MIGRATIONS)?;
        // In-memory databases can't be shared across connections: reads use the writer.
        Ok(Self { conn: Arc::new(Mutex::new(conn)), readers: None, path: None })
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    /// Runs `f` with exclusive access to the connection on the current thread.
    pub fn with_conn<T>(&self, f: impl FnOnce(&mut Connection) -> AppResult<T>) -> AppResult<T> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| AppError::Internal("database mutex poisoned".into()))?;
        f(&mut guard)
    }

    /// Runs `f` on the blocking thread pool so database work never stalls
    /// the async runtime or the UI thread.
    pub async fn call<T, F>(&self, f: F) -> AppResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&mut Connection) -> AppResult<T> + Send + 'static,
    {
        let db = self.clone();
        tauri::async_runtime::spawn_blocking(move || db.with_conn(f))
            .await
            .map_err(|e| AppError::Internal(format!("database task failed: {e}")))?
    }

    /// Runs a read-only query on a pooled reader connection.
    pub fn with_reader<T>(&self, f: impl FnOnce(&Connection) -> AppResult<T>) -> AppResult<T> {
        let Some(pool) = &self.readers else {
            return self.with_conn(|c| f(c));
        };
        // Prefer an idle reader; otherwise wait on the next one in turn.
        for c in &pool.conns {
            if let Ok(guard) = c.try_lock() {
                return f(&guard);
            }
        }
        let i = pool.next.fetch_add(1, Ordering::Relaxed) % pool.conns.len();
        let guard = pool.conns[i].lock().map_err(|_| AppError::Internal("database reader poisoned".into()))?;
        f(&guard)
    }

    /// `with_reader` on the blocking pool.
    pub async fn read<T, F>(&self, f: F) -> AppResult<T>
    where
        T: Send + 'static,
        F: FnOnce(&Connection) -> AppResult<T> + Send + 'static,
    {
        let db = self.clone();
        tauri::async_runtime::spawn_blocking(move || db.with_reader(f))
            .await
            .map_err(|e| AppError::Internal(format!("database task failed: {e}")))?
    }

    /// A dedicated connection for a long import, so its batch transactions never
    /// hold the shared writer. `None` for in-memory databases (use `with_conn`).
    pub fn import_connection(&self) -> AppResult<Option<Connection>> {
        let Some(path) = &self.path else { return Ok(None) };
        let c = Connection::open(path)?;
        configure(&c, true)?;
        // Larger page cache for bulk writes (negative = KiB).
        c.pragma_update(None, "cache_size", -65536)?;
        c.pragma_update(None, "temp_store", "MEMORY")?;
        // Copy the log into the database every 64 MB instead of every 4 MB: batches
        // keep changing the same index pages, which were rewritten and synced
        // to disk after each one.
        c.pragma_update(None, "wal_autocheckpoint", 16384)?;
        Ok(Some(c))
    }
}

fn configure(conn: &Connection, on_disk: bool) -> AppResult<()> {
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "foreign_keys", true)?;
    if on_disk {
        let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |r| r.get(0))?;
        if !mode.eq_ignore_ascii_case("wal") {
            tracing::warn!(mode, "could not enable WAL journal mode");
        }
        conn.pragma_update(None, "synchronous", "NORMAL")?;
    }
    Ok(())
}

pub fn schema_version(conn: &Connection) -> AppResult<u32> {
    Ok(conn.query_row("PRAGMA user_version", [], |r| r.get(0))?)
}

/// Returns the current schema version, or an error if it is newer than `migrations` know.
fn ensure_supported(conn: &Connection, migrations: &[Migration]) -> AppResult<u32> {
    let current = schema_version(conn)?;
    let latest = migrations.last().map_or(0, |m| m.version);
    if current > latest {
        return Err(AppError::Migration(format!(
            "database schema v{current} is newer than this build supports (v{latest}); refusing to open it"
        )));
    }
    Ok(current)
}

/// Applies every migration newer than the current schema version.
/// Returns the resulting schema version.
pub fn migrate(conn: &mut Connection, migrations: &[Migration]) -> AppResult<u32> {
    if migrations.windows(2).any(|w| w[0].version >= w[1].version) {
        return Err(AppError::Migration("migrations are not strictly ordered".into()));
    }
    let current = ensure_supported(conn, migrations)?;
    for m in migrations.iter().filter(|m| m.version > current) {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        tx.execute_batch(m.sql)
            .map_err(|e| AppError::Migration(format!("{:04}_{} failed: {e}", m.version, m.name)))?;
        // A migration that leaves dangling references is rolled back, not committed.
        let violations = foreign_key_violations(&tx)?;
        if !violations.is_empty() {
            return Err(AppError::Migration(format!(
                "{:04}_{} left {} foreign-key violation(s), e.g. {}",
                m.version,
                m.name,
                violations.len(),
                violations[0]
            )));
        }
        tx.pragma_update(None, "user_version", m.version)?;
        tx.commit()?;
        tracing::info!(version = m.version, name = m.name, "applied migration");
    }
    schema_version(conn)
}

/// Copies the database (consistent snapshot) next to itself before an upgrade.
fn backup_before_migration(conn: &Connection, path: &Path, target: u32) -> AppResult<PathBuf> {
    let backup = path.with_extension(format!("pre-v{target}.bak"));
    if backup.exists() {
        std::fs::remove_file(&backup)?;
    }
    conn.execute("VACUUM INTO ?1", [backup.to_string_lossy()])?;
    tracing::info!(target, "backed up database before migration");
    remove_older_backups(path, &backup);
    Ok(backup)
}

/// Each backup is a full copy of the library (hundreds of MB for a large
/// one): once the new backup exists, older ones are removed. Only files this
/// function's naming produces (`<name>.pre-v<N>.bak` next to the database).
fn remove_older_backups(path: &Path, keep: &Path) {
    let (Some(dir), Some(stem)) = (path.parent(), path.file_stem().and_then(|s| s.to_str())) else { return };
    let prefix = format!("{stem}.pre-v");
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let ours = name.strip_prefix(&prefix).and_then(|rest| rest.strip_suffix(".bak")).is_some_and(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit()));
        if ours && p != keep && p.is_file() {
            match std::fs::remove_file(&p) {
                Ok(()) => tracing::info!(file = %name, "removed an older migration backup"),
                Err(e) => tracing::warn!(file = %name, "could not remove an older migration backup: {e}"),
            }
        }
    }
}

fn foreign_key_violations(conn: &Connection) -> AppResult<Vec<String>> {
    let mut stmt = conn.prepare("PRAGMA foreign_key_check")?;
    let rows = stmt.query_map([], |r| {
        Ok(format!("{} row {} → {}", r.get::<_, String>(0)?, r.get::<_, Option<i64>>(1)?.unwrap_or(-1), r.get::<_, String>(2)?))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Result of a full database health check.
#[derive(Debug, Clone, serde::Serialize, ts_rs::TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct IntegrityReport {
    pub ok: bool,
    pub schema_version: u32,
    /// `PRAGMA integrity_check` output ("ok" when healthy).
    pub integrity: Vec<String>,
    pub foreign_key_violations: Vec<String>,
    pub search_index_ok: bool,
    /// Search entries pointing at items that no longer exist.
    pub search_index_orphans: u32,
    #[ts(type = "number")]
    pub size_bytes: i64,
}

/// Structural, referential and search-index checks. Read-only.
pub fn integrity_check(conn: &Connection) -> AppResult<IntegrityReport> {
    let mut stmt = conn.prepare("PRAGMA integrity_check")?;
    let integrity: Vec<String> = stmt.query_map([], |r| r.get(0))?.collect::<Result<_, _>>()?;
    let fk = foreign_key_violations(conn)?;
    // FTS5's own consistency check raises an error when the index is damaged.
    let search_index_ok = conn.execute("INSERT INTO search_index(search_index) VALUES ('integrity-check')", []).is_ok();
    let search_index_orphans: u32 = conn.query_row(
        "SELECT count(*) FROM search_index s WHERE
            (s.kind = 'channel' AND NOT EXISTS (SELECT 1 FROM channels c WHERE c.id = s.item_id)) OR
            (s.kind = 'movie'   AND NOT EXISTS (SELECT 1 FROM movies m   WHERE m.id = s.item_id)) OR
            (s.kind = 'series'  AND NOT EXISTS (SELECT 1 FROM series x   WHERE x.id = s.item_id))",
        [],
        |r| r.get(0),
    )?;
    let size_bytes: i64 =
        conn.query_row("SELECT page_count * page_size FROM pragma_page_count, pragma_page_size", [], |r| r.get(0))?;
    let ok = integrity == ["ok"] && fk.is_empty() && search_index_ok && search_index_orphans == 0;
    Ok(IntegrityReport {
        ok,
        schema_version: schema_version(conn)?,
        integrity,
        foreign_key_violations: fk,
        search_index_ok,
        search_index_orphans,
        size_bytes,
    })
}

/// Rebuilds the search index from the normalized tables (repair path).
pub fn rebuild_search_index(conn: &mut Connection) -> AppResult<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    tx.execute_batch(
        "DELETE FROM search_index;
         INSERT INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 1, name, 'channel', id FROM channels;
         INSERT INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 2, title, 'movie', id FROM movies;
         INSERT INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 3, title, 'series', id FROM series;
         DELETE FROM episode_search;
         INSERT INTO episode_search (rowid, title) SELECT id, title FROM episodes;
         INSERT INTO program_search (program_search) VALUES ('rebuild');
         -- Everything is indexed now: nothing is left for a bulk pass, unless
         -- an import is still writing.
         DELETE FROM search_deferred WHERE NOT EXISTS (SELECT 1 FROM playlists WHERE import_state = 'importing');",
    )?;
    tx.commit()?;
    Ok(())
}

pub fn sqlite_version(conn: &Connection) -> AppResult<String> {
    Ok(conn.query_row("SELECT sqlite_version()", [], |r| r.get(0))?)
}

pub fn fts5_available(conn: &Connection) -> AppResult<bool> {
    let used: i64 = conn.query_row("SELECT sqlite_compileoption_used('ENABLE_FTS5')", [], |r| r.get(0))?;
    Ok(used == 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FNV-1a over the migration text, ignoring CR so a CRLF checkout hashes the same.
    fn fingerprint(sql: &str) -> u64 {
        sql.bytes().filter(|&b| b != b'\r').fold(0xcbf2_9ce4_8422_2325, |h, b| (h ^ u64::from(b)).wrapping_mul(0x0100_0000_01b3))
    }

    /// A migration that has run on a real database must never change: databases
    /// that already took it would silently differ from new ones (0012 exists to
    /// repair exactly that). Change the schema with a new migration instead, and
    /// add its fingerprint here.
    #[test]
    fn shipped_migrations_are_frozen() {
        const FROZEN: &[(u32, u64)] = &[
            (1, 0x8925_a21e_79fb_4a00),
            (2, 0x7bbc_d0e4_d0a4_0204),
            (3, 0x8ab3_6349_ac29_18c2),
            (4, 0xd740_002e_948c_95c5),
            (5, 0x42d8_68f9_984c_8450),
            (6, 0xdfb9_1712_b381_4b2b),
            (7, 0x309c_4a27_3fad_ace2),
            (8, 0x9967_d2d6_0750_631c),
            (9, 0x8f53_e24b_139b_77cd),
            (10, 0x42e3_9623_736e_89a4),
            (11, 0x152b_f8fa_ae45_4e67),
            (12, 0x08c1_3e57_cdef_740c),
            (13, 0x32d7_2a57_127b_8a6a),
            (14, 0x437d_516c_96a7_e4ff),
            (15, 0x04c2_fd3b_1807_976e),
            (16, 0xc7ef_06ec_3890_da5e),
            (17, 0x30ec_a619_ef2b_eed1),
            (18, 0x6083_c9e3_0fc8_a334),
            (19, 0x4643_6998_12d8_034d),
            (20, 0x6b46_5f0a_c5a4_5091),
            (21, 0x0bf8_8d6a_f714_a814),
            (22, 0x7197_db4e_45a9_eb18),
        ];
        for (i, m) in MIGRATIONS.iter().enumerate() {
            assert_eq!(m.version as usize, i + 1, "migration versions must be contiguous");
            let Some(&(_, want)) = FROZEN.iter().find(|(v, _)| *v == m.version) else {
                panic!("migration {} ({}) has no frozen fingerprint: add ({}, {:#018x})", m.version, m.name, m.version, fingerprint(m.sql));
            };
            assert_eq!(fingerprint(m.sql), want, "migration {} ({}) was edited after shipping; add a new migration instead", m.version, m.name);
        }
    }

    #[test]
    fn a_new_migration_backup_replaces_older_ones_only() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tunr.db");
        for name in ["tunr.pre-v8.bak", "tunr.pre-v9.bak", "tunr.pre-vx.bak", "other.pre-v9.bak", "tunr.db.bak", "notes.txt"] {
            std::fs::write(dir.path().join(name), b"x").unwrap();
        }
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch("CREATE TABLE t(x)").unwrap();
        let backup = backup_before_migration(&conn, &path, 10).unwrap();
        assert!(backup.ends_with("tunr.pre-v10.bak") && backup.exists());
        let mut left: Vec<String> = std::fs::read_dir(dir.path()).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        // Older backups of this database go; anything else stays.
        assert_eq!(left, ["notes.txt", "other.pre-v9.bak", "tunr.db", "tunr.db.bak", "tunr.pre-v10.bak", "tunr.pre-vx.bak"]);
    }

    #[test]
    fn migrates_fresh_database_to_latest() {
        let db = Database::open_in_memory().unwrap();
        let v = db.with_conn(|c| schema_version(c)).unwrap();
        assert_eq!(v, MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn migration_is_idempotent_on_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t.db");
        drop(Database::open(&path).unwrap());
        let db = Database::open(&path).unwrap();
        assert_eq!(db.with_conn(|c| schema_version(c)).unwrap(), MIGRATIONS.last().unwrap().version);
    }

    #[test]
    fn refuses_database_from_newer_build() {
        let mut conn = Connection::open_in_memory().unwrap();
        conn.pragma_update(None, "user_version", 999).unwrap();
        let err = migrate(&mut conn, MIGRATIONS).unwrap_err();
        assert!(matches!(err, AppError::Migration(_)));
    }

    #[test]
    fn open_leaves_newer_database_file_untouched() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("foreign.db");
        {
            let c = Connection::open(&path).unwrap();
            c.pragma_update(None, "user_version", 99).unwrap();
        }
        assert!(matches!(Database::open(&path), Err(AppError::Migration(_))));
        let c = Connection::open(&path).unwrap();
        let mode: String = c.query_row("PRAGMA journal_mode", [], |r| r.get(0)).unwrap();
        assert_eq!(mode, "delete", "open() switched a foreign database to WAL");
        assert_eq!(schema_version(&c).unwrap(), 99);
    }

    #[test]
    fn repairs_search_deferral_from_the_early_draft() {
        // A database that took the draft of migration 11, without `episodes_after`.
        let mut conn = Connection::open_in_memory().unwrap();
        migrate(&mut conn, &MIGRATIONS[..10]).unwrap();
        let draft = MIGRATIONS[10].sql.replace(",\n    episodes_after  INTEGER NOT NULL", "");
        assert!(!draft.contains("episodes_after"));
        conn.execute_batch(&draft).unwrap();
        conn.pragma_update(None, "user_version", 11).unwrap();
        conn.execute_batch("INSERT INTO search_deferred VALUES (1, 5, 6, 7)").unwrap();

        migrate(&mut conn, MIGRATIONS).unwrap();
        let row: (i64, i64, i64, i64) = conn
            .query_row("SELECT channels_after, movies_after, series_after, episodes_after FROM search_deferred", [], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .unwrap();
        assert_eq!(row, (5, 6, 7, 0));
        // The insert triggers still read the rebuilt table.
        conn.execute_batch("DELETE FROM search_deferred").unwrap();
        let n: i64 = conn.query_row("SELECT count(*) FROM sqlite_master WHERE type = 'trigger' AND sql LIKE '%search_deferred%'", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 4);
    }

    #[test]
    fn failed_migration_rolls_back() {
        const BAD: &[Migration] = &[
            Migration { version: 1, name: "ok", sql: "CREATE TABLE a(x INTEGER);" },
            Migration { version: 2, name: "bad", sql: "CREATE TABLE b(x INTEGER); THIS IS NOT SQL;" },
        ];
        let mut conn = Connection::open_in_memory().unwrap();
        assert!(migrate(&mut conn, BAD).is_err());
        assert_eq!(schema_version(&conn).unwrap(), 1);
        let b_exists: i64 = conn
            .query_row("SELECT count(*) FROM sqlite_master WHERE name = 'b'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(b_exists, 0, "partial migration was not rolled back");
    }

    #[test]
    fn fts5_is_compiled_in() {
        let db = Database::open_in_memory().unwrap();
        assert!(db.with_conn(|c| fts5_available(c)).unwrap());
        db.with_conn(|c| {
            c.execute_batch(
                "CREATE VIRTUAL TABLE temp.probe USING fts5(title);
                 INSERT INTO temp.probe(title) VALUES ('Nature Documentary HD');",
            )?;
            let n: i64 = c.query_row("SELECT count(*) FROM temp.probe WHERE probe MATCH 'documentary'", [], |r| r.get(0))?;
            assert_eq!(n, 1);
            Ok(())
        })
        .unwrap();
    }
}
