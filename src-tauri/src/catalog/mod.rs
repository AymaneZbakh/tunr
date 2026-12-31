//! Catalog service: the only code that reads or writes catalog tables.
//!
//! * [`write`]: transactional, cancellable replacement of a playlist's content
//!   from a normalized [`CatalogBatch`] (what provider adapters produce).
//! * [`query`]: keyset-paginated listings, series detail, full-text search.
//! * [`epg`]: guide programme storage and windowed lookups.

pub mod epg;
pub mod guide;
pub mod library;
pub mod media;
pub mod merge;
pub mod discover;
pub mod home;
pub mod search;
pub mod query;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod library_tests;
#[cfg(test)]
mod personal_tests;
pub mod write;

use serde::{Deserialize, Serialize};
use serde_json::Value;
use ts_rs::TS;

use crate::error::{AppError, AppResult};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ContentKind {
    Live,
    Movie,
    Series,
}

impl ContentKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Live => "live",
            Self::Movie => "movie",
            Self::Series => "series",
        }
    }
}

/* ------------------------------------------------------------ import input */

/// One playlist's full content, normalized by a provider adapter.
/// `source_id`s are the provider's original identifiers.
#[derive(Debug, Clone, Default)]
pub struct CatalogBatch {
    pub categories: Vec<CategoryIn>,
    pub channels: Vec<ChannelIn>,
    pub movies: Vec<MovieIn>,
    pub series: Vec<SeriesIn>,
    pub episodes: Vec<EpisodeIn>,
    /// Per-row values computed before the batch reaches the writer (see
    /// [`write::prepare`]); rows without them are prepared while writing.
    pub prepared: write::Prepared,
}

#[derive(Debug, Clone)]
pub struct CategoryIn {
    pub kind: ContentKind,
    pub source_id: String,
    pub name: String,
}

/// Why an entry was filed as live / movie / series. Only `Provider` and
/// `Url` are confirmed; `Metadata` is inferred from attributes or naming;
/// `Default` means nothing indicated otherwise (M3U entries default to live).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum ClassSource {
    Provider,
    Url,
    Metadata,
    #[default]
    Default,
}

impl ClassSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Provider => "provider",
            Self::Url => "url",
            Self::Metadata => "metadata",
            Self::Default => "default",
        }
    }

    pub fn is_confirmed(self) -> bool {
        matches!(self, Self::Provider | Self::Url)
    }
}

#[derive(Debug, Clone, Default)]
pub struct ChannelIn {
    pub source_id: String,
    pub name: String,
    pub number: Option<i64>,
    pub category: Option<String>,
    pub logo: Option<String>,
    pub epg_id: Option<String>,
    pub catchup_days: i64,
    /// How to reach the stream (never a credential-bearing URL for API providers).
    pub locator: Value,
    pub raw: Value,
    pub class_source: ClassSource,
}

#[derive(Debug, Clone, Default)]
pub struct MovieIn {
    pub source_id: String,
    pub title: String,
    pub year: Option<i32>,
    pub category: Option<String>,
    pub poster: Option<String>,
    pub overview: Option<String>,
    pub rating: Option<f64>,
    pub runtime_min: Option<i32>,
    pub added_at: Option<i64>,
    pub container: Option<String>,
    pub locator: Value,
    pub raw: Value,
    pub class_source: ClassSource,
}

#[derive(Debug, Clone, Default)]
pub struct SeriesIn {
    pub source_id: String,
    pub title: String,
    pub year: Option<i32>,
    pub category: Option<String>,
    pub poster: Option<String>,
    pub overview: Option<String>,
    pub rating: Option<f64>,
    pub added_at: Option<i64>,
    pub raw: Value,
    pub class_source: ClassSource,
}

#[derive(Debug, Clone, Default)]
pub struct EpisodeIn {
    /// Provider id of the series this episode belongs to.
    pub series_source_id: String,
    pub source_id: String,
    pub season: i32,
    pub number: i32,
    pub title: String,
    pub overview: Option<String>,
    pub air_date: Option<String>,
    pub runtime_min: Option<i32>,
    pub still: Option<String>,
    pub container: Option<String>,
    pub locator: Value,
    pub raw: Value,
    pub class_source: ClassSource,
}

/// Outcome of a playlist import.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct ImportSummary {
    pub categories: u32,
    pub channels: u32,
    pub movies: u32,
    pub series: u32,
    pub episodes: u32,
    /// Entries skipped because the playlist repeated a provider id.
    pub duplicates: u32,
    /// Entries skipped because they referenced something missing (e.g. an
    /// episode of an unknown series).
    pub skipped: u32,
    /// Playlist lines that could not be understood (see the import report).
    pub malformed: u32,
}

/* ---------------------------------------------------------------- paging */

pub const DEFAULT_PAGE: u32 = 200;
pub const MAX_PAGE: u32 = 1000;

/// Keyset position: the last row's sort key and id.
#[derive(Debug, Clone, PartialEq)]
pub enum CursorKey {
    Int(i64),
    Text(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Cursor {
    pub key: CursorKey,
    pub id: i64,
}

impl Cursor {
    pub fn int(key: i64, id: i64) -> Self {
        Self { key: CursorKey::Int(key), id }
    }

    pub fn encode(&self) -> String {
        match &self.key {
            CursorKey::Int(k) => format!("i:{k}:{}", self.id),
            // Text last, so it may contain any character.
            CursorKey::Text(t) => format!("t:{}:{t}", self.id),
        }
    }

    pub fn decode(s: &str) -> AppResult<Self> {
        let bad = || AppError::InvalidInput("invalid page cursor".into());
        let mut parts = s.splitn(3, ':');
        let (tag, a, b) = (parts.next().ok_or_else(bad)?, parts.next().ok_or_else(bad)?, parts.next().ok_or_else(bad)?);
        match tag {
            "i" => Ok(Self { key: CursorKey::Int(a.parse().map_err(|_| bad())?), id: b.parse().map_err(|_| bad())? }),
            "t" => Ok(Self { key: CursorKey::Text(b.to_owned()), id: a.parse().map_err(|_| bad())? }),
            _ => Err(bad()),
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum SortOrder {
    /// The provider's own order.
    #[default]
    Position,
    /// Alphabetical.
    Title,
    /// Most recently added first (movies and series).
    Recent,
    /// The user's own order (favourite channels; others fall back to provider order).
    Custom,
}

#[derive(Debug, Clone, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PageQuery {
    pub playlist_id: crate::ids::PlaylistId,
    pub category_id: Option<crate::ids::CategoryId>,
    pub sort: Option<SortOrder>,
    /// Indexed full-text filter on titles.
    pub search: Option<String>,
    /// Opaque cursor from the previous page's `nextCursor`.
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

impl PageQuery {
    pub fn limit(&self) -> u32 {
        self.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE)
    }

    pub fn new(playlist_id: crate::ids::PlaylistId) -> Self {
        Self { playlist_id, category_id: None, sort: None, search: None, cursor: None, limit: None }
    }
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Page<T: TS> {
    pub items: Vec<T>,
    /// Present when more rows follow.
    pub next_cursor: Option<String>,
}

/* ----------------------------------------------------------------- views */

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CategoryRow {
    pub id: crate::ids::CategoryId,
    pub kind: ContentKind,
    pub name: String,
    pub items: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ChannelRow {
    pub variant_id: crate::ids::ChannelVariantId,
    pub channel_id: crate::ids::ChannelId,
    pub name: String,
    pub number: Option<i64>,
    pub logo: Option<String>,
    pub epg_id: Option<String>,
    pub quality: Option<String>,
    pub category_id: Option<crate::ids::CategoryId>,
    pub catchup_days: i64,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct MovieRow {
    pub variant_id: crate::ids::MovieVariantId,
    pub movie_id: crate::ids::MovieId,
    /// Effective title (a user override wins over provider data).
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    pub quality: Option<String>,
    pub category_id: Option<crate::ids::CategoryId>,
    /// Unix seconds.
    #[ts(type = "number | null")]
    pub added_at: Option<i64>,
    pub favorite: bool,
    /// 0–1 watch progress.
    pub progress: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SeriesRow {
    pub source_row_id: crate::ids::SeriesSourceId,
    pub series_id: crate::ids::SeriesId,
    pub title: String,
    pub year: Option<i32>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    pub category_id: Option<crate::ids::CategoryId>,
    #[ts(type = "number | null")]
    pub added_at: Option<i64>,
    pub favorite: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EpisodeRow {
    pub episode_id: crate::ids::EpisodeId,
    pub number: i32,
    pub title: String,
    pub overview: Option<String>,
    pub air_date: Option<String>,
    pub runtime_min: Option<i32>,
    pub still: Option<String>,
    /// How many playlists offer this episode.
    pub variants: u32,
    pub progress: Option<f64>,
    /// The versions enabled sources offer, with their language.
    pub versions: Vec<EpisodeVersion>,
}

/// One source's copy of an episode.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct EpisodeVersion {
    pub variant_id: crate::ids::EpisodeVariantId,
    /// What the copy or the series listing it came from states ("en", "multi"…), lower case.
    pub language: Option<String>,
    /// The episode's name as this copy gives it, without the series name or
    /// episode number around it; none when it gives only those.
    pub title: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SeasonRow {
    pub season_id: crate::ids::SeasonId,
    pub number: i32,
    pub name: Option<String>,
    pub episodes: Vec<EpisodeRow>,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SeriesDetail {
    pub series_id: crate::ids::SeriesId,
    pub title: String,
    pub year: Option<i32>,
    pub overview: Option<String>,
    pub poster: Option<String>,
    pub rating: Option<f64>,
    pub favorite: bool,
    pub seasons: Vec<SeasonRow>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum SearchKind {
    Channel,
    Movie,
    Series,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SearchHit {
    pub kind: SearchKind,
    #[ts(type = "number")]
    pub item_id: i64,
    pub title: String,
}
