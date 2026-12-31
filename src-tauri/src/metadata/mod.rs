//! Metadata matches (links to external catalogs, with cached data) and user
//! overrides. Overrides always win over provider and matched data.

pub mod adapters;
pub mod enrich;
pub mod matcher;
pub mod title;
pub mod tmdb;
pub mod tvmaze;
pub mod wikidata;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::ids::{MovieId, SeriesId};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(tag = "kind", content = "id", rename_all = "lowercase")]
#[ts(export)]
pub enum MetaTarget {
    Movie(MovieId),
    Series(SeriesId),
}

impl MetaTarget {
    fn column(self) -> (&'static str, i64) {
        match self {
            Self::Movie(id) => ("movie_id", id.0),
            Self::Series(id) => ("series_id", id.0),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum MetaField {
    Title,
    Year,
    Overview,
    Poster,
    Backdrop,
    Rating,
}

impl MetaField {
    fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Year => "year",
            Self::Overview => "overview",
            Self::Poster => "poster",
            Self::Backdrop => "backdrop",
            Self::Rating => "rating",
        }
    }

    fn validate(self, v: &Value) -> AppResult<()> {
        let ok = match self {
            Self::Year => v.as_i64().is_some_and(|y| (1870..=2200).contains(&y)),
            Self::Rating => v.as_f64().is_some_and(|r| (0.0..=10.0).contains(&r)),
            _ => v.as_str().is_some_and(|s| !s.trim().is_empty()),
        };
        if ok {
            Ok(())
        } else {
            Err(AppError::InvalidInput(format!("invalid value for {}", self.as_str())))
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MetadataMatch {
    pub service: String,
    pub external_id: String,
    pub confidence: f64,
    pub data: Value,
    #[ts(type = "number")]
    pub matched_at: i64,
}

/// Records (or replaces) the match for one external service.
pub fn set_match(conn: &Connection, target: MetaTarget, service: &str, external_id: &str, confidence: f64, data: &Value) -> AppResult<()> {
    if service.trim().is_empty() || external_id.trim().is_empty() || !(0.0..=1.0).contains(&confidence) {
        return Err(AppError::InvalidInput("invalid metadata match".into()));
    }
    let (col, id) = target.column();
    conn.execute(
        &format!(
            "INSERT INTO metadata_matches ({col}, service, external_id, confidence, data) VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT ({col}, service) WHERE {col} IS NOT NULL DO UPDATE SET
                external_id = excluded.external_id, confidence = excluded.confidence, data = excluded.data, matched_at = unixepoch()"
        ),
        params![id, service, external_id, confidence, data.to_string()],
    )?;
    Ok(())
}

pub fn matches(conn: &Connection, target: MetaTarget) -> AppResult<Vec<MetadataMatch>> {
    let (col, id) = target.column();
    let mut stmt = conn.prepare(&format!(
        "SELECT service, external_id, confidence, data, matched_at FROM metadata_matches WHERE {col} = ?1 ORDER BY confidence DESC"
    ))?;
    let rows = stmt.query_map([id], |r| {
        Ok(MetadataMatch {
            service: r.get(0)?,
            external_id: r.get(1)?,
            confidence: r.get(2)?,
            data: serde_json::from_str(&r.get::<_, String>(3)?).unwrap_or(Value::Null),
            matched_at: r.get(4)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Sets a user override; `None` clears it.
pub fn set_override(conn: &Connection, target: MetaTarget, field: MetaField, value: Option<&Value>) -> AppResult<()> {
    let (col, id) = target.column();
    match value {
        Some(v) => {
            field.validate(v)?;
            conn.execute(
                &format!(
                    "INSERT INTO metadata_overrides ({col}, field, value) VALUES (?1, ?2, ?3)
                     ON CONFLICT ({col}, field) WHERE {col} IS NOT NULL DO UPDATE SET value = excluded.value, updated_at = unixepoch()"
                ),
                params![id, field.as_str(), v.to_string()],
            )?;
        }
        None => {
            conn.execute(&format!("DELETE FROM metadata_overrides WHERE {col} = ?1 AND field = ?2"), params![id, field.as_str()])?;
        }
    }
    Ok(())
}

pub fn override_value(conn: &Connection, target: MetaTarget, field: MetaField) -> AppResult<Option<Value>> {
    let (col, id) = target.column();
    let raw: Option<String> = conn
        .query_row(&format!("SELECT value FROM metadata_overrides WHERE {col} = ?1 AND field = ?2"), params![id, field.as_str()], |r| r.get(0))
        .optional()?;
    Ok(raw.map(|s| serde_json::from_str(&s)).transpose()?)
}

/* ------------------------------------------- identification and provenance */

use matcher::{Candidate, Decision, ExternalId, LocalItem, MatchStatus, MediaKind};

impl MetaTarget {
    pub fn kind(self) -> MediaKind {
        match self {
            Self::Movie(_) => MediaKind::Movie,
            Self::Series(_) => MediaKind::Series,
        }
    }

    fn tables(self) -> (&'static str, &'static str, &'static str, i64) {
        match self {
            Self::Movie(id) => ("movies", "movie_variants", "movie_id", id.0),
            Self::Series(id) => ("series", "series_sources", "series_id", id.0),
        }
    }
}

/// A stored link to an external record, with how it was made.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct StoredMatch {
    pub service: String,
    pub external_id: String,
    pub confidence: f64,
    pub status: MatchStatus,
    /// The record as the service described it when matched.
    pub record: Option<Candidate>,
    /// `{ method: "automatic" | "user", evidence: [...], query: {...} }`.
    #[ts(type = "Record<string, unknown>")]
    pub provenance: Value,
    #[ts(type = "number")]
    pub matched_at: i64,
}

impl StoredMatch {
    pub fn verified(&self) -> bool {
        self.status.verified()
    }
}

/// Every match of an item, confirmed first, then by confidence.
pub fn stored_matches(conn: &Connection, target: MetaTarget) -> AppResult<Vec<StoredMatch>> {
    let (col, id) = target.column();
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT service, external_id, confidence, status, data, provenance, matched_at FROM metadata_matches WHERE {col} = ?1
         ORDER BY status = 'confirmed' DESC, status = 'matched' DESC, confidence DESC"
    ))?;
    let rows = stmt.query_map([id], |r| {
        Ok(StoredMatch {
            service: r.get(0)?,
            external_id: r.get(1)?,
            confidence: r.get(2)?,
            status: MatchStatus::parse(&r.get::<_, String>(3)?),
            record: serde_json::from_str(&r.get::<_, String>(4)?).ok(),
            provenance: serde_json::from_str(&r.get::<_, String>(5)?).unwrap_or(Value::Null),
            matched_at: r.get(6)?,
        })
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// Stores the matcher's verdict for one service. A match the user confirmed
/// is never replaced automatically; an automatic one that no longer holds
/// (the title was corrected, the record changed) is removed.
pub fn record_decision(conn: &Connection, target: MetaTarget, service: &str, decision: &Decision, query: &adapters::Query) -> AppResult<()> {
    let (col, id) = target.column();
    match (&decision.candidate, decision.status) {
        (Some(c), Some(status)) => {
            let provenance = serde_json::json!({
                "method": "automatic",
                "evidence": decision.evidence,
                "query": { "title": query.title, "year": query.year },
            });
            conn.execute(
                &format!(
                    "INSERT INTO metadata_matches ({col}, service, external_id, confidence, status, data, provenance) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                     ON CONFLICT ({col}, service) WHERE {col} IS NOT NULL DO UPDATE SET
                        external_id = excluded.external_id, confidence = excluded.confidence, status = excluded.status,
                        data = excluded.data, provenance = excluded.provenance, matched_at = unixepoch()
                     WHERE metadata_matches.status <> 'confirmed'"
                ),
                params![id, service, c.external_id, decision.confidence, status.as_str(), serde_json::to_string(c)?, provenance.to_string()],
            )?;
        }
        _ => {
            conn.execute(&format!("DELETE FROM metadata_matches WHERE {col} = ?1 AND service = ?2 AND status <> 'confirmed'"), params![id, service])?;
        }
    }
    Ok(())
}

/// The user confirms a suggested (or automatic) match.
pub fn confirm(conn: &Connection, target: MetaTarget, service: &str) -> AppResult<()> {
    let (col, id) = target.column();
    let n = conn.execute(
        &format!(
            "UPDATE metadata_matches SET status = 'confirmed', provenance = json_set(provenance, '$.method', 'user', '$.confirmedAt', unixepoch())
             WHERE {col} = ?1 AND service = ?2"
        ),
        params![id, service],
    )?;
    if n == 0 {
        return Err(AppError::InvalidInput("no match to confirm".into()));
    }
    Ok(())
}

/// "Not this title": removes the match and never proposes that record again.
pub fn reject(conn: &Connection, target: MetaTarget, service: &str) -> AppResult<()> {
    let (col, id) = target.column();
    let external: Option<String> = conn
        .query_row(&format!("SELECT external_id FROM metadata_matches WHERE {col} = ?1 AND service = ?2"), params![id, service], |r| r.get(0))
        .optional()?;
    let Some(external) = external else { return Ok(()) };
    conn.execute(
        &format!("INSERT OR IGNORE INTO metadata_rejections ({col}, service, external_id) VALUES (?1, ?2, ?3)"),
        params![id, service, external],
    )?;
    conn.execute(&format!("DELETE FROM metadata_matches WHERE {col} = ?1 AND service = ?2"), params![id, service])?;
    Ok(())
}

pub fn rejected(conn: &Connection, target: MetaTarget, service: &str) -> AppResult<Vec<String>> {
    let (col, id) = target.column();
    let mut stmt = conn.prepare_cached(&format!("SELECT external_id FROM metadata_rejections WHERE {col} = ?1 AND service = ?2"))?;
    let rows = stmt.query_map(params![id, service], |r| r.get(0))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

pub fn record_attempt(conn: &Connection, target: MetaTarget, service: &str, outcome: &str) -> AppResult<()> {
    let (col, id) = target.column();
    conn.execute(
        &format!(
            "INSERT INTO metadata_attempts ({col}, service, outcome) VALUES (?1, ?2, ?3)
             ON CONFLICT ({col}, service) WHERE {col} IS NOT NULL DO UPDATE SET outcome = excluded.outcome, attempted_at = unixepoch()"
        ),
        params![id, service, outcome],
    )?;
    Ok(())
}

/// Whether `service` was asked about the item at or after `since` (unix s).
pub fn attempted_since(conn: &Connection, target: MetaTarget, service: &str, since: i64) -> AppResult<bool> {
    let (col, id) = target.column();
    Ok(conn.query_row(
        &format!("SELECT EXISTS (SELECT 1 FROM metadata_attempts WHERE {col} = ?1 AND service = ?2 AND attempted_at >= ?3)"),
        params![id, service, since],
        |r| r.get(0),
    )?)
}

/// Forgets lookups for an item, so it is identified again (after a correction).
pub fn forget_attempts(conn: &Connection, target: MetaTarget) -> AppResult<()> {
    let (col, id) = target.column();
    conn.execute(&format!("DELETE FROM metadata_attempts WHERE {col} = ?1"), [id])?;
    Ok(())
}

/// The user corrects what an item is: its title and/or year. Automatic
/// matches are dropped and the item is identified again from the correction.
pub fn correct(conn: &Connection, target: MetaTarget, title: Option<&str>, year: Option<i32>) -> AppResult<()> {
    let title = title.map(str::trim).filter(|t| !t.is_empty());
    set_override(conn, target, MetaField::Title, title.map(Value::from).as_ref())?;
    set_override(conn, target, MetaField::Year, year.map(Value::from).as_ref())?;
    let (col, id) = target.column();
    conn.execute(&format!("DELETE FROM metadata_matches WHERE {col} = ?1 AND status <> 'confirmed'"), [id])?;
    forget_attempts(conn, target)
}

fn digits(v: Option<String>) -> Option<String> {
    v.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty() && s.len() <= 12 && s.chars().all(|c| c.is_ascii_digit()) && s != "0")
}

/// What the library knows about an item, for matching: the (corrected) title
/// and year, other titles and languages its listings state, and identifiers
/// its listings carry.
pub fn local_item(conn: &Connection, target: MetaTarget) -> AppResult<LocalItem> {
    let (table, variants, col, id) = target.tables();
    let (corrected, stored, year): (Option<String>, String, Option<i32>) = conn.query_row(
        &format!(
            "SELECT (SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.{col} = t.id AND o.field = 'title'), t.title,
                    coalesce((SELECT json_extract(o.value, '$') FROM metadata_overrides o WHERE o.{col} = t.id AND o.field = 'year'), t.year)
             FROM {table} t WHERE t.id = ?1"
        ),
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    // A user's correction is used as written. A stored title is cleaned
    // again: rows saved by an older build can still carry tags ("[MULTI-SUB]",
    // "(VOSTFR)") until the next import, and a search with them finds nothing.
    let (title, year) = match corrected {
        Some(t) => (t, year),
        None => {
            let parsed = title::parse(&stored);
            let title = if parsed.title.trim().is_empty() { stored.trim().to_owned() } else { parsed.title };
            (title, year.or(parsed.year))
        }
    };
    let mut alternates: Vec<String> = Vec::new();
    let mut languages: Vec<String> = Vec::new();
    let mut ids: Vec<ExternalId> = Vec::new();
    let scheme = if target.kind() == MediaKind::Movie { "tmdb-movie" } else { "tmdb-tv" };
    let mut stmt = conn.prepare_cached(&format!(
        "SELECT title, language,
                CAST(coalesce(json_extract(raw, '$.tmdb'), json_extract(raw, '$.tmdb_id')) AS TEXT)
         FROM {variants} WHERE {col} = ?1 LIMIT 50"
    ))?;
    let rows = stmt.query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, Option<String>>(2)?)))?;
    for row in rows {
        let (listing, language, tmdb) = row?;
        let parsed = title::parse(&listing);
        for alt in parsed.alternates {
            if alt != title && !alternates.contains(&alt) {
                alternates.push(alt);
            }
        }
        for l in [language, parsed.language].into_iter().flatten() {
            if !languages.contains(&l) {
                languages.push(l);
            }
        }
        if let Some(value) = digits(tmdb) {
            let id = ExternalId { scheme: scheme.into(), value };
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    }
    // Listings that disagree on the identifier: none of them is trusted.
    if ids.len() > 1 {
        ids.clear();
    }
    Ok(LocalItem { kind: target.kind(), title, alternates, year, languages, ids })
}

#[cfg(test)]
mod tests;

/* ------------------------------------------------------------- display */

/// Hosts whose pages the interface may open for attribution (record pages
/// and licence texts). Anything else is refused.
const SOURCE_HOSTS: &[&str] = &[
    "www.tvmaze.com",
    "tvmaze.com",
    "www.wikidata.org",
    "wikidata.org",
    "creativecommons.org",
    "www.themoviedb.org",
    "themoviedb.org",
    // Licences and source of the libraries TUNR ships (Settings › About).
    "mpv.io",
    "ffmpeg.org",
    "www.gnu.org",
];

/// The URL, normalised, when it is an https page of a metadata source.
pub fn source_page(url: &str) -> Option<String> {
    let u = reqwest::Url::parse(url).ok()?;
    let host = u.host_str()?;
    (u.scheme() == "https" && u.username().is_empty() && u.password().is_none() && u.port().is_none() && SOURCE_HOSTS.contains(&host))
        .then(|| u.to_string())
}

/// Whose rating counts when several services rate a title: TMDB (films and
/// series, the most votes), then TVmaze, then any other.
pub fn rating_rank(service: &str) -> u8 {
    match service {
        tmdb::SERVICE => 0,
        tvmaze::SERVICE => 1,
        _ => 2,
    }
}

/// `rating_rank` as SQL, over a `service` column.
pub const RATING_RANK_SQL: &str = "CASE service WHEN 'tmdb' THEN 0 WHEN 'tvmaze' THEN 1 ELSE 2 END";

/// Name, licence and credit line of a service, for display.
pub fn service_label(service: &str) -> (&'static str, &'static str, Option<&'static str>) {
    match service {
        tvmaze::SERVICE => ("TVmaze", "CC BY-SA 4.0", Some("Data and images from TVmaze (CC BY-SA)")),
        wikidata::SERVICE => ("Wikidata", "CC0", Some("Identification data from Wikidata (CC0)")),
        tmdb::SERVICE => ("TMDB", "TMDB API terms", Some(tmdb::ATTRIBUTION)),
        _ => ("External catalogue", "", None),
    }
}

/// One match as the interface shows it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MatchView {
    pub service: String,
    pub name: String,
    pub external_id: String,
    /// The record's page (attribution link).
    pub url: Option<String>,
    pub status: MatchStatus,
    pub confidence: f64,
    /// What the match rests on ("title", "year 1995", "identifier imdb:…").
    pub evidence: Vec<String>,
    /// "automatic" or "user".
    pub method: String,
    /// The record's own title and year, to compare with the listing.
    pub title: String,
    pub year: Option<i32>,
    pub license: String,
    pub attribution: Option<String>,
}

/// A rating with where it comes from; only from a verified match.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourcedRating {
    pub value: f64,
    pub scale: f64,
    pub source: String,
    pub url: Option<String>,
}

/// Field values with the source each came from.
#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MetadataView {
    /// Verified matches (automatic or confirmed), best first.
    pub matches: Vec<MatchView>,
    /// A plausible record waiting for the user's confirmation; never used for display.
    pub suggestion: Option<MatchView>,
    pub rating: Option<SourcedRating>,
    /// External values, for fields the sources left empty, with their source name.
    pub genres: Vec<String>,
    pub genres_source: Option<String>,
    pub overview: Option<String>,
    pub overview_source: Option<String>,
    pub year: Option<i32>,
    pub year_source: Option<String>,
    pub poster: Option<String>,
    pub poster_large: Option<String>,
    pub poster_source: Option<String>,
    /// The user's corrections, if any.
    pub corrected_title: Option<String>,
    pub corrected_year: Option<i32>,
}

fn match_view(m: &StoredMatch) -> MatchView {
    let (name, license, attribution) = service_label(&m.service);
    let rec = m.record.as_ref();
    MatchView {
        service: m.service.clone(),
        name: name.into(),
        external_id: m.external_id.clone(),
        url: rec.and_then(|r| r.url.clone()),
        status: m.status,
        confidence: m.confidence,
        evidence: m.provenance.get("evidence").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default(),
        method: m.provenance.get("method").and_then(Value::as_str).unwrap_or("automatic").to_owned(),
        title: rec.map(|r| r.title.clone()).unwrap_or_default(),
        year: rec.and_then(|r| r.year),
        license: license.into(),
        attribution: attribution.map(str::to_owned),
    }
}

/// What verified external records add to an item, and every match's provenance.
pub fn item_view(conn: &Connection, target: MetaTarget) -> AppResult<MetadataView> {
    let all = stored_matches(conn, target)?;
    let mut v = MetadataView {
        corrected_title: override_value(conn, target, MetaField::Title)?.and_then(|x| x.as_str().map(str::to_owned)),
        corrected_year: override_value(conn, target, MetaField::Year)?.and_then(|x| x.as_i64()).map(|y| y as i32),
        ..MetadataView::default()
    };
    // Whose rating is shown so far (see `rating_rank`).
    let mut rating_from: Option<u8> = None;
    for m in &all {
        if !m.verified() {
            if v.suggestion.is_none() {
                v.suggestion = Some(match_view(m));
            }
            continue;
        }
        v.matches.push(match_view(m));
        let Some(r) = &m.record else { continue };
        let name = service_label(&m.service).0.to_owned();
        if let Some(rt) = &r.rating {
            let rank = rating_rank(&m.service);
            if rating_from.map_or(true, |best| rank < best) {
                rating_from = Some(rank);
                v.rating = Some(SourcedRating { value: rt.value, scale: rt.scale, source: name.clone(), url: r.url.clone() });
            }
        }
        if v.genres.is_empty() && !r.genres.is_empty() && r.genres.iter().all(|g| !g.starts_with('Q')) {
            v.genres = r.genres.clone();
            v.genres_source = Some(name.clone());
        }
        if v.overview.is_none() && r.overview.is_some() {
            v.overview = r.overview.clone();
            v.overview_source = Some(name.clone());
        }
        if v.year.is_none() && r.year.is_some() {
            v.year = r.year;
            v.year_source = Some(name.clone());
        }
        // Artwork only from services whose terms allow showing it (TVmaze).
        if v.poster.is_none() && m.service == tvmaze::SERVICE && r.poster.is_some() {
            v.poster = r.poster.clone();
            v.poster_large = r.poster_large.clone().or_else(|| r.poster.clone());
            v.poster_source = Some(name);
        }
    }
    Ok(v)
}
