//! Wikidata (films and series). Structured data is CC0, so it may be used
//! for any purpose. Used for identification and facts (type, year, other
//! titles, IMDb id, genres) only: images live on Wikimedia Commons under
//! per-file licences and are not used.
//!
//! Wikimedia policy requires a User-Agent with the maker's contact details:
//! the app's support page, given when it is built ([`CONTACT`]). Without one
//! the adapter is unavailable. Requests are serial with `maxlag` as the API
//! etiquette asks.

use std::time::Duration;

use reqwest::{Client, Url};
use serde_json::Value;
use tokio_util::sync::CancellationToken;

use super::adapters::{CommercialUse, Complete, MetadataAdapter, Query, Search, SourceInfo};
use super::matcher::{Candidate, ExternalId, MediaKind};
use crate::error::{AppError, AppResult};
use crate::net::{self, RequestProfile};

pub const SERVICE: &str = "wikidata";
pub const BASE: &str = "https://www.wikidata.org/w/api.php";

/// The app's support page (a web page, never a person's address), sent to
/// Wikimedia with every request. Set when building:
/// `TUNR_CONTACT_URL=https://… npx tauri build`.
pub const CONTACT: Option<&str> = option_env!("TUNR_CONTACT_URL");
const LANGUAGES: &str = "en|fr|de|es|it|pt|nl";

/// Classes ("instance of") that are films.
const FILMS: &[&str] = &["Q11424", "Q24869", "Q202866", "Q506240", "Q93204", "Q229390", "Q24862", "Q17123180"];
/// Classes that are series.
const SERIES: &[&str] = &["Q5398426", "Q581714", "Q526877", "Q1259759", "Q63952888", "Q117467246", "Q15416"];
/// Original-language items → ISO 639-1.
const LANGUAGE_ITEMS: &[(&str, &str)] = &[
    ("Q1860", "en"),
    ("Q150", "fr"),
    ("Q188", "de"),
    ("Q1321", "es"),
    ("Q652", "it"),
    ("Q5146", "pt"),
    ("Q7411", "nl"),
    ("Q5287", "ja"),
    ("Q9176", "ko"),
    ("Q7737", "ru"),
    ("Q13955", "ar"),
    ("Q256", "tr"),
    ("Q1568", "hi"),
    ("Q7850", "zh"),
];

pub struct Wikidata {
    pub client: Client,
    pub base: String,
    /// Contact for the User-Agent, required by Wikimedia (normally [`CONTACT`]).
    pub contact: Option<String>,
}

impl Wikidata {
    fn profile(&self) -> AppResult<RequestProfile> {
        let contact = self.contact.as_deref().map(str::trim).filter(|c| !c.is_empty()).ok_or_else(|| {
            AppError::InvalidInput("this build has no contact page for the Wikidata User-Agent (TUNR_CONTACT_URL)".into())
        })?;
        Ok(RequestProfile {
            user_agent: Some(format!("TUNR/{} ({contact}) reqwest/0.12", env!("CARGO_PKG_VERSION"))),
            ..RequestProfile::default()
        })
    }

    async fn get(&self, params: &[(&str, &str)], cancel: &CancellationToken) -> AppResult<Value> {
        let mut url = Url::parse(&self.base).map_err(|e| AppError::Internal(format!("wikidata url: {e}")))?;
        {
            let mut q = url.query_pairs_mut();
            q.append_pair("format", "json").append_pair("maxlag", "5");
            for (k, v) in params {
                q.append_pair(k, v);
            }
        }
        let body = net::get_bytes(&self.client, url.as_str(), &self.profile()?, &[], cancel, 8 * 1024 * 1024).await?;
        let v = net::parse_json(&body)?;
        if let Some(code) = v.get("error").and_then(|e| e.get("code")).and_then(Value::as_str) {
            return Err(AppError::Provider(format!("Wikidata: {code}")));
        }
        Ok(v)
    }
}

fn claim_values<'a>(entity: &'a Value, property: &str) -> impl Iterator<Item = &'a Value> + 'a {
    entity
        .get("claims")
        .and_then(|c| c.get(property))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| c.get("mainsnak")?.get("datavalue")?.get("value"))
}

fn item_ids(entity: &Value, property: &str) -> Vec<String> {
    claim_values(entity, property).filter_map(|v| v.get("id")?.as_str()).map(str::to_owned).collect()
}

fn earliest_year(entity: &Value, properties: &[&str]) -> Option<i32> {
    properties
        .iter()
        .flat_map(|p| claim_values(entity, p))
        .filter_map(|v| v.get("time")?.as_str())
        .filter_map(|t| t.strip_prefix('+')?.get(..4)?.parse::<i32>().ok())
        .min()
}

/// One entity from `wbgetentities`, when it is a film or a series.
pub fn candidate(entity: &Value) -> Option<Candidate> {
    let id = entity.get("id")?.as_str()?.to_owned();
    let classes = item_ids(entity, "P31");
    let kind = if classes.iter().any(|c| FILMS.contains(&c.as_str())) {
        MediaKind::Movie
    } else if classes.iter().any(|c| SERIES.contains(&c.as_str())) {
        MediaKind::Series
    } else {
        return None;
    };
    let labels = entity.get("labels").and_then(Value::as_object);
    let label = |lang: &str| labels.and_then(|l| l.get(lang)).and_then(|l| l.get("value")).and_then(Value::as_str).map(str::to_owned);
    let mut names: Vec<String> = labels.into_iter().flatten().filter_map(|(_, l)| l.get("value")?.as_str()).map(str::to_owned).collect();
    let title = label("en").or_else(|| names.first().cloned())?;
    if let Some(aliases) = entity.get("aliases").and_then(Value::as_object) {
        for list in aliases.values().filter_map(Value::as_array) {
            names.extend(list.iter().filter_map(|a| a.get("value")?.as_str()).map(str::to_owned));
        }
    }
    let mut alternates: Vec<String> = Vec::new();
    for n in names {
        if n != title && !alternates.contains(&n) {
            alternates.push(n);
        }
    }
    let strings = |p: &str| claim_values(entity, p).filter_map(Value::as_str).map(str::to_owned).collect::<Vec<_>>();
    let mut ids: Vec<ExternalId> =
        strings("P345").into_iter().filter(|s| s.starts_with("tt")).map(|value| ExternalId { scheme: "imdb".into(), value }).collect();
    // TMDB ids, which IPTV listings often carry: P4947 (film), P4983 (series).
    let (tmdb_property, tmdb_scheme) = if kind == MediaKind::Movie { ("P4947", "tmdb-movie") } else { ("P4983", "tmdb-tv") };
    ids.extend(strings(tmdb_property).into_iter().map(|value| ExternalId { scheme: tmdb_scheme.into(), value }));
    let language = item_ids(entity, "P364")
        .iter()
        .find_map(|q| LANGUAGE_ITEMS.iter().find(|(k, _)| k == q).map(|(_, v)| (*v).to_owned()));
    Some(Candidate {
        service: SERVICE.into(),
        url: Some(format!("https://www.wikidata.org/wiki/{id}")),
        external_id: id,
        kind,
        title,
        alternates,
        year: match kind {
            MediaKind::Movie => earliest_year(entity, &["P577"]),
            MediaKind::Series => earliest_year(entity, &["P580", "P577"]),
        },
        language,
        ids,
        rating: None,
        // Genre items (Q-ids); named by `complete` once the match is accepted.
        genres: item_ids(entity, "P136"),
        overview: None,
        poster: None,
        poster_large: None,
    })
}

impl MetadataAdapter for Wikidata {
    fn info(&self) -> SourceInfo {
        SourceInfo {
            id: SERVICE.into(),
            name: "Wikidata".into(),
            kinds: vec![MediaKind::Movie, MediaKind::Series],
            license: "CC0 (structured data); no images used".into(),
            commercial: CommercialUse::Allowed,
            attribution: Some("Identification data from Wikidata (CC0)".into()),
            homepage: Some("https://www.wikidata.org".into()),
            online: true,
            unavailable: self
                .contact
                .as_deref()
                .map_or(true, |c| c.trim().is_empty())
                .then(|| "Not available in this version of TUNR.".into()),
        }
    }

    fn min_interval(&self) -> Duration {
        // Serial and unhurried, per the API etiquette.
        Duration::from_millis(1000)
    }

    fn search<'a>(&'a self, query: &'a Query, cancel: &'a CancellationToken) -> Search<'a> {
        Box::pin(async move {
            let found = self
                .get(&[("action", "wbsearchentities"), ("search", &query.title), ("language", "en"), ("type", "item"), ("limit", "10")], cancel)
                .await?;
            let ids: Vec<&str> =
                found.get("search").and_then(Value::as_array).into_iter().flatten().filter_map(|r| r.get("id")?.as_str()).collect();
            if ids.is_empty() {
                return Ok(Vec::new());
            }
            let joined = ids.join("|");
            let entities = self
                .get(&[("action", "wbgetentities"), ("ids", &joined), ("props", "labels|aliases|claims"), ("languages", LANGUAGES)], cancel)
                .await?;
            Ok(entities
                .get("entities")
                .and_then(Value::as_object)
                .into_iter()
                .flatten()
                .filter_map(|(_, e)| candidate(e))
                .filter(|c| c.kind == query.kind)
                .collect())
        })
    }

    fn complete<'a>(&'a self, mut candidate: Candidate, cancel: &'a CancellationToken) -> Complete<'a> {
        Box::pin(async move {
            let ids: Vec<String> = candidate.genres.iter().filter(|g| g.starts_with('Q')).take(8).cloned().collect();
            if ids.is_empty() {
                return Ok(candidate);
            }
            let joined = ids.join("|");
            let v = self.get(&[("action", "wbgetentities"), ("ids", &joined), ("props", "labels"), ("languages", "en")], cancel).await?;
            candidate.genres = ids
                .iter()
                .filter_map(|q| v.get("entities")?.get(q)?.get("labels")?.get("en")?.get("value")?.as_str())
                .map(|s| {
                    // "crime film" → "Crime": the class word is redundant here.
                    let s = s.trim_end_matches(" film").trim_end_matches(" television series").trim_end_matches(" series");
                    let mut c = s.chars();
                    c.next().map(|f| f.to_uppercase().chain(c).collect::<String>()).unwrap_or_default()
                })
                .filter(|s| !s.is_empty())
                .collect();
            Ok(candidate)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn claim(v: Value) -> Value {
        json!({"mainsnak": {"datavalue": {"value": v}}})
    }

    #[test]
    fn parses_films_and_skips_other_items() {
        let heat = json!({
            "id": "Q1146552",
            "labels": {"en": {"value": "Heat"}, "fr": {"value": "Heat"}, "de": {"value": "Heat"}},
            "aliases": {"en": [{"value": "Heat (1995 film)"}]},
            "claims": {
                "P31": [claim(json!({"id": "Q11424"}))],
                "P577": [claim(json!({"time": "+1996-02-15T00:00:00Z"})), claim(json!({"time": "+1995-12-15T00:00:00Z"}))],
                "P345": [claim(json!("tt0113277"))],
                "P136": [claim(json!({"id": "Q959790"}))],
                "P364": [claim(json!({"id": "Q1860"}))]
            }
        });
        let c = candidate(&heat).unwrap();
        assert_eq!((c.kind, c.title.as_str(), c.year), (MediaKind::Movie, "Heat", Some(1995)), "earliest release year");
        assert_eq!(c.ids, vec![ExternalId { scheme: "imdb".into(), value: "tt0113277".into() }]);
        assert_eq!(c.alternates, vec!["Heat (1995 film)"]);
        assert_eq!(c.language.as_deref(), Some("en"));
        assert!(c.poster.is_none() && c.rating.is_none(), "no images, no ratings from Wikidata");
        // A person or a novel is never a candidate.
        assert!(candidate(&json!({"id": "Q1", "labels": {"en": {"value": "Heat"}}, "claims": {"P31": [claim(json!({"id": "Q5"}))]}})).is_none());
    }

    #[test]
    fn unavailable_without_contact() {
        let w = Wikidata { client: Client::new(), base: BASE.into(), contact: None };
        assert!(w.info().unavailable.is_some());
    }
}
