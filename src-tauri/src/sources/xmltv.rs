//! Streaming XMLTV guide parser.
//!
//! Guides for large line-ups run to hundreds of megabytes (often gzipped). The
//! parser reads them as a stream of XML events and hands over one programme at
//! a time, so memory stays bounded by one element plus the pending
//! "no stop time" programme of each channel, whatever the size of the feed.
//!
//! Only programmes for channels the playlist actually references, inside the
//! requested time window, are kept.

use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read};

use quick_xml::events::{BytesStart, Event};
use quick_xml::{Reader, XmlVersion};
use serde::Serialize;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::catalog::epg::{GuideChannelIn, ProgramIn};
use crate::error::{AppError, AppResult};

/// Programmes without a stop time end when the channel's next one starts; a
/// last one without a successor gets this length.
const DEFAULT_LENGTH_MS: i64 = 3_600_000;
/// Longest text kept for a description (some feeds embed whole synopses).
const MAX_TEXT: usize = 4_000;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct GuideStats {
    /// `<channel>` definitions in the feed.
    pub channels: u32,
    /// `<programme>` elements read.
    pub programmes: u64,
    /// Kept: for a known channel and inside the window.
    pub kept: u64,
    /// For channels the playlist does not reference.
    pub other_channels: u64,
    /// Outside the time window.
    pub outside_window: u64,
    /// Missing channel / start / title, or an unreadable time.
    pub malformed: u64,
}

pub struct GuideFilter<'a> {
    /// Lower-case guide id → the playlist's spelling.
    pub channels: &'a HashMap<String, String>,
    pub from_ms: i64,
    pub to_ms: i64,
}

/// Wraps the raw byte stream: gunzips `.gz` feeds and transcodes Latin-1 /
/// Windows-1252 ones (declared in the XML prolog) to UTF-8.
pub fn open(raw: impl Read + Send + 'static) -> io::Result<Box<dyn BufRead + Send>> {
    let mut raw = BufReader::with_capacity(256 * 1024, raw);
    let gz = {
        let head = raw.fill_buf()?;
        head.len() >= 2 && head[0] == 0x1f && head[1] == 0x8b
    };
    let mut text: Box<dyn BufRead + Send> =
        if gz { Box::new(BufReader::with_capacity(256 * 1024, flate2::bufread::MultiGzDecoder::new(raw))) } else { Box::new(raw) };
    let latin1 = {
        let head = text.fill_buf()?;
        let head = &head[..head.len().min(256)];
        let prolog = String::from_utf8_lossy(head).to_ascii_lowercase();
        prolog.starts_with("<?xml")
            && ["iso-8859-1", "iso8859-1", "latin1", "latin-1", "windows-1252", "cp1252", "iso-8859-15"]
                .iter()
                .any(|e| prolog.split("?>").next().unwrap_or("").contains(e))
    };
    if latin1 {
        text = Box::new(BufReader::with_capacity(256 * 1024, Latin1(text, Vec::new())));
    }
    Ok(text)
}

/// Single-byte to UTF-8 transcoder. Windows-1252's 0x80–0x9F punctuation is
/// mapped; other bytes map to the same code point (ISO-8859-1).
struct Latin1(Box<dyn BufRead + Send>, Vec<u8>);

const CP1252: [char; 32] = [
    '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘', '’', '“', '”', '•', '–', '—',
    '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
];

impl Read for Latin1 {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.1.is_empty() {
            let chunk = self.0.fill_buf()?;
            if chunk.is_empty() {
                return Ok(0);
            }
            let take = chunk.len().min(64 * 1024);
            let mut out = String::with_capacity(take + take / 4);
            for &b in &chunk[..take] {
                out.push(match b {
                    0x80..=0x9f => CP1252[(b - 0x80) as usize],
                    _ => b as char,
                });
            }
            self.0.consume(take);
            self.1 = out.into_bytes();
            self.1.reverse();
        }
        let n = buf.len().min(self.1.len());
        for slot in buf.iter_mut().take(n) {
            *slot = self.1.pop().unwrap_or_default();
        }
        Ok(n)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Field {
    None,
    Title,
    Desc,
    Category,
    Episode,
    DisplayName,
}

#[derive(Default)]
struct Partial {
    channel: String,
    start_ms: Option<i64>,
    end_ms: Option<i64>,
    title: Option<String>,
    description: Option<String>,
    category: Option<String>,
    episode_num: Option<String>,
    icon: Option<String>,
    bad_time: bool,
}

/// Parses a guide, calling `emit` for each kept programme in feed order.
/// `emit` may stop the parse by returning an error.
pub fn parse(
    input: impl BufRead,
    filter: &GuideFilter<'_>,
    cancel: &CancellationToken,
    emit: impl FnMut(ProgramIn) -> AppResult<()>,
) -> AppResult<GuideStats> {
    parse_full(input, filter, cancel, |_| Ok(()), emit)
}

/// [`parse`], also reporting every `<channel>` the guide defines (id, first
/// display name, icon) through `on_channel`.
pub fn parse_full(
    input: impl BufRead,
    filter: &GuideFilter<'_>,
    cancel: &CancellationToken,
    mut on_channel: impl FnMut(GuideChannelIn) -> AppResult<()>,
    mut emit: impl FnMut(ProgramIn) -> AppResult<()>,
) -> AppResult<GuideStats> {
    let mut channel: Option<GuideChannelIn> = None;
    let mut reader = Reader::from_reader(input);
    reader.config_mut().trim_text(false);
    reader.config_mut().check_end_names = false;
    let mut buf = Vec::with_capacity(4096);
    let mut stats = GuideStats::default();
    let mut current: Option<Partial> = None;
    let mut field = Field::None;
    let mut text = String::new();
    // Per channel: a programme waiting for its successor to learn its end.
    let mut open_ended: HashMap<String, ProgramIn> = HashMap::new();
    let mut seen_root = false;

    let keep = |p: ProgramIn, stats: &mut GuideStats, emit: &mut dyn FnMut(ProgramIn) -> AppResult<()>| -> AppResult<()> {
        if p.end_ms <= filter.from_ms || p.start_ms >= filter.to_ms {
            stats.outside_window += 1;
            return Ok(());
        }
        stats.kept += 1;
        emit(p)
    };

    loop {
        let event = reader.read_event_into(&mut buf).map_err(|e| {
            AppError::Provider(format!("the guide is not valid XML near byte {}: {e}", reader.buffer_position()))
        })?;
        match event {
            Event::Start(e) => match e.local_name().as_ref() {
                "tv" => seen_root = true,
                "programme" => {
                    current = Some(start_programme(&e));
                    stats.programmes += 1;
                    if stats.programmes % 4096 == 0 && cancel.is_cancelled() {
                        return Err(AppError::Cancelled);
                    }
                }
                "channel" => {
                    stats.channels += 1;
                    channel = Some(GuideChannelIn { id: attr(&e, "id").unwrap_or_default(), display_name: None, icon: None });
                }
                "display-name" if channel.is_some() && current.is_none() => {
                    field = Field::DisplayName;
                    text.clear();
                }
                name if current.is_some() => {
                    field = match name {
                        "title" => Field::Title,
                        "desc" => Field::Desc,
                        "category" => Field::Category,
                        "episode-num" => Field::Episode,
                        _ => Field::None,
                    };
                    text.clear();
                }
                _ => {}
            },
            Event::Empty(e) => match e.local_name().as_ref() {
                "icon" => {
                    if let Some(p) = current.as_mut().filter(|p| p.icon.is_none()) {
                        p.icon = attr(&e, "src").filter(|s| s.starts_with("http"));
                    } else if let Some(c) = channel.as_mut().filter(|c| c.icon.is_none()) {
                        c.icon = attr(&e, "src").filter(|s| s.starts_with("http"));
                    }
                }
                "channel" => {
                    stats.channels += 1;
                    on_channel(GuideChannelIn { id: attr(&e, "id").unwrap_or_default(), display_name: None, icon: None })?;
                }
                "programme" => {
                    // Self-closing programme: no title, so nothing to show.
                    stats.programmes += 1;
                    stats.malformed += 1;
                }
                "tv" => seen_root = true,
                _ => {}
            },
            Event::Text(t) if field != Field::None => push_text(&mut text, &t.xml10_content()),
            Event::CData(t) if field != Field::None => push_text(&mut text, &t.xml10_content()),
            Event::GeneralRef(r) if field != Field::None => {
                if let Ok(Some(c)) = r.resolve_char_ref() {
                    text.push(c);
                } else {
                    text.push_str(match &*r {
                        "amp" => "&",
                        "lt" => "<",
                        "gt" => ">",
                        "quot" => "\"",
                        "apos" => "'",
                        _ => "",
                    });
                }
            }
            Event::End(e) => match e.local_name().as_ref() {
                "channel" => {
                    field = Field::None;
                    if let Some(c) = channel.take() {
                        on_channel(c)?;
                    }
                }
                "display-name" if field == Field::DisplayName => {
                    if let Some(c) = channel.as_mut().filter(|c| c.display_name.is_none()) {
                        let v = text.trim();
                        if !v.is_empty() {
                            c.display_name = Some(v.to_owned());
                        }
                    }
                    field = Field::None;
                    text.clear();
                }
                "programme" => {
                    field = Field::None;
                    let Some(p) = current.take() else { continue };
                    let Some(prog) = finish(p, filter, &mut stats) else { continue };
                    // Close the channel's open-ended programme with this start.
                    if let Some(mut prev) = open_ended.remove(&prog.epg_channel) {
                        prev.end_ms = if prog.start_ms > prev.start_ms { prog.start_ms } else { prev.start_ms + DEFAULT_LENGTH_MS };
                        keep(prev, &mut stats, &mut emit)?;
                    }
                    if prog.end_ms == i64::MIN {
                        open_ended.insert(prog.epg_channel.clone(), prog);
                    } else {
                        keep(prog, &mut stats, &mut emit)?;
                    }
                }
                name if field != Field::None => {
                    let ends = matches!(
                        (field, name),
                        (Field::Title, "title") | (Field::Desc, "desc") | (Field::Category, "category") | (Field::Episode, "episode-num")
                    );
                    if ends {
                        if let Some(p) = current.as_mut() {
                            let value = text.trim();
                            if !value.is_empty() {
                                let slot = match field {
                                    Field::Title => &mut p.title,
                                    Field::Desc => &mut p.description,
                                    Field::Category => &mut p.category,
                                    Field::Episode => &mut p.episode_num,
                                    Field::None | Field::DisplayName => unreachable!(),
                                };
                                // The first of each (feeds repeat them per language).
                                if slot.is_none() {
                                    *slot = Some(value.to_owned());
                                }
                            }
                        }
                        field = Field::None;
                        text.clear();
                    }
                }
                _ => {}
            },
            Event::Eof => break,
            _ => {}
        }
        buf.clear();
    }
    if !seen_root {
        return Err(AppError::Provider("the guide address did not return an XMLTV document".into()));
    }
    for (_, mut p) in open_ended.drain() {
        p.end_ms = p.start_ms + DEFAULT_LENGTH_MS;
        keep(p, &mut stats, &mut emit)?;
    }
    Ok(stats)
}

fn push_text(text: &mut String, s: &str) {
    if text.len() < MAX_TEXT {
        let room = MAX_TEXT - text.len();
        if s.len() <= room {
            text.push_str(s);
        } else {
            let mut cut = room;
            while !s.is_char_boundary(cut) {
                cut -= 1;
            }
            text.push_str(&s[..cut]);
        }
    }
}

fn attr(e: &BytesStart<'_>, name: &str) -> Option<String> {
    let a = e.try_get_attribute(name).ok()??;
    a.normalized_value(XmlVersion::Implicit1_0).ok().map(|v| v.trim().to_owned())
}

fn start_programme(e: &BytesStart<'_>) -> Partial {
    let mut p = Partial { channel: attr(e, "channel").unwrap_or_default(), ..Partial::default() };
    match attr(e, "start").map(|s| parse_time(&s)) {
        Some(Some(t)) => p.start_ms = Some(t),
        Some(None) => p.bad_time = true,
        None => {}
    }
    match attr(e, "stop").map(|s| parse_time(&s)) {
        Some(Some(t)) => p.end_ms = Some(t),
        Some(None) => p.bad_time = true,
        None => {}
    }
    p
}

/// Validates a finished element and maps it to the playlist's guide id.
/// An unknown end is returned as `i64::MIN` (resolved by the next programme).
fn finish(p: Partial, filter: &GuideFilter<'_>, stats: &mut GuideStats) -> Option<ProgramIn> {
    let (Some(start_ms), Some(title), false) = (p.start_ms, p.title, p.bad_time) else {
        stats.malformed += 1;
        return None;
    };
    if p.channel.is_empty() {
        stats.malformed += 1;
        return None;
    }
    let Some(channel) = filter.channels.get(&p.channel.to_lowercase()) else {
        stats.other_channels += 1;
        return None;
    };
    let end_ms = match p.end_ms {
        Some(e) if e > start_ms => e,
        Some(_) => {
            stats.malformed += 1;
            return None;
        }
        None => i64::MIN,
    };
    Some(ProgramIn {
        epg_channel: channel.clone(),
        start_ms,
        end_ms,
        title,
        description: p.description,
        category: p.category,
        episode_num: p.episode_num,
        icon: p.icon,
    })
}

/// XMLTV time: `YYYYMMDDhhmm[ss] [+-hhmm]` (missing offset = UTC).
pub fn parse_time(s: &str) -> Option<i64> {
    let s = s.trim();
    let digits: &str = &s[..s.bytes().take_while(u8::is_ascii_digit).count()];
    if digits.len() < 12 {
        return None;
    }
    let n = |a: usize, b: usize| digits.get(a..b)?.parse::<i64>().ok();
    let (y, mo, d, h, mi) = (n(0, 4)?, n(4, 6)?, n(6, 8)?, n(8, 10)?, n(10, 12)?);
    let sec = if digits.len() >= 14 { n(12, 14)? } else { 0 };
    if !(1..=12).contains(&mo) || !(1..=31).contains(&d) || h > 23 || mi > 59 || sec > 60 {
        return None;
    }
    let rest = s[digits.len()..].trim();
    let offset_min = match rest.as_bytes().first() {
        None => 0,
        Some(b'Z' | b'z') => 0,
        Some(&sign @ (b'+' | b'-')) => {
            let tz: String = rest[1..].chars().filter(char::is_ascii_digit).take(4).collect();
            if tz.len() != 4 {
                return None;
            }
            let v = tz[..2].parse::<i64>().ok()? * 60 + tz[2..].parse::<i64>().ok()?;
            if sign == b'-' {
                -v
            } else {
                v
            }
        }
        // A zone name ("GMT", "UTC") or anything else: treat as UTC.
        Some(_) => 0,
    };
    let days = days_from_civil(y, mo, d);
    Some(((days * 86_400 + h * 3600 + mi * 60 + sec) - offset_min * 60) * 1000)
}

/// Days since 1970-01-01 for a proleptic Gregorian date (H. Hinnant).
pub(crate) fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ids(list: &[&str]) -> HashMap<String, String> {
        list.iter().map(|s| (s.to_lowercase(), (*s).to_owned())).collect()
    }

    fn run(xml: &[u8], chans: &HashMap<String, String>, from: i64, to: i64) -> (Vec<ProgramIn>, GuideStats) {
        let mut out = Vec::new();
        let input = open(std::io::Cursor::new(xml.to_vec())).unwrap();
        let stats = parse(input, &GuideFilter { channels: chans, from_ms: from, to_ms: to }, &CancellationToken::new(), |p| {
            out.push(p);
            Ok(())
        })
        .unwrap();
        (out, stats)
    }

    #[test]
    fn times() {
        assert_eq!(parse_time("19700101000000 +0000"), Some(0));
        assert_eq!(parse_time("19700101010000 +0100"), Some(0));
        assert_eq!(parse_time("19700101000000 -0030"), Some(1_800_000));
        assert_eq!(parse_time("197001010001"), Some(60_000));
        assert_eq!(parse_time("20240229120000 +0000"), Some(1_709_208_000_000));
        assert_eq!(parse_time("20241301000000"), None);
        assert_eq!(parse_time("2024"), None);
        assert_eq!(parse_time("20240101000000 +01"), None);
    }

    const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE tv SYSTEM "xmltv.dtd">
<tv generator-info-name="test">
  <channel id="TF1.fr"><display-name>TF1</display-name></channel>
  <channel id="other.uk"><display-name>Other</display-name></channel>
  <programme start="19700101000000 +0000" stop="19700101010000 +0000" channel="tf1.FR">
    <title lang="fr">Journal &amp; m&#233;t&#xE9;o</title><title lang="en">News</title>
    <desc><![CDATA[Le <b>point</b>]]></desc>
    <category>News</category><episode-num system="onscreen">S1E2</episode-num>
    <icon src="http://img/x.png"/>
  </programme>
  <programme start="19700101010000 +0000" channel="TF1.fr"><title>Film</title></programme>
  <programme start="19700101030000 +0000" stop="19700101040000 +0000" channel="TF1.fr"><title>Late</title></programme>
  <programme start="19700101000000 +0000" stop="19700101010000 +0000" channel="other.uk"><title>Skip</title></programme>
  <programme start="bad" stop="19700101010000 +0000" channel="TF1.fr"><title>Broken</title></programme>
  <programme start="19700101050000 +0000" channel="TF1.fr"><title>Last</title></programme>
</tv>"#;

    #[test]
    fn parses_filters_and_closes_open_programmes() {
        let (progs, stats) = run(FEED.as_bytes(), &ids(&["TF1.fr"]), i64::MIN, i64::MAX);
        let titles: Vec<(&str, i64, i64)> = progs.iter().map(|p| (p.title.as_str(), p.start_ms / 60_000, p.end_ms / 60_000)).collect();
        assert_eq!(titles, [("Journal & météo", 0, 60), ("Film", 60, 180), ("Late", 180, 240), ("Last", 300, 360)]);
        let first = &progs[0];
        assert_eq!(first.epg_channel, "TF1.fr", "stored under the playlist's spelling");
        assert_eq!(first.description.as_deref(), Some("Le <b>point</b>"));
        assert_eq!((first.category.as_deref(), first.episode_num.as_deref()), (Some("News"), Some("S1E2")));
        assert_eq!(first.icon.as_deref(), Some("http://img/x.png"));
        assert_eq!(
            stats,
            GuideStats { channels: 2, programmes: 6, kept: 4, other_channels: 1, outside_window: 0, malformed: 1 }
        );
    }

    #[test]
    fn reports_channel_definitions() {
        let xml = r#"<tv><channel id="a.fr"><display-name lang="fr">Chaîne &amp; A</display-name><display-name>A</display-name><icon src="https://l/a.png"/></channel><channel id="b"/><programme start="19700101000000" stop="19700101010000" channel="a.fr"><title>T</title><icon src="http://p.png"/></programme></tv>"#;
        let mut chans = Vec::new();
        let input = open(std::io::Cursor::new(xml.as_bytes().to_vec())).unwrap();
        let filter = GuideFilter { channels: &ids(&["a.fr"]), from_ms: i64::MIN, to_ms: i64::MAX };
        let mut progs = 0;
        let stats = parse_full(input, &filter, &CancellationToken::new(), |c| {
            chans.push(c);
            Ok(())
        }, |p| {
            assert_eq!(p.icon.as_deref(), Some("http://p.png"));
            progs += 1;
            Ok(())
        })
        .unwrap();
        assert_eq!((stats.channels, progs), (2, 1));
        assert_eq!(
            chans,
            [
                GuideChannelIn { id: "a.fr".into(), display_name: Some("Chaîne & A".into()), icon: Some("https://l/a.png".into()) },
                GuideChannelIn { id: "b".into(), display_name: None, icon: None },
            ]
        );
    }

    /// The fixture in `fixtures/guide_sample.xml`, as a grabber would write it.
    #[test]
    fn parses_grabber_style_fixture() {
        let xml = include_bytes!("fixtures/guide_sample.xml");
        let mut chans = Vec::new();
        let mut progs = Vec::new();
        let filter = GuideFilter { channels: &ids(&["alpha.FR", "beta.uk"]), from_ms: i64::MIN, to_ms: i64::MAX };
        let input = open(std::io::Cursor::new(xml.to_vec())).unwrap();
        let stats = parse_full(input, &filter, &CancellationToken::new(), |c| {
            chans.push(c);
            Ok(())
        }, |p| {
            progs.push(p);
            Ok(())
        })
        .unwrap();
        assert_eq!(stats, GuideStats { channels: 3, programmes: 8, kept: 5, other_channels: 1, outside_window: 0, malformed: 2 });
        assert_eq!(
            chans.iter().map(|c| (c.id.as_str(), c.display_name.as_deref(), c.icon.is_some())).collect::<Vec<_>>(),
            [("Alpha.fr", Some("Alpha"), true), ("beta.uk", Some("Beta One"), false), ("gamma.us", Some("Gamma & Friends"), true)]
        );
        let t = |s: &str| parse_time(s).unwrap();
        let mut got: Vec<(&str, &str, i64, i64)> = progs.iter().map(|p| (p.epg_channel.as_str(), p.title.as_str(), p.start_ms, p.end_ms)).collect();
        got.sort_by_key(|g| (g.0, g.2));
        assert_eq!(
            got,
            [
                ("alpha.FR", "Le Journal du matin", t("20250310050000 +0000"), t("20250310060000 +0000")),
                // No stop: ends when the next programme starts.
                ("alpha.FR", "Série du matin", t("20250310060000 +0000"), t("20250310073000 +0000")),
                ("alpha.FR", "Magazine", t("20250310073000 +0000"), t("20250310090000 +0000")),
                // Same instant written in two zones (feed order kept).
                ("beta.uk", "Late Show", t("20250310100000 +0000"), t("20250310110000 +0000")),
                ("beta.uk", "No zone given", t("20250310100000 +0000"), t("20250310110000 +0000")),
            ]
        );
        let first = progs.iter().find(|p| p.title == "Le Journal du matin").unwrap();
        assert_eq!(first.description.as_deref(), Some("Toute l'actualité, la météo et les sports."));
        assert_eq!((first.category.as_deref(), first.episode_num.as_deref()), (Some("Information"), Some(".9.")));
        let magazine = progs.iter().find(|p| p.title == "Magazine").unwrap();
        assert_eq!(magazine.description.as_deref(), Some("Reportages & <portraits>"));
        let serie = progs.iter().find(|p| p.title == "Série du matin").unwrap();
        assert_eq!(serie.icon.as_deref(), Some("https://img.example/serie.jpg"));
    }

    #[test]
    fn window_and_gzip_and_latin1() {
        let (progs, stats) = run(FEED.as_bytes(), &ids(&["TF1.fr"]), 150 * 60_000, 250 * 60_000);
        assert_eq!(progs.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["Film", "Late"]);
        assert_eq!(stats.outside_window, 2);

        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        std::io::Write::write_all(&mut gz, FEED.as_bytes()).unwrap();
        let (progs, _) = run(&gz.finish().unwrap(), &ids(&["TF1.fr"]), i64::MIN, i64::MAX);
        assert_eq!(progs.len(), 4);

        let latin = b"<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><tv><programme start=\"19700101000000\" stop=\"19700101010000\" channel=\"a\"><title>Caf\xe9 \x80</title></programme></tv>";
        let (progs, _) = run(latin, &ids(&["a"]), i64::MIN, i64::MAX);
        assert_eq!(progs[0].title, "Café €");
    }

    #[test]
    fn rejects_non_guides() {
        let input = open(std::io::Cursor::new(b"<html><body>Login</body></html>".to_vec())).unwrap();
        let chans = ids(&["a"]);
        let r = parse(input, &GuideFilter { channels: &chans, from_ms: 0, to_ms: 1 }, &CancellationToken::new(), |_| Ok(()));
        assert!(matches!(r, Err(AppError::Provider(_))));
    }
}
