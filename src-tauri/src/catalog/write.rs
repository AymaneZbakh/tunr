//! Generation-based catalog writes.
//!
//! An import is a [`ImportSession`]: `begin` → many `write` batches (one
//! short transaction each) → `publish` or `fail`.
//!
//! * First import of a playlist: the new generation is made active up front,
//!   so every committed batch is immediately visible (progressive catalog).
//! * Refresh: the new generation stays invisible while it is written; the
//!   previous catalog keeps serving reads. `publish` switches
//!   `active_generation` in one UPDATE (atomic), then removes the old rows in
//!   small chunks. `fail` throws the staging rows away and keeps the old
//!   catalog untouched.
//! * A crash mid-import leaves `import_state = 'importing'`; `recover`
//!   removes the leftovers at the next start.

use std::collections::HashMap;

use rusqlite::{params, Connection, OptionalExtension, Transaction};
use tokio_util::sync::CancellationToken;

use super::{CatalogBatch, ChannelIn, ContentKind, ImportSummary, MovieIn, SeriesIn};
use crate::error::{AppError, AppResult};
use crate::ids::{self, PlaylistId};

const CANCEL_EVERY: usize = 256;
/// Rows removed per transaction when deleting an old generation.
pub(crate) const DELETE_CHUNK: i64 = 10_000;

fn check_cancel(cancel: Option<&CancellationToken>, n: usize) -> AppResult<()> {
    if n % CANCEL_EVERY == 0 && cancel.is_some_and(CancellationToken::is_cancelled) {
        return Err(AppError::Cancelled);
    }
    Ok(())
}

/// Lowercased, accent-folded title used for alphabetical ordering.
fn sort_key(title: &str) -> String {
    ids::normalize_title(title)
}

/// What the writer stores for a row besides the row itself: pure functions of
/// the row (identity, cleaned title, sort key, quality, language, serialized
/// JSON). Computing them is about a fifth of a large import's writing time, and
/// the writer is a single thread, so importers compute them on their own
/// threads with [`prepare`] before sending a batch.
#[derive(Debug, Clone, Default)]
pub struct Prepared {
    channels: Vec<ChannelPrep>,
    movies: Vec<TitlePrep>,
    series: Vec<TitlePrep>,
}

#[derive(Debug, Clone)]
struct ChannelPrep {
    identity: String,
    sort_key: String,
    quality: Option<&'static str>,
    language: Option<&'static str>,
    locator: String,
    raw: String,
}

#[derive(Debug, Clone)]
struct TitlePrep {
    identity: String,
    title: String,
    year: Option<i32>,
    sort_key: String,
    quality: Option<&'static str>,
    language: Option<&'static str>,
    locator: String,
    raw: String,
}

fn channel_prep(c: &ChannelIn) -> ChannelPrep {
    let name = c.name.trim();
    ChannelPrep {
        identity: ids::channel_identity(name, c.epg_id.as_deref()),
        sort_key: sort_key(name),
        quality: ids::detect_quality(name),
        language: ids::detect_language(name),
        locator: c.locator.to_string(),
        raw: c.raw.to_string(),
    }
}

fn movie_prep(m: &MovieIn, playlist: &str) -> TitlePrep {
    let raw_title = m.title.trim();
    let (key_title, key_year) = identity_parts(raw_title, m.year);
    let (title, year) = display_parts(raw_title, key_title, key_year);
    TitlePrep {
        identity: ids::movie_identity(key_title, key_year, playlist),
        sort_key: sort_key(&title),
        title,
        year,
        quality: ids::detect_quality(raw_title),
        language: ids::detect_language(raw_title),
        locator: m.locator.to_string(),
        raw: m.raw.to_string(),
    }
}

fn series_prep(s: &SeriesIn, playlist: &str) -> TitlePrep {
    let raw_title = s.title.trim();
    let (key_title, key_year) = identity_parts(raw_title, s.year);
    let (title, year) = display_parts(raw_title, key_title, key_year);
    TitlePrep {
        identity: ids::series_identity(key_title, key_year, playlist),
        sort_key: sort_key(&title),
        title,
        year,
        quality: None,
        language: ids::detect_language(raw_title),
        locator: String::new(),
        raw: s.raw.to_string(),
    }
}

/// Computes the batch's per-row values for `playlist` (call once the batch is complete).
pub fn prepare(batch: &mut CatalogBatch, playlist: &str) {
    batch.prepared = Prepared {
        channels: batch.channels.iter().map(channel_prep).collect(),
        movies: batch.movies.iter().map(|m| movie_prep(m, playlist)).collect(),
        series: batch.series.iter().map(|s| series_prep(s, playlist)).collect(),
    };
}

/// The prepared values of row `i`, or computed now when the batch came unprepared.
fn prepared<'a, P>(list: &'a [P], len: usize, i: usize, owned: &'a mut Option<P>, make: impl FnOnce() -> P) -> &'a P {
    if list.len() == len {
        &list[i]
    } else {
        owned.insert(make())
    }
}

pub struct ImportSession {
    pub playlist: PlaylistId,
    pub generation: i64,
    /// Committed batches are visible immediately (first import).
    pub progressive: bool,
    categories: HashMap<(ContentKind, String), i64>,
    /// Sections whose category list the source gave: their items' unknown
    /// category ids are numbers the list never named (see `category_ref`).
    listed: std::collections::HashSet<ContentKind>,
    /// Provider series id → normalized series id (episodes reference series by provider id).
    series: HashMap<String, i64>,
    position: [i64; 4],
    pub summary: ImportSummary,
    /// Shown with a successful publish (e.g. a section that could not be loaded).
    pub warning: Option<String>,
    /// Error state before this session, kept when a refresh is cancelled (an incomplete catalog stays flagged).
    previous_error: Option<String>,
}

/// Active generation, importing generation, import state, sync status, sync error.
type PlaylistImportRow = (i64, Option<i64>, String, String, Option<String>);

pub fn begin(conn: &mut Connection, playlist: &PlaylistId) -> AppResult<ImportSession> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let row: Option<PlaylistImportRow> = tx
        .query_row(
            "SELECT active_generation, import_generation, import_state, sync_status, sync_error FROM playlists WHERE id = ?1",
            [playlist],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((active, importing, state, status, status_error)) = row else {
        return Err(AppError::InvalidInput("unknown playlist".into()));
    };
    if state == "importing" {
        return Err(AppError::InvalidInput("this playlist is already importing".into()));
    }
    let has_content: bool = tx.query_row(
        "SELECT EXISTS (SELECT 1 FROM channel_variants WHERE playlist_id = ?1 AND generation = ?2)
             OR EXISTS (SELECT 1 FROM movie_variants WHERE playlist_id = ?1 AND generation = ?2)
             OR EXISTS (SELECT 1 FROM series_sources WHERE playlist_id = ?1 AND generation = ?2)",
        params![playlist, active],
        |r| r.get(0),
    )?;
    let generation = active.max(importing.unwrap_or(0)) + 1;
    let progressive = !has_content;
    tx.execute(
        "UPDATE playlists SET import_generation = ?2, import_state = 'importing', sync_status = 'syncing', sync_error = NULL,
            active_generation = CASE WHEN ?3 THEN ?2 ELSE active_generation END
         WHERE id = ?1",
        params![playlist, generation, progressive],
    )?;
    defer_search(&tx)?;
    tx.commit()?;
    Ok(ImportSession {
        playlist: playlist.clone(),
        generation,
        progressive,
        categories: HashMap::new(),
        listed: std::collections::HashSet::new(),
        series: HashMap::new(),
        position: [0; 4],
        summary: ImportSummary::default(),
        warning: None,
        previous_error: (status == "error").then(|| status_error.unwrap_or_default()),
    })
}

impl ImportSession {
    fn category(&mut self, tx: &Transaction<'_>, kind: ContentKind, source_id: &str, name: &str) -> AppResult<Option<i64>> {
        if let Some(id) = self.categories.get(&(kind, source_id.to_owned())) {
            return Ok(Some(*id));
        }
        let position = self.position[3];
        let id: Option<i64> = tx
            .prepare_cached(
                "INSERT INTO categories (playlist_id, generation, kind, source_id, name, position) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                 ON CONFLICT (playlist_id, generation, kind, source_id) DO UPDATE SET name = name
                 RETURNING id",
            )?
            .query_row(params![self.playlist, self.generation, kind.as_str(), source_id, name.trim(), position], |r| r.get(0))
            .optional()?;
        if let Some(id) = id {
            self.position[3] += 1;
            self.summary.categories += 1;
            self.categories.insert((kind, source_id.to_owned()), id);
        }
        Ok(id)
    }

    fn category_ref(&mut self, tx: &Transaction<'_>, kind: ContentKind, source: &Option<String>) -> AppResult<Option<i64>> {
        match source.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            // A category the source's own list never named is only a number:
            // its items go to one "Other" (last), unless the user locked it.
            Some(s) if self.listed.contains(&kind) && !self.categories.contains_key(&(kind, s.to_owned())) && unnamed(s) && !self.locked(tx, kind, s)? => {
                let known = self.categories.contains_key(&(kind, OTHER_CATEGORY.to_owned()));
                let id = self.category(tx, kind, OTHER_CATEGORY, "Other")?;
                if let (Some(id), false) = (id, known) {
                    tx.execute("UPDATE categories SET position = ?2 WHERE id = ?1", params![id, OTHER_POSITION])?;
                }
                // Later items with this number find it at once.
                if let Some(id) = id {
                    self.categories.insert((kind, s.to_owned()), id);
                }
                Ok(id)
            }
            // Unknown category ids (M3U group titles, or a locked unnamed
            // category) become categories on the fly.
            Some(s) => self.category(tx, kind, s, s),
            None => Ok(None),
        }
    }

    fn locked(&self, tx: &Transaction<'_>, kind: ContentKind, source_id: &str) -> AppResult<bool> {
        Ok(tx
            .prepare_cached("SELECT EXISTS (SELECT 1 FROM category_locks WHERE playlist_id = ?1 AND kind = ?2 AND source_id = ?3)")?
            .query_row(params![self.playlist, kind.as_str(), source_id], |r| r.get(0))?)
    }

    /// Writes one batch in its own transaction.
    pub fn write(&mut self, conn: &mut Connection, batch: &CatalogBatch, cancel: Option<&CancellationToken>) -> AppResult<()> {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        for c in &batch.categories {
            self.listed.insert(c.kind);
            self.category(&tx, c.kind, &c.source_id, &c.name)?;
        }

        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO channels (identity_key, name, logo, epg_id, sort_key) VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (identity_key) DO UPDATE SET
                    logo = coalesce(channels.logo, excluded.logo), epg_id = coalesce(channels.epg_id, excluded.epg_id),
                    sort_key = excluded.sort_key
                 RETURNING id",
            )?;
            let mut variant = tx.prepare_cached(
                "INSERT OR IGNORE INTO channel_variants
                    (channel_id, playlist_id, generation, category_id, source_id, name, number, quality, logo, epg_id,
                     catchup_days, class_source, locator, raw, position, language)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16)",
            )?;
            for (i, c) in batch.channels.iter().enumerate() {
                check_cancel(cancel, i)?;
                let name = c.name.trim();
                if name.is_empty() || c.source_id.is_empty() {
                    self.summary.skipped += 1;
                    continue;
                }
                let category = self.category_ref(&tx, ContentKind::Live, &c.category)?;
                let mut owned = None;
                let p = prepared(&batch.prepared.channels, batch.channels.len(), i, &mut owned, || channel_prep(c));
                let id: i64 = upsert.query_row(params![p.identity, name, c.logo, c.epg_id, p.sort_key], |r| r.get(0))?;
                let inserted = variant.execute(params![
                    id,
                    self.playlist,
                    self.generation,
                    category,
                    c.source_id,
                    name,
                    c.number,
                    p.quality,
                    c.logo,
                    c.epg_id,
                    c.catchup_days.max(0),
                    c.class_source.as_str(),
                    p.locator,
                    p.raw,
                    self.position[0],
                    p.language,
                ])?;
                self.position[0] += 1;
                if inserted == 0 {
                    self.summary.duplicates += 1;
                } else {
                    self.summary.channels += 1;
                }
            }
        }

        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO movies (identity_key, title, year, overview, poster, rating, runtime_min, sort_key, added_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT (identity_key) DO UPDATE SET
                    overview = coalesce(movies.overview, excluded.overview), poster = coalesce(movies.poster, excluded.poster),
                    rating = coalesce(movies.rating, excluded.rating), runtime_min = coalesce(movies.runtime_min, excluded.runtime_min),
                    sort_key = excluded.sort_key, added_at = max(movies.added_at, excluded.added_at),
                    -- Same identity, so titles differ only by tag, case or accents: the shorter is
                    -- the clean one, whichever source is imported first.
                    title = CASE WHEN length(excluded.title) < length(movies.title) THEN excluded.title ELSE movies.title END
                 RETURNING id",
            )?;
            let mut variant = tx.prepare_cached(
                "INSERT OR IGNORE INTO movie_variants
                    (movie_id, playlist_id, generation, category_id, source_id, title, sort_title, quality, container, added_at,
                     class_source, locator, raw, position, language)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
            )?;
            for (i, m) in batch.movies.iter().enumerate() {
                check_cancel(cancel, i)?;
                let raw_title = m.title.trim();
                if raw_title.is_empty() || m.source_id.is_empty() {
                    self.summary.skipped += 1;
                    continue;
                }
                let category = self.category_ref(&tx, ContentKind::Movie, &m.category)?;
                let mut owned = None;
                let p = prepared(&batch.prepared.movies, batch.movies.len(), i, &mut owned, || movie_prep(m, self.playlist.as_str()));
                let id: i64 = upsert.query_row(
                    params![
                        p.identity,
                        p.title,
                        p.year,
                        m.overview,
                        m.poster,
                        m.rating,
                        m.runtime_min,
                        p.sort_key,
                        m.added_at.unwrap_or(0)
                    ],
                    |r| r.get(0),
                )?;
                let inserted = variant.execute(params![
                    id,
                    self.playlist,
                    self.generation,
                    category,
                    m.source_id,
                    raw_title,
                    p.sort_key,
                    p.quality,
                    m.container,
                    m.added_at.unwrap_or(0),
                    m.class_source.as_str(),
                    p.locator,
                    p.raw,
                    self.position[1],
                    p.language,
                ])?;
                self.position[1] += 1;
                if inserted == 0 {
                    self.summary.duplicates += 1;
                } else {
                    self.summary.movies += 1;
                }
            }
        }

        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO series (identity_key, title, year, overview, poster, rating, sort_key, added_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                 ON CONFLICT (identity_key) DO UPDATE SET
                    overview = coalesce(series.overview, excluded.overview), poster = coalesce(series.poster, excluded.poster),
                    rating = coalesce(series.rating, excluded.rating),
                    sort_key = excluded.sort_key, added_at = max(series.added_at, excluded.added_at),
                    title = CASE WHEN length(excluded.title) < length(series.title) THEN excluded.title ELSE series.title END
                 RETURNING id",
            )?;
            let mut source = tx.prepare_cached(
                "INSERT OR IGNORE INTO series_sources
                    (series_id, playlist_id, generation, category_id, source_id, title, sort_title, added_at, class_source, raw, position, language)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?;
            for (i, s) in batch.series.iter().enumerate() {
                check_cancel(cancel, i)?;
                let raw_title = s.title.trim();
                if raw_title.is_empty() || s.source_id.is_empty() {
                    self.summary.skipped += 1;
                    continue;
                }
                let category = self.category_ref(&tx, ContentKind::Series, &s.category)?;
                let mut owned = None;
                let p = prepared(&batch.prepared.series, batch.series.len(), i, &mut owned, || series_prep(s, self.playlist.as_str()));
                let id: i64 = upsert.query_row(
                    params![
                        p.identity,
                        p.title,
                        p.year,
                        s.overview,
                        s.poster,
                        s.rating,
                        p.sort_key,
                        s.added_at.unwrap_or(0)
                    ],
                    |r| r.get(0),
                )?;
                let inserted = source.execute(params![
                    id,
                    self.playlist,
                    self.generation,
                    category,
                    s.source_id,
                    raw_title,
                    p.sort_key,
                    s.added_at.unwrap_or(0),
                    s.class_source.as_str(),
                    p.raw,
                    self.position[2],
                    p.language,
                ])?;
                self.position[2] += 1;
                if inserted == 0 {
                    self.summary.duplicates += 1;
                } else {
                    self.summary.series += 1;
                    self.series.insert(s.source_id.clone(), id);
                }
            }
        }

        if !batch.episodes.is_empty() {
            let mut season = tx.prepare_cached(
                "INSERT INTO seasons (series_id, number) VALUES (?1, ?2)
                 ON CONFLICT (series_id, number) DO UPDATE SET number = excluded.number RETURNING id",
            )?;
            let mut episode = tx.prepare_cached(
                "INSERT INTO episodes (season_id, number, title, overview, air_date, runtime_min, still)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT (season_id, number) DO UPDATE SET
                    overview = coalesce(episodes.overview, excluded.overview), air_date = coalesce(episodes.air_date, excluded.air_date),
                    runtime_min = coalesce(episodes.runtime_min, excluded.runtime_min), still = coalesce(episodes.still, excluded.still)
                 RETURNING id",
            )?;
            let mut variant = tx.prepare_cached(
                "INSERT OR IGNORE INTO episode_variants
                    (episode_id, playlist_id, generation, source_id, title, quality, container, class_source, locator, raw, language, listing)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            )?;
            // Episodes stored before listings were recorded learn theirs when listed again.
            let mut listed = tx.prepare_cached(
                "UPDATE episode_variants SET listing = ?4 WHERE playlist_id = ?1 AND generation = ?2 AND source_id = ?3 AND listing IS NULL",
            )?;
            // Episodes that state a number first claim it go first, so an
            // unnumbered or clashing episode listed earlier cannot take a
            // number another episode states (see `episode_number`).
            let mut claimed = std::collections::HashSet::new();
            let (first, rest): (Vec<usize>, Vec<usize>) = (0..batch.episodes.len()).partition(|&i| {
                let e = &batch.episodes[i];
                e.number > 0 && claimed.insert((e.series_source_id.as_str(), e.season.max(0), e.number))
            });
            for (i, e) in first.into_iter().chain(rest).map(|i| (i, &batch.episodes[i])) {
                check_cancel(cancel, i)?;
                let Some(series_id) = self.series.get(&e.series_source_id).copied() else {
                    self.summary.skipped += 1;
                    continue;
                };
                let season_id: i64 = season.query_row(params![series_id, e.season.max(0)], |r| r.get(0))?;
                let number = episode_number(&tx, season_id, &self.playlist, self.generation, &e.source_id, &e.series_source_id, e.number)?;
                let title = if e.title.trim().is_empty() { format!("Episode {number}") } else { e.title.trim().to_owned() };
                let episode_id: i64 =
                    episode.query_row(params![season_id, number, title, e.overview, e.air_date, e.runtime_min, e.still], |r| r.get(0))?;
                let inserted = variant.execute(params![
                    episode_id,
                    self.playlist,
                    self.generation,
                    e.source_id,
                    title,
                    ids::detect_quality(&e.title),
                    e.container,
                    e.class_source.as_str(),
                    e.locator.to_string(),
                    e.raw.to_string(),
                    ids::detect_language(&e.title),
                    e.series_source_id,
                ])?;
                if inserted == 0 {
                    listed.execute(params![self.playlist, self.generation, e.source_id, e.series_source_id])?;
                    self.summary.duplicates += 1;
                } else {
                    self.summary.episodes += 1;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Refresh only: carries the `kinds` sections of the active catalog over
    /// into this generation, for sections the source could not list this
    /// time, so publishing keeps them instead of dropping them. Rows this
    /// import already wrote for those sections (a list cut off midway) are
    /// discarded first. Returns how many items were kept.
    pub fn keep_previous(&mut self, conn: &mut Connection, kinds: &[ContentKind]) -> AppResult<u64> {
        if kinds.is_empty() || self.progressive {
            return Ok(0);
        }
        let active: i64 = conn.query_row("SELECT active_generation FROM playlists WHERE id = ?1", [&self.playlist], |r| r.get(0))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut kept = 0;
        for kind in kinds {
            let tables: &[&str] = match kind {
                ContentKind::Live => &["channel_variants"],
                ContentKind::Movie => &["movie_variants"],
                ContentKind::Series => &["series_sources", "episode_variants"],
            };
            for table in tables {
                let dropped = tx.execute(&format!("DELETE FROM {table} WHERE playlist_id = ?1 AND generation = ?2"), params![self.playlist, self.generation])?;
                let carried =
                    tx.execute(&format!("UPDATE {table} SET generation = ?3 WHERE playlist_id = ?1 AND generation = ?2"), params![self.playlist, active, self.generation])?;
                let count = match *table {
                    "channel_variants" => &mut self.summary.channels,
                    "movie_variants" => &mut self.summary.movies,
                    "series_sources" => &mut self.summary.series,
                    _ => &mut self.summary.episodes,
                };
                *count = count.saturating_sub(dropped as u32).saturating_add(carried as u32);
                if *table != "episode_variants" {
                    kept += carried as u64;
                }
            }
            // Categories move with their items (variants reference them by id).
            tx.execute("DELETE FROM categories WHERE playlist_id = ?1 AND generation = ?2 AND kind = ?3", params![self.playlist, self.generation, kind.as_str()])?;
            tx.execute(
                "UPDATE categories SET generation = ?3 WHERE playlist_id = ?1 AND generation = ?2 AND kind = ?4",
                params![self.playlist, active, self.generation, kind.as_str()],
            )?;
        }
        tx.commit()?;
        Ok(kept)
    }

    /// Makes this generation the playlist's catalog, then removes older rows.
    pub fn publish(self, conn: &mut Connection, strategy: &str) -> AppResult<ImportSummary> {
        // Before anyone sees it: one film per film, however its listings spell it.
        if self.summary.movies > 0 {
            if let Err(e) = super::merge::merge_movies(conn) {
                tracing::warn!("could not join copies of the same film: {e}");
            }
        }
        if self.summary.series > 0 {
            if let Err(e) = super::merge::merge_series(conn) {
                tracing::warn!("could not join copies of the same series: {e}");
            }
        }
        // The switch and what the parental lock hides change together: no
        // reader sees the new generation before its locked items are hidden.
        let tx = conn.transaction()?;
        tx.execute(
            "UPDATE playlists SET active_generation = ?2, import_generation = NULL, import_state = 'idle', sync_status = 'ok',
                sync_error = ?5, last_sync_at = unixepoch(), stats = ?3, strategy = ?4
             WHERE id = ?1",
            params![self.playlist, self.generation, serde_json::to_string(&self.summary)?, strategy, self.warning],
        )?;
        crate::parental::refresh(&tx)?;
        tx.commit()?;
        delete_generations(conn, &self.playlist, Some(self.generation))?;
        purge_orphans(conn)?;
        flush_search(conn)?;
        Ok(self.summary)
    }

    /// Ends a refresh that found the source exactly as last imported: the
    /// active catalog stays as it is (nothing to publish or delete), and the
    /// playlist is marked refreshed. An error left by an earlier failed
    /// refresh is cleared; a warning from the last import stays.
    pub fn unchanged(self, conn: &mut Connection) -> AppResult<()> {
        delete_generation(conn, &self.playlist, self.generation)?;
        conn.execute(
            "UPDATE playlists SET import_generation = NULL, import_state = 'idle', last_sync_at = unixepoch(),
                sync_error = CASE WHEN sync_status = 'error' THEN NULL ELSE sync_error END, sync_status = 'ok'
             WHERE id = ?1",
            [&self.playlist],
        )?;
        flush_search(conn)?;
        Ok(())
    }

    /// Ends a failed or cancelled import. A refresh's staging rows are removed
    /// and the previous catalog stays. A first import keeps what it committed
    /// (it is already visible and is better than nothing), marked incomplete.
    pub fn fail(self, conn: &mut Connection, error: &AppError) -> AppResult<()> {
        let cancelled = matches!(error, AppError::Cancelled);
        let message = crate::logging::redact(&if cancelled { "Import cancelled".to_owned() } else { error.to_string() });
        if self.progressive {
            conn.execute(
                "UPDATE playlists SET import_generation = NULL, import_state = 'idle', sync_status = 'error', sync_error = ?2,
                    last_sync_at = unixepoch(), stats = ?3
                 WHERE id = ?1",
                params![self.playlist, format!("Incomplete: {message}"), serde_json::to_string(&self.summary)?],
            )?;
            flush_search(conn)?;
            return Ok(());
        }
        delete_generation(conn, &self.playlist, self.generation)?;
        // A cancelled refresh is not an error: the previous catalog stays, with the state it had
        // (an incomplete or failed earlier import keeps its error).
        let (status, text) = match (cancelled, self.previous_error) {
            (true, None) => ("ok", "Refresh cancelled; showing the previous catalog".to_owned()),
            (true, Some(previous)) => ("error", previous),
            (false, _) => ("error", message),
        };
        conn.execute(
            "UPDATE playlists SET import_generation = NULL, import_state = 'idle', sync_status = ?2, sync_error = ?3 WHERE id = ?1",
            params![self.playlist, status, text],
        )?;
        flush_search(conn)?;
        Ok(())
    }

    /// Lets on-demand loaders (episodes) reuse this session's series map.
    pub fn remember_series(&mut self, source_id: &str, series_id: i64) {
        self.series.insert(source_id.to_owned(), series_id);
    }
}

/// Session writing into the playlist's *active* generation (on-demand episode loading).
/// Title and year an item's identity is computed from. Unchanged since items
/// were first keyed, so favourites and progress stay attached across versions.
fn identity_parts(raw: &str, year: Option<i32>) -> (&str, Option<i32>) {
    let (title, title_year) = ids::split_year(raw);
    (ids::strip_tag(title), year.or(title_year))
}

/// Title and year to show: the listing cleaned of country, language,
/// resolution, codec and release markers (the listing itself stays on the
/// variant). Falls back to the identity title when cleaning leaves nothing.
fn display_parts(raw: &str, key_title: &str, key_year: Option<i32>) -> (String, Option<i32>) {
    let parsed = crate::metadata::title::parse(raw);
    let title = if parsed.title.trim().is_empty() { key_title.to_owned() } else { parsed.title };
    (title, key_year.or(parsed.year))
}

/// The provider id of the category gathering what a source filed under
/// categories it never named.
pub(crate) const OTHER_CATEGORY: &str = "tunr:other";
/// "Other" comes after every category the source named.
pub(crate) const OTHER_POSITION: i64 = 1 << 40;

/// A category id that is only a number: all a source gives of a category its
/// list doesn't name.
pub(crate) fn unnamed(source_id: &str) -> bool {
    !source_id.is_empty() && source_id.bytes().all(|b| b.is_ascii_digit())
}

/// The number an episode is stored under. Providers often leave it out (0),
/// and some number two different episodes alike; storing those as given would
/// merge distinct episodes into one. So:
/// * an episode this source listed before keeps the number it got then
///   (stable across refreshes, so progress stays attached);
/// * a missing number, or one another episode of the same listing already
///   holds in this import, becomes the next free number in the season. Another
///   listing of the series at this source (one per language) holding it is the
///   same episode in another language: the copy joins it.
fn episode_number(tx: &Transaction<'_>, season_id: i64, playlist: &PlaylistId, generation: i64, source_id: &str, listing: &str, given: i32) -> AppResult<i64> {
    let known: Option<i64> = tx
        .prepare_cached(
            // `+v.playlist_id` keeps SQLite on the season's episodes: led by the playlist index
            // instead, it scanned every episode of the playlist for each one written.
            "SELECT e.number FROM episodes e JOIN episode_variants v ON v.episode_id = e.id
             WHERE e.season_id = ?1 AND +v.playlist_id = ?2 AND v.source_id = ?3 ORDER BY v.generation DESC LIMIT 1",
        )?
        .query_row(params![season_id, playlist, source_id], |r| r.get(0))
        .optional()?;
    if let Some(n) = known {
        return Ok(n);
    }
    if given > 0 {
        let taken: bool = tx
            .prepare_cached(
                "SELECT EXISTS (SELECT 1 FROM episodes e JOIN episode_variants v ON v.episode_id = e.id
                 WHERE e.season_id = ?1 AND e.number = ?2 AND v.playlist_id = ?3 AND v.generation = ?4 AND v.source_id <> ?5 AND v.listing = ?6)",
            )?
            .query_row(params![season_id, given, playlist, generation, source_id, listing], |r| r.get(0))?;
        if !taken {
            return Ok(i64::from(given));
        }
    }
    Ok(tx.prepare_cached("SELECT coalesce(max(number), 0) + 1 FROM episodes WHERE season_id = ?1")?.query_row([season_id], |r| r.get(0))?)
}

pub fn active_session(conn: &Connection, playlist: &PlaylistId) -> AppResult<ImportSession> {
    let generation: i64 = conn.query_row("SELECT active_generation FROM playlists WHERE id = ?1", [playlist], |r| r.get(0))?;
    Ok(ImportSession {
        playlist: playlist.clone(),
        generation,
        progressive: true,
        categories: HashMap::new(),
        listed: std::collections::HashSet::new(),
        series: HashMap::new(),
        position: [0; 4],
        summary: ImportSummary::default(),
        warning: None,
        previous_error: None,
    })
}

pub(crate) const GENERATION_TABLES: [&str; 5] = ["channel_variants", "movie_variants", "episode_variants", "series_sources", "categories"];

fn chunked_delete(conn: &mut Connection, table: &str, filter: &str, playlist: &PlaylistId, generation: i64) -> AppResult<()> {
    let sql = format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} WHERE playlist_id = ?1 AND {filter} LIMIT ?3)");
    let mut turns = Turns::new();
    loop {
        let n = conn.execute(&sql, params![playlist, generation, DELETE_CHUNK])?;
        if (n as i64) < DELETE_CHUNK {
            return Ok(());
        }
        turns.give_way();
    }
}

/// Deletes one generation's rows in small transactions.
pub fn delete_generation(conn: &mut Connection, playlist: &PlaylistId, generation: i64) -> AppResult<()> {
    for t in GENERATION_TABLES {
        chunked_delete(conn, t, "generation = ?2", playlist, generation)?;
    }
    Ok(())
}

/// Deletes every generation except `keep`.
fn delete_generations(conn: &mut Connection, playlist: &PlaylistId, keep: Option<i64>) -> AppResult<()> {
    for t in GENERATION_TABLES {
        chunked_delete(conn, t, "generation <> ?2", playlist, keep.unwrap_or(-1))?;
    }
    Ok(())
}

/// Cleans up imports interrupted by a crash or forced shutdown.
pub fn recover(conn: &mut Connection) -> AppResult<u32> {
    // A guide refresh cut short keeps its previous programmes; only the badge is stale.
    conn.execute(
        "UPDATE guide_sources SET status = CASE WHEN synced_at IS NULL THEN 'never' ELSE 'ok' END WHERE status = 'syncing'",
        [],
    )?;
    let stuck: Vec<(PlaylistId, i64, Option<i64>)> = {
        let mut stmt = conn.prepare("SELECT id, active_generation, import_generation FROM playlists WHERE import_state = 'importing'")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        rows.collect::<Result<_, _>>()?
    };
    for (playlist, active, importing) in &stuck {
        if let Some(gen) = importing.filter(|g| g != active) {
            delete_generation(conn, playlist, gen)?;
        }
        conn.execute(
            "UPDATE playlists SET import_generation = NULL, import_state = 'idle', sync_status = 'error',
                sync_error = 'Interrupted: TUNR closed during the import'
             WHERE id = ?1",
            [playlist],
        )?;
    }
    // Titles an interrupted import wrote but never indexed. The index only
    // repeats what the library holds: trouble with it is repaired, and never
    // keeps the app from starting.
    if let Err(e) = flush_search(conn) {
        tracing::warn!("search index not completed, rebuilding it: {e}");
        if let Err(e) = crate::db::rebuild_search_index(conn) {
            tracing::error!("search index not rebuilt: {e}");
        }
    }
    Ok(stuck.len() as u32)
}

/// Pauses per-row search indexing while imports write (see migration 0011).
/// A second import starting meanwhile keeps the first one's starting point.
fn defer_search(conn: &Connection) -> AppResult<()> {
    conn.execute(
        "INSERT OR IGNORE INTO search_deferred (id, channels_after, movies_after, series_after, episodes_after)
         VALUES (1, (SELECT coalesce(max(id), 0) FROM channels), (SELECT coalesce(max(id), 0) FROM movies),
                 (SELECT coalesce(max(id), 0) FROM series), (SELECT coalesce(max(id), 0) FROM episodes))",
        [],
    )?;
    Ok(())
}

/// Lets the rest of the app write during long work made of many short
/// transactions. One right after the other, they leave no gap: whoever waits
/// looks again every 100 ms at most, kept missing its turn and gave up after
/// five seconds ("database is locked").
pub(crate) struct Turns {
    since: std::time::Instant,
    every: std::time::Duration,
}

impl Turns {
    /// Wide enough for a waiting write's next look, Windows' coarse timers included.
    const PAUSE: std::time::Duration = std::time::Duration::from_millis(220);

    /// For the steps that end an import: a pause after each half second of work.
    pub(crate) fn new() -> Self {
        Self::every(std::time::Duration::from_millis(500))
    }

    pub(crate) fn every(every: std::time::Duration) -> Self {
        Self { since: std::time::Instant::now(), every }
    }

    /// Between two transactions: pauses when it is time to.
    pub(crate) fn give_way(&mut self) {
        if self.since.elapsed() >= self.every {
            std::thread::sleep(Self::PAUSE);
            self.since = std::time::Instant::now();
        }
    }
}

/// Titles indexed per transaction.
const INDEX_CHUNK: i64 = 50_000;

/// Indexes every title written since indexing was paused, and resumes per-row
/// indexing. Waits for the last running import: until then its rows would be
/// indexed twice. A slice at a time, each moving the mark it starts from: the
/// app goes on writing in between, and what is left when it closes is done at
/// the next start. A title indexed already (the index was rebuilt meanwhile)
/// is replaced: a plain insert failed on it, at every start.
pub fn flush_search(conn: &mut Connection) -> AppResult<()> {
    // Mark, table, and how a title of it is indexed.
    const KINDS: [(&str, &str, &str); 4] = [
        ("channels_after", "channels", "INSERT OR REPLACE INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 1, name, 'channel', id FROM channels"),
        ("movies_after", "movies", "INSERT OR REPLACE INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 2, title, 'movie', id FROM movies"),
        ("series_after", "series", "INSERT OR REPLACE INTO search_index (rowid, title, kind, item_id) SELECT id * 4 + 3, title, 'series', id FROM series"),
        ("episodes_after", "episodes", "INSERT OR REPLACE INTO episode_search (rowid, title) SELECT id, title FROM episodes"),
    ];
    let mut turns = Turns::new();
    loop {
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let pending: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM search_deferred) AND NOT EXISTS (SELECT 1 FROM playlists WHERE import_state = 'importing')",
            [],
            |r| r.get(0),
        )?;
        if !pending {
            return Ok(());
        }
        let mut more = false;
        for (mark, table, index) in KINDS {
            let after: i64 = tx.query_row(&format!("SELECT {mark} FROM search_deferred"), [], |r| r.get(0))?;
            // The last title of this slice; none when all are indexed.
            let last: Option<i64> =
                tx.query_row(&format!("SELECT max(id) FROM (SELECT id FROM {table} WHERE id > ?1 ORDER BY id LIMIT ?2)"), [after, INDEX_CHUNK], |r| r.get(0))?;
            if let Some(last) = last {
                tx.execute(&format!("{index} WHERE id > ?1 AND id <= ?2"), [after, last])?;
                tx.execute(&format!("UPDATE search_deferred SET {mark} = ?1"), [last])?;
                more = true;
                break;
            }
        }
        if !more {
            tx.execute("DELETE FROM search_deferred", [])?;
        }
        tx.commit()?;
        if !more {
            return Ok(());
        }
        turns.give_way();
    }
}

/// Replaces a playlist's whole catalog with `batch` (single batch import).
pub fn replace_playlist(
    conn: &mut Connection,
    playlist: &PlaylistId,
    batch: &CatalogBatch,
    cancel: Option<&CancellationToken>,
) -> AppResult<ImportSummary> {
    let mut session = begin(conn, playlist)?;
    match session.write(conn, batch, cancel) {
        Ok(()) => session.publish(conn, "direct"),
        Err(e) => {
            session.fail(conn, &e)?;
            Err(e)
        }
    }
}

/// Catalog rows no playlist offers any more and the user has no relationship
/// with (favorite, progress, history, override), in deletion order.
const ORPHANS: [(&str, &str); 5] = [
    (
        "channels",
        "NOT EXISTS (SELECT 1 FROM channel_variants v WHERE v.channel_id = channels.id)
         AND NOT EXISTS (SELECT 1 FROM favorites f WHERE f.channel_id = channels.id)
         AND NOT EXISTS (SELECT 1 FROM playback_history h WHERE h.channel_id = channels.id)",
    ),
    (
        "movies",
        "NOT EXISTS (SELECT 1 FROM movie_variants v WHERE v.movie_id = movies.id)
         AND NOT EXISTS (SELECT 1 FROM favorites f WHERE f.movie_id = movies.id)
         AND NOT EXISTS (SELECT 1 FROM watch_progress p WHERE p.movie_id = movies.id)
         AND NOT EXISTS (SELECT 1 FROM playback_history h WHERE h.movie_id = movies.id)
         AND NOT EXISTS (SELECT 1 FROM metadata_overrides o WHERE o.movie_id = movies.id)",
    ),
    (
        "episodes",
        "NOT EXISTS (SELECT 1 FROM episode_variants v WHERE v.episode_id = episodes.id)
         AND NOT EXISTS (SELECT 1 FROM watch_progress p WHERE p.episode_id = episodes.id)
         AND NOT EXISTS (SELECT 1 FROM playback_history h WHERE h.episode_id = episodes.id)",
    ),
    (
        "seasons",
        "NOT EXISTS (SELECT 1 FROM episodes e WHERE e.season_id = seasons.id)
         AND NOT EXISTS (SELECT 1 FROM series_sources s WHERE s.series_id = seasons.series_id)",
    ),
    (
        "series",
        "NOT EXISTS (SELECT 1 FROM series_sources s WHERE s.series_id = series.id)
         AND NOT EXISTS (SELECT 1 FROM seasons x WHERE x.series_id = series.id)
         AND NOT EXISTS (SELECT 1 FROM favorites f WHERE f.series_id = series.id)
         AND NOT EXISTS (SELECT 1 FROM metadata_overrides o WHERE o.series_id = series.id)",
    ),
];

/// Removes every row [`ORPHANS`] describes.
pub fn purge_orphans(conn: &Connection) -> AppResult<()> {
    for (table, orphaned) in ORPHANS {
        conn.execute(&format!("DELETE FROM {table} WHERE {orphaned}"), [])?;
    }
    Ok(())
}

/// [`purge_orphans`] a chunk at a time, so other writes go on between calls.
/// Returns whether there may be more to do.
pub fn purge_orphans_step(conn: &Connection) -> AppResult<bool> {
    for (table, orphaned) in ORPHANS {
        let n = conn.execute(&format!("DELETE FROM {table} WHERE id IN (SELECT id FROM {table} WHERE {orphaned} LIMIT ?1)"), [DELETE_CHUNK])?;
        if n > 0 {
            return Ok(true);
        }
    }
    Ok(false)
}
