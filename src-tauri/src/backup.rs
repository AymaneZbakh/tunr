//! Backups of the library database, and restoring one.
//!
//! A backup is a consistent copy of the whole database (`VACUUM INTO`):
//! sources, catalog, favourites and folders, watch progress, history, guide
//! mappings, reminders and settings. Passwords are not in the database (they
//! live in the system credential vault), so a backup never holds them; a
//! backup restored on another computer asks for them again.
//!
//! Restoring replaces the live database, which cannot happen under open
//! connections: the chosen backup is checked and staged next to the database,
//! and swapped in at the next start, before anything opens it. The database
//! it replaces is kept as a backup of its own, so a restore can be undone.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use ts_rs::TS;

use crate::error::{AppError, AppResult};

const PREFIX: &str = "tunr-backup-";
const BEFORE_RESTORE: &str = "tunr-before-restore-";
const PENDING: &str = "restore-pending.db";

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct BackupInfo {
    /// File name, which is also how a backup is named to restore or delete it.
    pub name: String,
    #[ts(type = "number")]
    pub bytes: u64,
    /// Unix seconds.
    #[ts(type = "number")]
    pub created_at: i64,
    /// Made automatically, from the library a restore replaced.
    pub before_restore: bool,
}

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join("backups")
}

/// Copies the library into a new backup file.
pub fn create(conn: &Connection, data_dir: &Path) -> AppResult<BackupInfo> {
    let dir = dir(data_dir);
    std::fs::create_dir_all(&dir)?;
    let stamp: String = conn.query_row("SELECT strftime('%Y%m%d-%H%M%S', 'now', 'localtime')", [], |r| r.get(0))?;
    let mut path = dir.join(format!("{PREFIX}{stamp}.db"));
    let mut n = 1;
    while path.exists() {
        n += 1;
        path = dir.join(format!("{PREFIX}{stamp}-{n}.db"));
    }
    // Written under a temporary name: a half-written file is never listed.
    let part = path.with_extension("part");
    let _ = std::fs::remove_file(&part);
    if let Err(e) = conn.execute("VACUUM INTO ?1", [part.to_string_lossy()]) {
        let _ = std::fs::remove_file(&part);
        return Err(e.into());
    }
    std::fs::rename(&part, &path)?;
    tracing::info!(file = %path.file_name().unwrap_or_default().to_string_lossy(), "library backed up");
    info(&path).ok_or_else(|| AppError::Internal("the backup could not be read back".into()))
}

/// Backups, newest first.
pub fn list(data_dir: &Path) -> Vec<BackupInfo> {
    let Ok(entries) = std::fs::read_dir(dir(data_dir)) else { return Vec::new() };
    let mut out: Vec<BackupInfo> = entries.flatten().filter_map(|e| info(&e.path())).collect();
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at).then_with(|| b.name.cmp(&a.name)));
    out
}

fn info(path: &Path) -> Option<BackupInfo> {
    let name = path.file_name()?.to_str()?.to_owned();
    if !is_backup_name(&name) {
        return None;
    }
    let meta = std::fs::metadata(path).ok().filter(std::fs::Metadata::is_file)?;
    let created_at = meta.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    Some(BackupInfo { before_restore: name.starts_with(BEFORE_RESTORE), name, bytes: meta.len(), created_at })
}

/// Only names this module produces: a plain file name, no path.
fn is_backup_name(name: &str) -> bool {
    let stem = name.strip_suffix(".db").and_then(|s| s.strip_prefix(PREFIX).or_else(|| s.strip_prefix(BEFORE_RESTORE)));
    stem.is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit() || b == b'-'))
}

fn resolve(data_dir: &Path, name: &str) -> AppResult<PathBuf> {
    if !is_backup_name(name) {
        return Err(AppError::InvalidInput("not a TUNR backup".into()));
    }
    let path = dir(data_dir).join(name);
    if !path.is_file() {
        return Err(AppError::InvalidInput("this backup no longer exists".into()));
    }
    Ok(path)
}

pub fn delete(data_dir: &Path, name: &str) -> AppResult<()> {
    std::fs::remove_file(resolve(data_dir, name)?)?;
    Ok(())
}

/// The sources in every copy of the library that could be put back: backups,
/// and the copies kept next to the library (before an upgrade, a restore
/// waiting for the next start). Fails if any of them cannot be read.
pub fn kept_source_ids(data_dir: &Path) -> AppResult<std::collections::HashSet<String>> {
    let mut ids = std::collections::HashSet::new();
    for (dir, live) in [(dir(data_dir), false), (data_dir.to_path_buf(), true)] {
        if !dir.exists() {
            continue;
        }
        for entry in std::fs::read_dir(&dir)? {
            let path = entry?.path();
            let name = path.file_name().unwrap_or_default().to_string_lossy().to_ascii_lowercase();
            let copy = name.ends_with(".bak") || name.ends_with(".db");
            if !path.is_file() || !copy || (live && name == "tunr.db") {
                continue;
            }
            // Nothing writes to these files: read as they are, without the
            // side files a database that was once live would get.
            let uri = format!("file:///{}?immutable=1", path.to_string_lossy().replace('\\', "/").replace('%', "%25").replace('?', "%3f").replace('#', "%23"));
            let flags = OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI;
            let conn = Connection::open_with_flags(uri, flags)?;
            let mut stmt = conn.prepare("SELECT id FROM providers")?;
            for id in stmt.query_map([], |r| r.get::<_, String>(0))? {
                ids.insert(id?);
            }
        }
    }
    Ok(ids)
}

/// Checks that `path` is a sound TUNR database this build can open.
pub fn check(path: &Path) -> AppResult<()> {
    let bad = |why: &str| AppError::InvalidInput(format!("this backup cannot be restored: {why}"));
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX)
        .map_err(|_| bad("it is not a database"))?;
    let version = crate::db::schema_version(&conn).map_err(|_| bad("it is not a database"))?;
    let latest = crate::db::MIGRATIONS.last().map_or(0, |m| m.version);
    if version == 0 {
        return Err(bad("it is not a TUNR library"));
    }
    if version > latest {
        return Err(bad("it was made by a newer version of TUNR"));
    }
    let tables: i64 = conn
        .query_row("SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('providers', 'playlists', 'favorites', 'settings')", [], |r| r.get(0))
        .map_err(|_| bad("it is not a database"))?;
    if tables != 4 {
        return Err(bad("it is not a TUNR library"));
    }
    let verdict: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0)).map_err(|_| bad("it is damaged"))?;
    if verdict != "ok" {
        return Err(bad("it is damaged"));
    }
    Ok(())
}

/// Checks a backup and stages it to replace the library at the next start.
pub fn stage_restore(data_dir: &Path, name: &str) -> AppResult<()> {
    let source = resolve(data_dir, name)?;
    check(&source)?;
    let pending = data_dir.join(PENDING);
    let part = pending.with_extension("part");
    std::fs::copy(&source, &part)?;
    std::fs::rename(&part, &pending)?;
    tracing::info!(backup = name, "restore staged for the next start");
    Ok(())
}

/// At startup, before the database is opened: swaps in a staged restore.
/// The library it replaces becomes a "before restore" backup. Returns
/// whether a restore was applied. A staged file that fails its check is
/// dropped and the library is left as it was.
pub fn apply_pending(data_dir: &Path, db_path: &Path) -> AppResult<bool> {
    let pending = data_dir.join(PENDING);
    if !pending.is_file() {
        return Ok(false);
    }
    if let Err(e) = check(&pending) {
        tracing::warn!("discarded a staged restore: {e}");
        std::fs::remove_file(&pending)?;
        return Ok(false);
    }
    if db_path.exists() {
        // Fold the write-ahead log into the file so the copy kept is complete.
        Connection::open(db_path)?.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        let dir = dir(data_dir);
        std::fs::create_dir_all(&dir)?;
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        std::fs::rename(db_path, dir.join(format!("{BEFORE_RESTORE}{secs}.db")))?;
    }
    for side in ["-wal", "-shm"] {
        let mut p = db_path.as_os_str().to_owned();
        p.push(side);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
    std::fs::rename(&pending, db_path)?;
    tracing::info!("restored the library from a backup");
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    fn favorites(db: &Database) -> Vec<String> {
        db.with_conn(|c| {
            let mut s = c.prepare("SELECT ch.name FROM favorites f JOIN channels ch ON ch.id = f.channel_id ORDER BY ch.name")?;
            let rows = s.query_map([], |r| r.get(0))?.collect::<Result<Vec<String>, _>>()?;
            Ok(rows)
        })
        .unwrap()
    }

    fn seed(db: &Database, name: &str) {
        db.with_conn(|c| {
            c.execute("INSERT INTO channels (identity_key, name) VALUES (lower(?1), ?1)", [name])?;
            c.execute("INSERT INTO favorites (channel_id) VALUES (last_insert_rowid())", [])?;
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn a_backup_round_trips_through_a_restore() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        let db_path = data.join("tunr.db");
        let db = Database::open(&db_path).unwrap();
        seed(&db, "Arte");
        db.with_conn(|c| Ok(c.execute("INSERT INTO favorite_folders (name, position) VALUES ('Evening', 0)", [])?)).unwrap();
        let made = db.with_conn(|c| create(c, data)).unwrap();
        assert!(made.name.starts_with(PREFIX) && made.bytes > 0);
        assert_eq!(list(data), vec![made.clone()]);

        // Changes after the backup: undone by the restore.
        seed(&db, "Zdf");
        assert_eq!(favorites(&db), ["Arte", "Zdf"]);
        stage_restore(data, &made.name).unwrap();
        drop(db);
        assert!(apply_pending(data, &db_path).unwrap());
        assert!(!apply_pending(data, &db_path).unwrap(), "applied once");

        let db = Database::open(&db_path).unwrap();
        assert_eq!(favorites(&db), ["Arte"]);
        let folders: i64 = db.with_conn(|c| Ok(c.query_row("SELECT count(*) FROM favorite_folders", [], |r| r.get(0))?)).unwrap();
        assert_eq!(folders, 1);

        // The replaced library was kept, with the change made after the backup.
        let before: Vec<BackupInfo> = list(data).into_iter().filter(|b| b.before_restore).collect();
        assert_eq!(before.len(), 1);
        let kept = Database::open(&super::dir(data).join(&before[0].name)).unwrap();
        assert_eq!(favorites(&kept), ["Arte", "Zdf"]);
    }

    #[test]
    fn only_sound_backups_by_name_are_restored() {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path();
        std::fs::create_dir_all(super::dir(data)).unwrap();
        for name in ["../tunr.db", "tunr-backup-1/../../x.db", "tunr.db", "tunr-backup-.db", r"C:\Windows\win.ini"] {
            assert!(matches!(stage_restore(data, name), Err(AppError::InvalidInput(_))), "{name}");
        }
        std::fs::write(super::dir(data).join("tunr-backup-1.db"), b"not a database at all, just some bytes").unwrap();
        assert!(matches!(stage_restore(data, "tunr-backup-1.db"), Err(AppError::InvalidInput(_))));

        // A database from a newer build.
        let newer = super::dir(data).join("tunr-backup-2.db");
        Database::open(&newer).unwrap();
        Connection::open(&newer).unwrap().pragma_update(None, "user_version", 9999).unwrap();
        let err = stage_restore(data, "tunr-backup-2.db").unwrap_err().to_string();
        assert!(err.contains("newer"), "{err}");
        assert!(!data.join(PENDING).exists());

        delete(data, "tunr-backup-1.db").unwrap();
        assert!(delete(data, "../tunr.db").is_err());
        assert_eq!(list(data).len(), 1);
    }
}
