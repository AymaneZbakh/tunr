//! Persistent key/value cache (provider responses, artwork lookups, …) with
//! optional expiry. Namespaces keep unrelated caches independent.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{de::DeserializeOwned, Serialize};

use crate::error::AppResult;

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64)
}

pub fn put(conn: &Connection, namespace: &str, key: &str, value: &[u8], ttl_secs: Option<i64>) -> AppResult<()> {
    conn.execute(
        "INSERT INTO cache (namespace, key, value, expires_at) VALUES (?1, ?2, ?3, ?4)
         ON CONFLICT (namespace, key) DO UPDATE SET value = excluded.value, expires_at = excluded.expires_at, updated_at = unixepoch()",
        params![namespace, key, value, ttl_secs.map(|t| now() + t.max(0))],
    )?;
    Ok(())
}

/// Returns the value unless it has expired.
pub fn get(conn: &Connection, namespace: &str, key: &str) -> AppResult<Option<Vec<u8>>> {
    Ok(conn
        .query_row(
            "SELECT value FROM cache WHERE namespace = ?1 AND key = ?2 AND (expires_at IS NULL OR expires_at > ?3)",
            params![namespace, key, now()],
            |r| r.get(0),
        )
        .optional()?)
}

pub fn put_json<T: Serialize>(conn: &Connection, namespace: &str, key: &str, value: &T, ttl_secs: Option<i64>) -> AppResult<()> {
    put(conn, namespace, key, &serde_json::to_vec(value)?, ttl_secs)
}

pub fn get_json<T: DeserializeOwned>(conn: &Connection, namespace: &str, key: &str) -> AppResult<Option<T>> {
    // A value that no longer deserializes (shape changed) is a cache miss, not an error.
    Ok(get(conn, namespace, key)?.and_then(|b| serde_json::from_slice(&b).ok()))
}

pub fn invalidate(conn: &Connection, namespace: &str, key: Option<&str>) -> AppResult<u32> {
    Ok(match key {
        Some(k) => conn.execute("DELETE FROM cache WHERE namespace = ?1 AND key = ?2", params![namespace, k])?,
        None => conn.execute("DELETE FROM cache WHERE namespace = ?1", [namespace])?,
    } as u32)
}

pub fn purge_expired(conn: &Connection) -> AppResult<u32> {
    Ok(conn.execute("DELETE FROM cache WHERE expires_at IS NOT NULL AND expires_at <= ?1", [now()])? as u32)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn stores_expires_and_purges() {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|c| {
            put_json(c, "xtream", "account", &serde_json::json!({"ok": true}), None)?;
            put(c, "art", "old", b"x", Some(-10))?; // already expired
            assert_eq!(get_json::<serde_json::Value>(c, "xtream", "account")?.unwrap()["ok"], true);
            assert_eq!(get(c, "art", "old")?, None);
            assert_eq!(purge_expired(c)?, 1);
            assert_eq!(invalidate(c, "xtream", None)?, 1);
            Ok(())
        })
        .unwrap();
    }
}
