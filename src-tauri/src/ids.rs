//! Typed identifiers and normalized content identities.
//!
//! * Row ids (`ChannelId`, `MovieVariantId`, …) are distinct types so a movie
//!   id can never be passed where a channel id is expected. They serialize as
//!   plain numbers.
//! * Entity ids that are created outside SQLite (providers, playlists, jobs)
//!   are UUID v4 strings, validated on the way in.
//! * Identity keys decide when two provider entries are the same real-world
//!   item: "FR: TF1 HD" and "TF1 FHD" are both channel `tf1`, "Amélie (2001)"
//!   and "AMELIE" with year 2001 are the same movie.

use std::sync::LazyLock;

use regex::Regex;
use rusqlite::types::{FromSql, FromSqlResult, ToSql, ToSqlOutput, ValueRef};
use serde::{Deserialize, Serialize};
use ts_rs::TS;
use unicode_normalization::char::is_combining_mark;
use unicode_normalization::UnicodeNormalization;

use crate::error::{AppError, AppResult};

macro_rules! row_id {
    ($($(#[$doc:meta])* $name:ident),+ $(,)?) => {$(
        $(#[$doc])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, TS)]
        #[ts(export)]
        pub struct $name(#[ts(type = "number")] pub i64);

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_i64(self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                i64::deserialize(d).map(Self)
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                self.0.to_sql()
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                i64::column_result(value).map(Self)
            }
        }
    )+};
}

row_id!(
    CategoryId,
    ChannelId,
    ChannelVariantId,
    ProgramId,
    MovieId,
    MovieVariantId,
    SeriesId,
    SeriesSourceId,
    SeasonId,
    EpisodeId,
    EpisodeVariantId,
    DownloadId,
    RecordingId,
    HistoryId,
);

macro_rules! uuid_id {
    ($($name:ident),+ $(,)?) => {$(
        #[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, TS)]
        #[ts(export, type = "string")]
        pub struct $name(String);

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
                s.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                let s = String::deserialize(d)?;
                Self::parse(&s).map_err(serde::de::Error::custom)
            }
        }

        impl $name {
            pub fn new() -> Self {
                Self(uuid::Uuid::new_v4().to_string())
            }

            pub fn parse(s: &str) -> AppResult<Self> {
                uuid::Uuid::parse_str(s)
                    .map(|u| Self(u.to_string()))
                    .map_err(|_| AppError::InvalidInput(format!("invalid {} id", stringify!($name))))
            }

            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl Default for $name {
            fn default() -> Self {
                Self::new()
            }
        }

        impl TryFrom<String> for $name {
            type Error = AppError;
            fn try_from(s: String) -> AppResult<Self> {
                Self::parse(&s)
            }
        }

        impl From<$name> for String {
            fn from(id: $name) -> String {
                id.0
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl ToSql for $name {
            fn to_sql(&self) -> rusqlite::Result<ToSqlOutput<'_>> {
                self.0.to_sql()
            }
        }

        impl FromSql for $name {
            fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
                String::column_result(value).map(Self)
            }
        }
    )+};
}

uuid_id!(ProviderId, PlaylistId, JobId);

/* ------------------------------------------------------------ identity keys */

/// Leading country / provider tags: "FR:", "UK |", "[DE]", "|AR|", "(US) ".
static PREFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:[\[(|]\s*[A-Za-z]{2,3}\s*[\])|]|[A-Za-z]{2,3}\s*[:|]|[A-Za-z]{2,3}\s+-)\s*").expect("prefix regex"));

/// A title for display: without a leading country / language tag ("FR: Heat" →
/// "Heat"), which the variant keeps as its language. Kept when nothing
/// meaningful follows the tag.
pub fn strip_tag(title: &str) -> &str {
    match PREFIX.find(title) {
        Some(m) if title[m.end()..].trim().chars().count() >= 2 => title[m.end()..].trim(),
        _ => title,
    }
}

/// A leading stream quality, alone or beside a country / provider tag:
/// "4K-EN - ", "EN-4K | ", "[UHD] ", "4K: ", "4K-TOP - ".
static QUALITY_PREFIX: LazyLock<Regex> = LazyLock::new(|| {
    const QUALITY: &str = "(?i:4k|8k|uhd|fhd|hd|sd|2160p|1080p|720p)";
    Regex::new(&format!(r"^\s*[\[(|]?\s*(?:({QUALITY})(?:[\s_-]+([A-Z]{{2,5}})\+?)?|([A-Z]{{2,5}})\+?[_-]({QUALITY}))\s*(?:[\])|:]|\s-)\s*"))
        .expect("quality prefix regex")
});

/// The leading quality of a listing: (quality, tag beside it, the rest).
/// "4K-EN - Heat" gives ("4K", "EN", "Heat"). None when nothing meaningful
/// follows. Identity keys keep these words (favourites hang on them): it is
/// for titles shown, and for telling a listing's language.
pub fn quality_prefix(title: &str) -> Option<(&str, Option<&str>, &str)> {
    let c = QUALITY_PREFIX.captures(title)?;
    let rest = title[c.get(0)?.end()..].trim();
    let quality = c.get(1).or_else(|| c.get(4))?.as_str();
    (rest.chars().count() >= 2).then(|| (quality, c.get(2).or_else(|| c.get(3)).map(|m| m.as_str()), rest))
}

/// Release-year suffix "(1999)" or "[1999]".
/// Optionally followed by release markers: "Heat (1995) MULTI 1080p".
static YEAR_SUFFIX: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"[\[(]\s*((?:19|20)\d{2})\s*[\])]((?:[\s._-]+[A-Za-z0-9+]+)*)\s*$").expect("year regex"));

/// Words that describe a stream, not the content.
const NOISE: &[&str] = &[
    "hd", "fhd", "uhd", "sd", "4k", "8k", "hevc", "h264", "h265", "x264", "x265", "1080p", "720p", "2160p", "1080i", "hdr",
    "hdr10", "vip", "backup", "raw", "multi", "multisub", "vostfr", "50fps", "60fps",
];

/// Lowercase, strip accents and punctuation, drop stream-quality words.
pub fn normalize_title(input: &str) -> String {
    let unprefixed = match PREFIX.find(input) {
        // Only strip a prefix when something meaningful follows it.
        Some(m) if input[m.end()..].trim().chars().count() >= 2 => &input[m.end()..],
        _ => input,
    };
    let folded: String = unprefixed
        .nfkd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .map(|c| if c.is_alphanumeric() { c } else { ' ' })
        .collect();
    let words: Vec<&str> = folded.split_whitespace().filter(|w| !NOISE.contains(w)).collect();
    if words.is_empty() {
        // Everything was "noise" (e.g. a channel literally called "HD"): keep the folded text.
        folded.split_whitespace().collect::<Vec<_>>().join(" ")
    } else {
        words.join(" ")
    }
}

/// Splits a trailing "(1999)" from a title.
/// A stream-quality or language word ("1080p", "MULTI", "VOSTFR"), or nothing.
fn is_marker(word: &str) -> bool {
    let w = word.to_ascii_lowercase();
    w.is_empty() || NOISE.contains(&w.as_str()) || LANGUAGE_WORDS.iter().any(|(m, _)| *m == w)
}

pub fn split_year(title: &str) -> (&str, Option<i32>) {
    match YEAR_SUFFIX.captures(title) {
        // Only markers may follow the year; "Movie (1999) Part 2" keeps its title.
        Some(c) if c.get(2).map_or(true, |t| t.as_str().split(|ch: char| !ch.is_alphanumeric() && ch != '+').all(is_marker)) => {
            let whole = c.get(0).expect("match");
            (title[..whole.start()].trim_end(), c.get(1).and_then(|y| y.as_str().parse().ok()))
        }
        _ => (title, None),
    }
}

/// A channel's identity: its guide id when it has one (two channels sharing a
/// name but not a guide id stay distinct), otherwise its normalized name.
/// Channels group only when they are the same feed: the same guide id, or the same
/// name *and* the same country / language tag. "FR: Canal+ Sport" and
/// "PL: Canal+ Sport" stay apart; "TF1 HD" and "TF1 SD" become variants of one channel.
pub fn channel_identity(name: &str, epg_id: Option<&str>) -> String {
    match (epg_id.map(str::trim).filter(|e| !e.is_empty()), region_tag(name)) {
        (Some(e), _) => format!("channel:epg:{}", e.to_lowercase()),
        (None, Some(tag)) => format!("channel:{tag}:{}", normalize_title(name)),
        (None, None) => format!("channel:{}", normalize_title(name)),
    }
}

/// Leading country / provider tag, captured: "FR:", "UK |", "[DE]", "|AR|", "(US) ".
static TAG: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*(?:[\[(|]\s*([A-Za-z]{2,3})\s*[\])|]|([A-Za-z]{2,3})\s*[:|]|([A-Za-z]{2,3})\s+-)\s*\S").expect("tag regex"));

/// The leading tag of a name, lowercased ("FR: TF1" → "fr").
pub fn region_tag(name: &str) -> Option<String> {
    let c = TAG.captures(name)?;
    let m = c.get(1).or_else(|| c.get(2)).or_else(|| c.get(3))?;
    Some(m.as_str().to_ascii_lowercase())
}

/// Release markers naming the audio or subtitle language.
const LANGUAGE_WORDS: &[(&str, &str)] = &[
    ("multi", "multi"),
    ("multisub", "multi"),
    ("vostfr", "vostfr"),
    ("vost", "vostfr"),
    ("vf", "fr"),
    ("vff", "fr"),
    ("vfq", "fr"),
    ("french", "fr"),
    ("truefrench", "fr"),
    ("english", "en"),
    ("eng", "en"),
    ("german", "de"),
    ("deutsch", "de"),
    ("ita", "it"),
    ("italian", "it"),
    ("spanish", "es"),
    ("castellano", "es"),
    ("latino", "es"),
    ("arabic", "ar"),
    ("turkish", "tr"),
    ("dubbed", "dub"),
];

/// Tags whose language is unambiguous. Others (CA, BE, CH, IN, EX-YU …) give none.
const TAG_LANGUAGES: &[(&str, &str)] = &[
    ("fr", "fr"),
    ("fra", "fr"),
    ("en", "en"),
    ("eng", "en"),
    ("uk", "en"),
    ("gb", "en"),
    ("us", "en"),
    ("usa", "en"),
    ("de", "de"),
    ("deu", "de"),
    ("ger", "de"),
    // Georgia's code, but IPTV lists use it for German ("GE| Mr. Robot").
    ("ge", "de"),
    ("es", "es"),
    ("esp", "es"),
    ("it", "it"),
    ("ita", "it"),
    ("pt", "pt"),
    ("br", "pt"),
    ("nl", "nl"),
    ("pl", "pl"),
    ("tr", "tr"),
    ("ar", "ar"),
    ("ara", "ar"),
    ("ru", "ru"),
    ("gr", "el"),
    ("ro", "ro"),
    ("se", "sv"),
    ("no", "no"),
    ("dk", "da"),
    ("fi", "fi"),
];

/// The language a release marker names ("multi", "vostfr", "french" → "fr").
pub fn language_marker(word: &str) -> Option<&'static str> {
    LANGUAGE_WORDS.iter().find(|(w, _)| *w == word).map(|(_, l)| *l)
}

/// The language an unambiguous country tag implies ("fr" → "fr", "uk" → "en").
pub fn tag_language(tag: &str) -> Option<&'static str> {
    TAG_LANGUAGES.iter().find(|(t, _)| *t == tag).map(|(_, l)| *l)
}

/// Language a provider advertises in a name: an explicit marker ("MULTI", "VOSTFR",
/// "FRENCH") wins over the country tag. `None` when nothing says.
pub fn detect_language(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    for word in lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()) {
        if let Some((_, lang)) = LANGUAGE_WORDS.iter().find(|(w, _)| *w == word) {
            return Some(lang);
        }
    }
    let tag = region_tag(name).or_else(|| quality_prefix(name)?.1.map(str::to_ascii_lowercase))?;
    TAG_LANGUAGES.iter().find(|(t, _)| *t == tag).map(|(_, l)| *l)
}

/// Identity of a film: normalized title and year. A title alone is not enough
/// to say two sources list the same film ("Dune"), so without a year the
/// identity is scoped to the listing source (`playlist`): its own versions
/// still merge, other sources' listings stay separate items.
pub fn movie_identity(title: &str, year: Option<i32>, playlist: &str) -> String {
    identity("movie", title, year, playlist)
}

/// Identity of a series; same rule as [`movie_identity`].
pub fn series_identity(title: &str, year: Option<i32>, playlist: &str) -> String {
    identity("series", title, year, playlist)
}

fn identity(kind: &str, title: &str, year: Option<i32>, playlist: &str) -> String {
    let (bare, title_year) = split_year(title);
    match year.or(title_year) {
        Some(y) => format!("{kind}:{}:{y}", normalize_title(bare)),
        None => format!("{kind}:{}:-:{playlist}", normalize_title(bare)),
    }
}

/// Stream quality advertised in a name, normalized to 4K / FHD / HD / SD.
pub fn detect_quality(name: &str) -> Option<&'static str> {
    let lower = name.to_lowercase();
    let words: Vec<&str> = lower.split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).collect();
    let has = |w: &[&str]| words.iter().any(|x| w.contains(x));
    if has(&["4k", "uhd", "2160p", "8k"]) {
        Some("4K")
    } else if has(&["fhd", "1080p", "1080i"]) {
        Some("FHD")
    } else if has(&["hd", "720p"]) {
        Some("HD")
    } else if has(&["sd", "480p", "576p"]) {
        Some("SD")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn row_ids_are_numbers_on_the_wire() {
        assert_eq!(serde_json::to_string(&ChannelId(42)).unwrap(), "42");
        assert_eq!(serde_json::from_str::<MovieId>("7").unwrap(), MovieId(7));
    }

    #[test]
    fn uuid_ids_validate() {
        let id = ProviderId::new();
        assert_eq!(ProviderId::parse(id.as_str()).unwrap(), id);
        assert!(ProviderId::parse("not-a-uuid").is_err());
        assert!(serde_json::from_str::<PlaylistId>("\"nope\"").is_err());
        let round: JobId = serde_json::from_str(&serde_json::to_string(&JobId::new()).unwrap()).unwrap();
        assert_eq!(round.as_str().len(), 36);
    }

    #[test]
    fn channel_identity_ignores_tag_style_quality_and_case() {
        let a = channel_identity("FR: TF1 HD", None);
        assert_eq!(a, channel_identity("[FR] tf1", None));
        assert_eq!(a, channel_identity("|FR| TF1 4K", None));
        assert_eq!(channel_identity("TF1 HD", None), channel_identity("TF1 FHD", None));
        assert_ne!(a, channel_identity("FR: TF1 Séries Films", None));
        // Conservative: a different country, or no country at all, is not the same feed.
        assert_ne!(channel_identity("FR: Canal+ Sport", None), channel_identity("PL: Canal+ Sport", None));
        assert_ne!(a, channel_identity("TF1", None));
        // Same name, different guide ids: different channels.
        assert_ne!(channel_identity("Sport 1", Some("sport1.de")), channel_identity("Sport 1", Some("sport1.hu")));
        assert_eq!(channel_identity("Sport 1 HD", Some("Sport1.de")), channel_identity("SPORT 1", Some("sport1.de")));
    }

    #[test]
    fn identities_fold_accents_and_punctuation() {
        assert_eq!(normalize_title("Amélie: Le Fabuleux—Destin"), "amelie le fabuleux destin");
        assert_eq!(movie_identity("Amélie (2001)", None, "a"), movie_identity("AMELIE", Some(2001), "b"));
        assert_ne!(movie_identity("Dune", Some(1984), "a"), movie_identity("Dune", Some(2021), "a"));
        assert_eq!(series_identity("The Office (US)", None, "a"), series_identity("the office us", None, "a"));
        // Without a year, only one source's listings are taken to be the same title.
        assert_ne!(movie_identity("Dune", None, "a"), movie_identity("Dune", None, "b"));
        assert_ne!(series_identity("The Office", None, "a"), series_identity("The Office", None, "b"));
    }

    #[test]
    fn short_names_are_not_eaten_by_prefix_rule() {
        // "M6" is a real channel name, not a country prefix.
        assert_eq!(normalize_title("M6"), "m6");
        assert_eq!(normalize_title("HD"), "hd");
    }

    #[test]
    fn quality_detection() {
        assert_eq!(detect_quality("Canal+ 4K"), Some("4K"));
        assert_eq!(detect_quality("BBC One FHD"), Some("FHD"));
        assert_eq!(detect_quality("Arte HD"), Some("HD"));
        assert_eq!(detect_quality("Shard News"), None);
    }

    #[test]
    fn language_detection() {
        assert_eq!(detect_language("FR: Heat (1995)"), Some("fr"));
        assert_eq!(detect_language("Heat MULTI 1080p"), Some("multi"));
        assert_eq!(detect_language("UK: Heat VOSTFR"), Some("vostfr"), "an explicit marker wins over the tag");
        assert_eq!(detect_language("|EN| BBC One"), Some("en"));
        assert_eq!(detect_language("GE| Mr. Robot"), Some("de"), "how IPTV lists mark German");
        assert_eq!(detect_language("4K-EN - Heat"), Some("en"), "the language behind a leading quality");
        assert_eq!(detect_language("4K-TOP - Heat"), None);
        assert_eq!(detect_language("CA: CBC"), None, "ambiguous country tags say nothing");
        assert_eq!(detect_language("Heat"), None);
        assert_eq!(detect_language("M6"), None, "a short name is not a tag");
        assert_eq!(region_tag("M6"), None);
        assert_eq!(region_tag("[DE] ZDF"), Some("de".into()));
    }

    #[test]
    fn tag_stripping() {
        assert_eq!(strip_tag("FR: Heat"), "Heat");
        assert_eq!(strip_tag("[UK] The Office"), "The Office");
        assert_eq!(strip_tag("FR: X"), "FR: X");
        assert_eq!(strip_tag("Heat"), "Heat");
    }

    #[test]
    fn year_split() {
        assert_eq!(split_year("Heat (1995)"), ("Heat", Some(1995)));
        assert_eq!(split_year("Blade Runner 2049"), ("Blade Runner 2049", None));
        assert_eq!(split_year("Heat (1995) MULTI 1080p"), ("Heat", Some(1995)));
        assert_eq!(split_year("Heat (1995) VOSTFR"), ("Heat", Some(1995)));
        assert_eq!(split_year("Movie (1999) Part 2"), ("Movie (1999) Part 2", None), "only markers may follow the year");
    }
}
