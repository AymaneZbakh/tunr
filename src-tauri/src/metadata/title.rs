//! Title cleaning for noisy IPTV listings.
//!
//! "FR: Heat (1995) MULTI 1080p BluRay x264-GRP" names a film, a country, a
//! language, a resolution, a codec, a release and a release group at once.
//! [`parse`] separates them so matching works on "Heat" + 1995 while every
//! listing keeps its original title (stored on the variant, never rewritten).
//!
//! The parser is conservative: a word is removed only when it is a known
//! stream/release marker, and a bare number becomes a year only when release
//! markers follow it ("Heat 1995 1080p") or a separator sets it apart
//! ("Heat - 1995"), so "Wonder Woman 1984" and "Blade Runner 2049" keep
//! their titles.

use std::sync::LazyLock;

use regex::Regex;
use serde::Serialize;
use ts_rs::TS;

use crate::ids::{language_marker, region_tag, tag_language};

/// Everything recognised in a listing title.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ParsedTitle {
    /// The listing exactly as the source wrote it.
    pub original: String,
    /// The work's title, without markers.
    pub title: String,
    /// Other titles the listing gives ("Léon / The Professional").
    pub alternates: Vec<String>,
    pub year: Option<i32>,
    /// Leading country / provider tag, lowercased ("fr").
    pub country: Option<String>,
    /// Audio / subtitle language the listing states ("fr", "multi", "vostfr").
    pub language: Option<String>,
    /// "4K", "1080p", "720p", "SD" …
    pub resolution: Option<String>,
    /// Video / audio codec and dynamic-range labels ("x264", "HEVC", "HDR").
    pub codecs: Vec<String>,
    /// Release labels ("BluRay", "WEB-DL", "REMUX", "PROPER") and the group.
    pub release: Vec<String>,
    /// "Director's Cut", "Extended" …
    pub edition: Option<String>,
    pub season: Option<i32>,
    pub episode: Option<i32>,
    /// Text after the episode marker ("S01E02 - Pilot" → "Pilot").
    pub episode_title: Option<String>,
}

const RESOLUTIONS: &[(&str, &str)] = &[
    ("2160p", "4K"),
    ("4k", "4K"),
    ("uhd", "4K"),
    ("8k", "8K"),
    ("1080p", "1080p"),
    ("1080i", "1080i"),
    ("fhd", "1080p"),
    ("720p", "720p"),
    ("hd", "HD"),
    ("576p", "SD"),
    ("480p", "SD"),
    ("sd", "SD"),
];

const CODECS: &[&str] = &[
    "x264", "x265", "h264", "h265", "h.264", "h.265", "hevc", "avc", "av1", "vp9", "xvid", "divx", "10bit", "hdr", "hdr10", "hdr10+", "dv",
    "dovi", "aac", "ac3", "eac3", "dts", "ddp", "dd5.1", "ddp5.1", "atmos", "truehd", "flac", "mp3", "5.1", "7.1", "50fps", "60fps",
];

const RELEASES: &[&str] = &[
    "bluray", "blu-ray", "bdrip", "brrip", "bdremux", "remux", "web", "web-dl", "webdl", "webrip", "hdtv", "hdrip", "dvdrip", "dvd", "dvdscr",
    "hdcam", "cam", "ts", "tc", "proper", "repack", "internal", "limited", "complete", "vip", "backup", "raw", "nf", "amzn", "dsnp", "hmax",
    "atvp", "multisub", "subbed",
];

const EDITIONS: &[(&str, &str)] = &[
    ("director's cut", "Director's Cut"),
    ("directors cut", "Director's Cut"),
    ("extended cut", "Extended"),
    ("extended edition", "Extended"),
    ("extended", "Extended"),
    ("uncut", "Uncut"),
    ("unrated", "Unrated"),
    ("remastered", "Remastered"),
    ("theatrical cut", "Theatrical Cut"),
    ("imax", "IMAX"),
];

static EPISODE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?ix)(?:^|[\s._\-\[(])(?: s(\d{1,2})\s?[\s._-]?\s?e(\d{1,4}) | (\d{1,2})x(\d{2,3}) | season\s*(\d{1,2})\s*(?:episode|ep\.?)\s*(\d{1,4}) )(?:$|[\s._\-\])])")
        .expect("episode regex")
});
static BRACKETS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[\[(]([^\[\]()]*)[\])]").expect("bracket regex"));
static ALTERNATE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\s+(?:/|\||aka)\s+").expect("alternate regex"));

fn key(word: &str) -> String {
    word.trim_matches(|c: char| !c.is_alphanumeric() && c != '+').to_lowercase()
}

fn resolution(w: &str) -> Option<&'static str> {
    RESOLUTIONS.iter().find(|(k, _)| *k == w).map(|(_, v)| *v)
}

fn is_codec(w: &str) -> bool {
    CODECS.contains(&w)
}

fn is_release(w: &str) -> bool {
    RELEASES.contains(&w)
}

fn year_of(w: &str) -> Option<i32> {
    let y: i32 = w.parse().ok()?;
    (w.len() == 4 && (1880..=2100).contains(&y)).then_some(y)
}

/// One word recognised as a stream / release marker.
enum Marker {
    Resolution(&'static str),
    Codec(String),
    Release(String),
    Language(&'static str),
}

fn marker(word: &str) -> Option<Marker> {
    let k = key(word);
    if k.is_empty() {
        return None;
    }
    if let Some(r) = resolution(&k) {
        return Some(Marker::Resolution(r));
    }
    let lower = word.to_lowercase();
    let lower = lower.trim_matches(|c: char| !c.is_alphanumeric() && c != '+' && c != '.' && c != '-');
    if is_codec(lower) || is_codec(&k) {
        return Some(Marker::Codec(word.trim_matches(|c: char| c == '[' || c == ']' || c == '(' || c == ')').to_owned()));
    }
    if is_release(lower) || is_release(&k) {
        return Some(Marker::Release(word.trim_matches(|c: char| c == '[' || c == ']' || c == '(' || c == ')').to_owned()));
    }
    language_marker(&k).map(Marker::Language)
}

fn tidy(s: &str) -> String {
    let collapsed = s.split_whitespace().collect::<Vec<_>>().join(" ");
    collapsed.trim_matches(|c: char| c.is_whitespace() || matches!(c, '-' | '–' | '—' | ':' | '|' | ',' | '.' | '_' | '/')).to_owned()
}

/// Splits a listing title into the work's title and what the listing says
/// about the stream. Never fails: unrecognised text stays in the title.
/// An episode's own name from how a source lists it:
/// `ES| Mr. Robot - S01E01 - eps1.0_hellofriend.mov` gives `eps1.0_hellofriend.mov`.
/// None when the listing names only the series and the episode's number
/// (shown as "Episode 1").
/// A listing without an episode marker is its name as written.
pub fn episode_name(raw: &str) -> Option<String> {
    let raw = raw.trim();
    let Some(marker) = EPISODE.find(raw) else {
        return (!raw.is_empty()).then(|| raw.to_owned());
    };
    // As written ("eps1.0_hellofriend.mov" keeps its underscores), unless it
    // carries release markers ("Ozymandias 1080p"): then without them.
    let after = raw[marker.end()..].trim_start_matches(|c: char| c.is_whitespace() || "-–—:|.·".contains(c)).trim();
    if after.is_empty() {
        return None;
    }
    let parsed = parse(after);
    let marked = parsed.resolution.is_some() || !parsed.codecs.is_empty() || !parsed.release.is_empty();
    if marked {
        return (!parsed.title.trim().is_empty()).then(|| parsed.title.trim().to_owned());
    }
    Some(after.to_owned())
}

pub fn parse(raw: &str) -> ParsedTitle {
    let mut out = ParsedTitle { original: raw.to_owned(), ..ParsedTitle::default() };
    let mut s = raw.trim().replace('_', " ");
    // Scene-style names use dots for spaces: "Heat.1995.1080p.BluRay".
    if !s.contains(' ') && s.matches('.').count() >= 2 {
        s = s.replace('.', " ");
    }

    // A leading quality, with or without a tag: "4K-EN - ", "[UHD] ".
    if let Some((quality, tag, rest)) = crate::ids::quality_prefix(&s) {
        out.resolution = resolution(&quality.to_lowercase()).map(str::to_owned);
        out.country = tag.map(str::to_ascii_lowercase).filter(|t| t.len() <= 3);
        s = rest.to_owned();
    }

    // Country / provider tag(s): "FR: ", "|UK| ", "[DE] ".
    for _ in 0..2 {
        let Some(tag) = region_tag(&s) else { break };
        let rest = crate::ids::strip_tag(&s);
        if rest.len() == s.len() {
            break;
        }
        out.country.get_or_insert(tag);
        s = rest.to_owned();
    }

    // Episode numbering; the rest of the line names the episode.
    if let Some(c) = EPISODE.captures(&s) {
        let n = |a: usize, b: usize| c.get(a).or_else(|| c.get(b)).and_then(|m| m.as_str().parse::<i32>().ok());
        out.season = n(1, 3).or_else(|| c.get(5).and_then(|m| m.as_str().parse().ok()));
        out.episode = n(2, 4).or_else(|| c.get(6).and_then(|m| m.as_str().parse().ok()));
        let whole = c.get(0).expect("match");
        let after = tidy(&s[whole.end()..]);
        s = s[..whole.start()].to_owned();
        if !after.is_empty() {
            let rest = parse(&after);
            out.resolution = rest.resolution.or(out.resolution);
            out.codecs = rest.codecs;
            out.release = rest.release;
            if rest.language.is_some() {
                out.language = rest.language;
            }
            if !rest.title.is_empty() {
                out.episode_title = Some(rest.title);
            }
        }
    }

    // Bracketed groups: a year, markers, an edition, or another title.
    let mut alternates = Vec::new();
    let mut year_in_brackets = None;
    let bracketed: Vec<(std::ops::Range<usize>, String, bool)> =
        BRACKETS.captures_iter(&s).map(|c| (c.get(0).expect("match").range(), c[1].trim().to_owned(), c[0].starts_with('('))).collect();
    let mut kept = String::new();
    let mut last = 0;
    for (range, inner, round) in bracketed {
        kept.push_str(&s[last..range.start]);
        last = range.end;
        let words: Vec<&str> = inner.split_whitespace().collect();
        if let Some(y) = year_of(&inner) {
            year_in_brackets.get_or_insert(y);
        } else if let Some((_, e)) = EDITIONS.iter().find(|(k, _)| inner.eq_ignore_ascii_case(k)) {
            out.edition.get_or_insert((*e).to_owned());
        } else if !words.is_empty() && words.iter().all(|w| marker(w).is_some()) {
            for w in words {
                record(&mut out, marker(w).expect("marker"));
            }
        } else if words.len() == 1 && tag_language(&key(words[0])).is_some() && words[0].len() <= 3 {
            // "(FR)", "[EN]": a language/country tag, not a title.
            out.language.get_or_insert_with(|| tag_language(&key(words[0])).expect("tag").to_owned());
        } else if round && !inner.is_empty() && inner.chars().any(char::is_alphabetic) {
            alternates.push(inner);
        }
        // Square-bracket text that is none of these ("[VIP]", provider notes) is dropped.
    }
    kept.push_str(&s[last..]);
    s = kept;

    // Trailing markers, from the end: "Heat 1995 MULTI 1080p BluRay x264-GRP".
    let mut words: Vec<String> = s.split_whitespace().map(str::to_owned).collect();
    let mut stripped_markers = false;
    let mut bare_year = None;
    while let Some(last) = words.last().cloned() {
        if words.len() == 1 && bare_year.is_none() && !stripped_markers {
            break;
        }
        // "x264-GRP": codec or release joined to the release group.
        if let Some((left, group)) = last.rsplit_once('-') {
            if !left.is_empty() && !group.is_empty() && marker(left).is_some() && group.chars().all(char::is_alphanumeric) {
                record(&mut out, marker(left).expect("marker"));
                out.release.push(group.to_owned());
                stripped_markers = true;
                words.pop();
                continue;
            }
        }
        if let Some(m) = marker(&last) {
            // Keep a one-word title that happens to be a marker ("Raw", "Cam").
            if words.len() == 1 {
                break;
            }
            record(&mut out, m);
            stripped_markers = true;
            words.pop();
            continue;
        }
        let lower = last.to_lowercase();
        if let Some((_, e)) = EDITIONS.iter().find(|(k, _)| *k == lower) {
            if words.len() > 1 {
                out.edition.get_or_insert((*e).to_owned());
                words.pop();
                continue;
            }
        }
        if words.len() >= 2 {
            let two = format!("{} {}", words[words.len() - 2], last).to_lowercase();
            if let Some((_, e)) = EDITIONS.iter().find(|(k, _)| *k == two) {
                if words.len() > 2 {
                    out.edition.get_or_insert((*e).to_owned());
                    words.truncate(words.len() - 2);
                    continue;
                }
            }
        }
        // A bare year: only when markers followed it or a dash sets it apart.
        if bare_year.is_none() && words.len() >= 2 {
            if let Some(y) = year_of(&key(&last)) {
                let dashed = matches!(words[words.len() - 2].as_str(), "-" | "–" | "—");
                if stripped_markers || dashed {
                    bare_year = Some(y);
                    words.pop();
                    if dashed {
                        words.pop();
                    }
                    continue;
                }
            }
        }
        break;
    }
    let title = tidy(&words.join(" "));

    // "Léon / The Professional", "Spirited Away aka Sen to Chihiro".
    let mut parts = ALTERNATE.split(&title).map(tidy).filter(|p| !p.is_empty());
    out.title = parts.next().unwrap_or_else(|| tidy(raw));
    out.alternates = parts.chain(alternates.into_iter().map(|a| tidy(&a))).filter(|a| !a.is_empty() && *a != out.title).collect();
    out.year = year_in_brackets.or(bare_year);
    if out.language.is_none() {
        out.language = out.country.as_deref().and_then(tag_language).map(str::to_owned);
    }
    out.codecs.reverse();
    out.release.reverse();
    out
}

fn record(out: &mut ParsedTitle, m: Marker) {
    match m {
        Marker::Resolution(r) => {
            out.resolution.get_or_insert_with(|| r.to_owned());
        }
        Marker::Codec(c) => out.codecs.push(c),
        Marker::Release(r) => out.release.push(r),
        Marker::Language(l) => {
            out.language.get_or_insert_with(|| l.to_owned());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leading_quality_is_not_part_of_the_title() {
        for (listing, title, language) in [
            ("4K-EN - Dune (2021)", "Dune", Some("en")),
            ("EN-4K - Dune (2021)", "Dune", Some("en")),
            ("4K-FR: Dune (2021)", "Dune", Some("fr")),
            ("[UHD] Dune (2021)", "Dune", None),
            ("4K | DE | Dune (2021)", "Dune", Some("de")),
            ("4K-TOP - Dune (2021)", "Dune", None),
        ] {
            let p = parse(listing);
            assert_eq!((p.title.as_str(), p.year, p.resolution.as_deref(), p.language.as_deref()), (title, Some(2021), Some("4K"), language), "{listing}");
        }
        let p = parse("4K-EN - Dark S01E02 - Lies");
        assert_eq!((p.title.as_str(), p.episode, p.resolution.as_deref()), ("Dark", Some(2), Some("4K")));
        for title in ["4K", "HD - X", "Se7en - The Film", "SD Gundam", "UHD Stories"] {
            assert_ne!(parse(title).title, "", "{title}");
        }
        assert_eq!(parse("SD Gundam").title, "SD Gundam");
        assert_eq!(parse("Spider-Man - Homecoming").title, "Spider-Man - Homecoming");
    }

    fn t(raw: &str) -> ParsedTitle {
        parse(raw)
    }

    #[test]
    fn scene_release_names() {
        let p = t("FR: Heat (1995) MULTI 1080p BluRay x264-GRP");
        assert_eq!(p.title, "Heat");
        assert_eq!(p.year, Some(1995));
        assert_eq!(p.country.as_deref(), Some("fr"));
        assert_eq!(p.language.as_deref(), Some("multi"));
        assert_eq!(p.resolution.as_deref(), Some("1080p"));
        assert_eq!(p.codecs, vec!["x264"]);
        assert_eq!(p.release, vec!["BluRay", "GRP"]);
        assert_eq!(p.original, "FR: Heat (1995) MULTI 1080p BluRay x264-GRP");

        let p = t("The.Matrix.1999.2160p.UHD.BluRay.REMUX.HDR.HEVC");
        assert_eq!((p.title.as_str(), p.year, p.resolution.as_deref()), ("The Matrix", Some(1999), Some("4K")));
        assert!(p.codecs.contains(&"HEVC".to_owned()) && p.release.contains(&"REMUX".to_owned()));
    }

    #[test]
    fn numbers_in_titles_are_not_years() {
        assert_eq!(t("Wonder Woman 1984").title, "Wonder Woman 1984");
        assert_eq!(t("Wonder Woman 1984").year, None);
        assert_eq!(t("Blade Runner 2049 (2017)").title, "Blade Runner 2049");
        assert_eq!(t("Blade Runner 2049 (2017)").year, Some(2017));
        assert_eq!(t("1917").title, "1917");
        assert_eq!(t("2001: A Space Odyssey").title, "2001: A Space Odyssey");
        assert_eq!(t("Heat - 1995").year, Some(1995));
        assert_eq!(t("Heat 1995 FHD").year, Some(1995));
        assert_eq!(t("Heat 1995 FHD").title, "Heat");
    }

    #[test]
    fn one_word_titles_that_look_like_markers_survive() {
        assert_eq!(t("Raw").title, "Raw");
        assert_eq!(t("Cam (2018)").title, "Cam");
        assert_eq!(t("HD").title, "HD");
    }

    #[test]
    fn tags_languages_editions_and_alternates() {
        let p = t("|UK| Léon / The Professional (1994) [VOSTFR]");
        assert_eq!(p.title, "Léon");
        assert_eq!(p.alternates, vec!["The Professional"]);
        assert_eq!(p.country.as_deref(), Some("uk"));
        assert_eq!(p.language.as_deref(), Some("vostfr"));
        let p = t("Spirited Away aka Sen to Chihiro no Kamikakushi (2001)");
        assert_eq!((p.title.as_str(), p.alternates.len()), ("Spirited Away", 1));
        let p = t("Apocalypse Now (Redux) (1979)");
        assert_eq!(p.alternates, vec!["Redux"]);
        let p = t("Blade Runner (1982) [Director's Cut]");
        assert_eq!((p.title.as_str(), p.edition.as_deref()), ("Blade Runner", Some("Director's Cut")));
        let p = t("Aliens Extended 4K");
        assert_eq!((p.title.as_str(), p.edition.as_deref(), p.resolution.as_deref()), ("Aliens", Some("Extended"), Some("4K")));
        assert_eq!(t("DE: Dark").language.as_deref(), Some("de"));
        assert_eq!(t("Face/Off (1997)").title, "Face/Off");
    }

    #[test]
    fn an_episodes_own_name_without_the_series_marker_or_language() {
        let cases = [
            ("ES| Mr. Robot - S01E01 - eps1.0_hellofriend.mov", Some("eps1.0_hellofriend.mov")),
            ("ESI Mr. Robot - S01E02 - eps1.1_ones-and-zer0es.mpeg", Some("eps1.1_ones-and-zer0es.mpeg")),
            ("FR - Mr. Robot - S01E03 - eps1.2_d3bug.mkv", Some("eps1.2_d3bug.mkv")),
            ("AR: Mr. Robot S01E04 - الحلقة الرابعة", Some("الحلقة الرابعة")),
            ("Breaking Bad S05E14 Ozymandias 1080p", Some("Ozymandias")),
            ("Mr. Robot - S01E05", None),
            ("Pilot", Some("Pilot")),
        ];
        for (raw, name) in cases {
            assert_eq!(episode_name(raw).as_deref(), name, "{raw}");
        }
    }

    #[test]
    fn episode_numbering() {
        let p = t("EN: The Office (US) S02E05 Halloween 720p");
        assert_eq!((p.title.as_str(), p.season, p.episode), ("The Office", Some(2), Some(5)));
        assert!(p.alternates.is_empty(), "(US) is a tag, not another title");
        assert_eq!(p.language.as_deref(), Some("en"));
        assert_eq!(p.episode_title.as_deref(), Some("Halloween"));
        assert_eq!(p.resolution.as_deref(), Some("720p"));
        let p = t("Dark 1x03");
        assert_eq!((p.title.as_str(), p.season, p.episode), ("Dark", Some(1), Some(3)));
        let p = t("Breaking Bad Season 5 Episode 14 - Ozymandias");
        assert_eq!((p.season, p.episode, p.episode_title.as_deref()), (Some(5), Some(14), Some("Ozymandias")));
        let p = t("Lost.S01.E02.Pilot.Part.2");
        assert_eq!((p.title.as_str(), p.season, p.episode), ("Lost", Some(1), Some(2)));
    }

    #[test]
    fn nothing_recognised_keeps_the_title() {
        let p = t("  Some Unusual Name!  ");
        assert_eq!(p.title, "Some Unusual Name!");
        assert!(p.year.is_none() && p.codecs.is_empty() && p.release.is_empty());
    }
}
