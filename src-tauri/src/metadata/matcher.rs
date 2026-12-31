//! Conservative entity matching: is this external record the same work as
//! the library item? When in doubt, the answer is no.
//!
//! * Media type must agree (a film never matches a series).
//! * A shared identifier (IMDb, TMDB …) is proof when the title or the year
//!   agrees too; alone (listings' ids are sometimes wrong) it is a candidate.
//! * Otherwise the normalized title (or one of the alternate titles) must be
//!   *equal*: no fuzzy similarity.
//! * A known year must agree (±1 for region/premiere differences); a year
//!   conflict rules the record out.
//! * Without a year on both sides, a title alone is at most a *candidate*: it
//!   is offered to the user to confirm, never shown as verified.
//! * Several records equally good is ambiguity: none is chosen.
//! * Language only breaks ties, and a tie broken that way stays a candidate.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::ids::normalize_title;

/// Accepted and shown (labelled with its source).
pub const MATCHED_AT: f64 = 0.85;
/// Offered to the user as "is this it?".
pub const CANDIDATE_AT: f64 = 0.6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum MediaKind {
    Movie,
    Series,
}

/// An external identifier ("imdb" → "tt0113277").
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[ts(export)]
pub struct ExternalId {
    pub scheme: String,
    pub value: String,
}

/// A rating with the service it comes from.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Rating {
    pub value: f64,
    /// Highest possible value (10 for TVmaze).
    pub scale: f64,
}

/// A record from an external catalogue, as that catalogue gives it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Candidate {
    pub service: String,
    pub external_id: String,
    pub kind: MediaKind,
    pub title: String,
    pub alternates: Vec<String>,
    pub year: Option<i32>,
    /// Original language, ISO 639-1 when known.
    pub language: Option<String>,
    pub ids: Vec<ExternalId>,
    pub rating: Option<Rating>,
    pub genres: Vec<String>,
    pub overview: Option<String>,
    /// Artwork the service allows to be shown, with its size variants.
    pub poster: Option<String>,
    pub poster_large: Option<String>,
    /// The record's page at the service (attribution link).
    pub url: Option<String>,
}

/// What the library knows about an item.
#[derive(Debug, Clone, PartialEq)]
pub struct LocalItem {
    pub kind: MediaKind,
    pub title: String,
    pub alternates: Vec<String>,
    pub year: Option<i32>,
    /// Languages the listings state (audio language; used only to break ties).
    pub languages: Vec<String>,
    pub ids: Vec<ExternalId>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum MatchStatus {
    Matched,
    Candidate,
    Confirmed,
}

impl MatchStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Matched => "matched",
            Self::Candidate => "candidate",
            Self::Confirmed => "confirmed",
        }
    }

    pub fn parse(s: &str) -> Self {
        match s {
            "candidate" => Self::Candidate,
            "confirmed" => Self::Confirmed,
            _ => Self::Matched,
        }
    }

    /// Whether data from the match may be shown as the item's.
    pub fn verified(self) -> bool {
        !matches!(self, Self::Candidate)
    }
}

/// The matcher's verdict, with the evidence it rests on.
#[derive(Debug, Clone, PartialEq)]
pub struct Decision {
    pub candidate: Option<Candidate>,
    pub confidence: f64,
    pub status: Option<MatchStatus>,
    /// "identifier imdb:tt0113277", "title", "year 1995" …
    pub evidence: Vec<String>,
    /// Why nothing was chosen, when nothing was.
    pub reason: Option<String>,
}

impl Decision {
    fn none(reason: impl Into<String>) -> Self {
        Self { candidate: None, confidence: 0.0, status: None, evidence: Vec::new(), reason: Some(reason.into()) }
    }
}

fn titles(main: &str, alternates: &[String]) -> Vec<String> {
    std::iter::once(main).chain(alternates.iter().map(String::as_str)).map(normalize_title).filter(|t| !t.is_empty()).collect()
}

struct Scored {
    candidate: Candidate,
    confidence: f64,
    evidence: Vec<String>,
}

fn score(local: &LocalItem, local_titles: &[String], c: &Candidate) -> Option<Scored> {
    if c.kind != local.kind {
        return None;
    }
    let theirs = titles(&c.title, &c.alternates);
    let same_title = local_titles.iter().any(|t| theirs.contains(t));
    if let Some(shared) = local.ids.iter().find(|id| c.ids.contains(id)) {
        let same_year = matches!((local.year, c.year), (Some(a), Some(b)) if (a - b).abs() <= 1);
        let mut evidence = vec![format!("identifier {}:{}", shared.scheme, shared.value)];
        if same_title {
            evidence.push("title".into());
        }
        if same_year {
            evidence.push("year".into());
        }
        let confidence = if same_title || same_year { 1.0 } else { 0.8 };
        return Some(Scored { candidate: c.clone(), confidence, evidence });
    }
    if !same_title {
        return None;
    }
    let mut evidence = vec!["title".to_owned()];
    let confidence = match (local.year, c.year) {
        (Some(a), Some(b)) if a == b => {
            evidence.push(format!("year {a}"));
            0.95
        }
        (Some(a), Some(b)) if (a - b).abs() == 1 => {
            evidence.push(format!("year {a} / {b}"));
            0.86
        }
        // Different works sharing a title.
        (Some(_), Some(_)) => return None,
        (Some(_), None) | (None, Some(_)) => 0.65,
        (None, None) => 0.62,
    };
    Some(Scored { candidate: c.clone(), confidence, evidence })
}

/// Chooses the external record for `local` among `candidates`, or none.
/// `rejected` are external ids the user said are not this item.
pub fn decide(local: &LocalItem, candidates: &[Candidate], rejected: &[String]) -> Decision {
    let local_titles = titles(&local.title, &local.alternates);
    if local_titles.is_empty() {
        return Decision::none("no usable title");
    }
    let mut scored: Vec<Scored> =
        candidates.iter().filter(|c| !rejected.contains(&c.external_id)).filter_map(|c| score(local, &local_titles, c)).collect();
    if scored.is_empty() {
        return Decision::none("no record with this title, type and year");
    }
    scored.sort_by(|a, b| b.confidence.total_cmp(&a.confidence));
    let top = scored[0].confidence;
    let mut best: Vec<Scored> = scored.into_iter().filter(|s| (s.confidence - top).abs() < f64::EPSILON).collect();
    let mut tie_broken = false;
    if best.len() > 1 {
        // Language may single one out; that is a hint, not proof.
        let same_language: Vec<usize> = best
            .iter()
            .enumerate()
            .filter(|(_, s)| s.candidate.language.as_ref().is_some_and(|l| local.languages.contains(l)))
            .map(|(i, _)| i)
            .collect();
        if same_language.len() != 1 {
            return Decision::none(format!("ambiguous: {} records match equally", best.len()));
        }
        let chosen = best.swap_remove(same_language[0]);
        best = vec![chosen];
        tie_broken = true;
    }
    let Scored { candidate, confidence, mut evidence } = best.pop().expect("one");
    let status = if tie_broken || confidence < MATCHED_AT {
        if tie_broken {
            evidence.push("language".to_owned());
        }
        (confidence >= CANDIDATE_AT).then_some(MatchStatus::Candidate)
    } else {
        Some(MatchStatus::Matched)
    };
    let confidence = if tie_broken { confidence.min(MATCHED_AT - 0.01) } else { confidence };
    match status {
        Some(s) => Decision { candidate: Some(candidate), confidence, status: Some(s), evidence, reason: None },
        None => Decision::none("not enough evidence"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cand(id: &str, kind: MediaKind, title: &str, year: Option<i32>) -> Candidate {
        Candidate {
            service: "test".into(),
            external_id: id.into(),
            kind,
            title: title.into(),
            alternates: vec![],
            year,
            language: None,
            ids: vec![],
            rating: None,
            genres: vec![],
            overview: None,
            poster: None,
            poster_large: None,
            url: None,
        }
    }

    fn local(title: &str, year: Option<i32>) -> LocalItem {
        LocalItem { kind: MediaKind::Movie, title: title.into(), alternates: vec![], year, languages: vec![], ids: vec![] }
    }

    #[test]
    fn title_and_year_match() {
        let d = decide(&local("Heat", Some(1995)), &[cand("1", MediaKind::Movie, "Heat", Some(1995)), cand("2", MediaKind::Movie, "Heat", Some(1972))], &[]);
        assert_eq!(d.status, Some(MatchStatus::Matched));
        assert_eq!(d.candidate.unwrap().external_id, "1");
        assert!(d.evidence.contains(&"year 1995".to_owned()));
    }

    #[test]
    fn year_conflict_and_type_mismatch_are_rejected() {
        assert!(decide(&local("Dune", Some(2021)), &[cand("1", MediaKind::Movie, "Dune", Some(1984))], &[]).candidate.is_none());
        assert!(decide(&local("Heat", Some(1995)), &[cand("1", MediaKind::Series, "Heat", Some(1995))], &[]).candidate.is_none());
        // Similar is not equal.
        assert!(decide(&local("Heat", Some(1995)), &[cand("1", MediaKind::Movie, "Heath", Some(1995))], &[]).candidate.is_none());
    }

    #[test]
    fn same_title_without_year_is_only_a_candidate_and_ambiguity_is_refused() {
        let one = decide(&local("Dune", None), &[cand("1", MediaKind::Movie, "Dune", Some(2021))], &[]);
        assert_eq!(one.status, Some(MatchStatus::Candidate), "never shown as verified");
        let two = decide(&local("Dune", None), &[cand("1", MediaKind::Movie, "Dune", Some(2021)), cand("2", MediaKind::Movie, "Dune", Some(1984))], &[]);
        assert!(two.candidate.is_none());
        assert!(two.reason.unwrap().starts_with("ambiguous"));
    }

    #[test]
    fn identifiers_alternates_rejections_and_language() {
        let mut l = local("Le Fabuleux Destin d'Amélie Poulain", Some(2001));
        l.ids.push(ExternalId { scheme: "tmdb-movie".into(), value: "194".into() });
        let mut c = cand("9", MediaKind::Movie, "Amélie", Some(2001));
        c.ids.push(ExternalId { scheme: "tmdb-movie".into(), value: "194".into() });
        let d = decide(&l, &[c.clone()], &[]);
        assert_eq!((d.status, d.confidence), (Some(MatchStatus::Matched), 1.0));
        // An id alone, with nothing else agreeing, needs confirmation.
        l.year = None;
        assert_eq!(decide(&l, &[c], &[]).status, Some(MatchStatus::Candidate));

        let mut alt = local("Léon", Some(1994));
        alt.alternates.push("The Professional".into());
        let d = decide(&alt, &[cand("3", MediaKind::Movie, "The Professional", Some(1994))], &[]);
        assert_eq!(d.status, Some(MatchStatus::Matched));

        let d = decide(&local("Heat", Some(1995)), &[cand("1", MediaKind::Movie, "Heat", Some(1995))], &["1".into()]);
        assert!(d.candidate.is_none(), "a rejected record is never proposed again");

        let mut fr = local("Les Revenants", Some(2012));
        fr.languages.push("fr".into());
        let mut a = cand("a", MediaKind::Movie, "Les Revenants", Some(2012));
        a.language = Some("fr".into());
        let b = cand("b", MediaKind::Movie, "Les Revenants", Some(2012));
        let d = decide(&fr, &[a, b], &[]);
        assert_eq!(d.status, Some(MatchStatus::Candidate), "a tie broken by language needs confirmation");
        assert_eq!(d.candidate.unwrap().external_id, "a");
    }
}
