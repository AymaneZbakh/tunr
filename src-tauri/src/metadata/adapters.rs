//! Metadata sources behind one interface. Each declares its licence and
//! whether it may be used in a commercial application; only sources whose
//! terms allow that use are ever queried.
//!
//! | Source            | Data licence            | Commercial use            | Network |
//! |-------------------|-------------------------|---------------------------|---------|
//! | Provider          | the source's own listing| it is the user's source   | no      |
//! | TVmaze            | CC BY-SA 4.0            | allowed, with attribution | yes     |
//! | Wikidata          | CC0 (structured data)   | allowed                   | yes     |
//! | Licensed provider | per contract            | needs a licence + key     | —       |
//! | User corrections  | the user's own          | —                         | no      |
//!
//! Wikimedia Commons images have per-file licences, so Wikidata is used for
//! identification and facts only, never artwork. Services that license their
//! API for non-commercial use only (common for film databases) are not
//! included; a commercially licensed one plugs in as a [`LicensedAdapter`].

use std::future::Future;
use std::pin::Pin;
use std::time::Duration;

use serde::Serialize;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use super::matcher::{Candidate, MediaKind};
use crate::error::AppResult;

pub type Search<'a> = Pin<Box<dyn Future<Output = AppResult<Vec<Candidate>>> + Send + 'a>>;
pub type Complete<'a> = Pin<Box<dyn Future<Output = AppResult<Candidate>> + Send + 'a>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum CommercialUse {
    /// The licence allows use in a commercial application (conditions in `license`).
    Allowed,
    /// Needs a commercial licence the user or vendor holds.
    RequiresLicense,
    /// Local data; no third-party terms apply.
    Local,
}

/// What the interface shows about a source.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct SourceInfo {
    pub id: String,
    pub name: String,
    pub kinds: Vec<MediaKind>,
    pub license: String,
    pub commercial: CommercialUse,
    /// Credit line the interface must show next to data from this source.
    pub attribution: Option<String>,
    pub homepage: Option<String>,
    /// Sends titles over the network.
    pub online: bool,
    /// Why it is not in use, when it is not.
    pub unavailable: Option<String>,
}

/// What is looked up.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Query {
    pub kind: MediaKind,
    pub title: String,
    pub year: Option<i32>,
}

pub trait MetadataAdapter: Send + Sync {
    fn info(&self) -> SourceInfo;
    /// Minimum time between two requests (rate limit).
    fn min_interval(&self) -> Duration;
    fn supports(&self, kind: MediaKind) -> bool {
        self.info().kinds.contains(&kind)
    }
    /// Records that may be the work, as the service describes them.
    fn search<'a>(&'a self, query: &'a Query, cancel: &'a CancellationToken) -> Search<'a>;
    /// Fills details only worth fetching for an accepted match (genre names …).
    fn complete<'a>(&'a self, candidate: Candidate, _cancel: &'a CancellationToken) -> Complete<'a> {
        Box::pin(async move { Ok(candidate) })
    }
}

/// A commercially licensed catalogue. Present as an interface so one can be
/// added under contract; it never makes a request without a key and a
/// licence the user has confirmed.
pub struct LicensedAdapter {
    pub name: String,
    pub api_key: Option<String>,
    pub license_confirmed: bool,
}

impl MetadataAdapter for LicensedAdapter {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: "licensed".into(),
            name: self.name.clone(),
            kinds: vec![MediaKind::Movie, MediaKind::Series],
            license: "Commercial licence required".into(),
            commercial: CommercialUse::RequiresLicense,
            attribution: None,
            homepage: None,
            online: true,
            unavailable: (self.api_key.is_none() || !self.license_confirmed)
                .then(|| "Not configured: needs a commercial licence and an API key.".into()),
        }
    }

    fn min_interval(&self) -> Duration {
        Duration::from_secs(1)
    }

    fn search<'a>(&'a self, _query: &'a Query, _cancel: &'a CancellationToken) -> Search<'a> {
        Box::pin(async { Ok(Vec::new()) })
    }
}

/// The local, non-network sources, described for the interface.
pub fn local_sources() -> Vec<SourceInfo> {
    vec![
        SourceInfo {
            id: "provider".into(),
            name: "Your sources".into(),
            kinds: vec![MediaKind::Movie, MediaKind::Series],
            license: "Data from your own playlists and accounts".into(),
            commercial: CommercialUse::Local,
            attribution: None,
            homepage: None,
            online: false,
            unavailable: None,
        },
        SourceInfo {
            id: "user".into(),
            name: "Your corrections".into(),
            kinds: vec![MediaKind::Movie, MediaKind::Series],
            license: "Your own edits; they take precedence".into(),
            commercial: CommercialUse::Local,
            attribution: None,
            homepage: None,
            online: false,
            unavailable: None,
        },
    ]
}

/// Removes HTML tags and the common entities from a service's summary.
pub fn plain_text(html: &str) -> Option<String> {
    static TAGS: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new(r"<[^>]*>").expect("tag regex"));
    let text = TAGS
        .replace_all(html, " ")
        .replace("&amp;", "&")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&nbsp;", " ");
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

/// ISO 639-1 code for a language name as services write it.
pub fn language_code(name: &str) -> Option<&'static str> {
    const NAMES: &[(&str, &str)] = &[
        ("english", "en"),
        ("french", "fr"),
        ("german", "de"),
        ("spanish", "es"),
        ("italian", "it"),
        ("portuguese", "pt"),
        ("dutch", "nl"),
        ("polish", "pl"),
        ("turkish", "tr"),
        ("arabic", "ar"),
        ("russian", "ru"),
        ("japanese", "ja"),
        ("korean", "ko"),
        ("chinese", "zh"),
        ("hindi", "hi"),
        ("swedish", "sv"),
        ("norwegian", "no"),
        ("danish", "da"),
        ("finnish", "fi"),
        ("greek", "el"),
        ("romanian", "ro"),
        ("hebrew", "he"),
    ];
    let n = name.trim().to_ascii_lowercase();
    NAMES.iter().find(|(k, _)| *k == n).map(|(_, v)| *v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn licensed_adapter_is_unavailable_until_configured() {
        let a = LicensedAdapter { name: "X".into(), api_key: Some("k".into()), license_confirmed: false };
        assert!(a.info().unavailable.is_some());
        assert_eq!(a.info().commercial, CommercialUse::RequiresLicense);
    }

    #[test]
    fn summaries_become_plain_text() {
        assert_eq!(plain_text("<p><b>Heat</b> &amp; more&nbsp;</p>").as_deref(), Some("Heat & more"));
        assert_eq!(plain_text("<p></p>"), None);
    }
}
