//! Player controls that map onto engine properties: playback phases, tracks,
//! buffering profiles, picture and subtitle settings.
//!
//! Everything here is pure (values in, property lists out) so the mapping is
//! unit-tested without an engine; `mpv.rs` only applies the lists.

use serde::{Deserialize, Serialize};
use ts_rs::TS;

/// What the player is doing, as the UI shows it. Derived from real engine
/// events (see [`engine_phase`]) plus the manager's own steps (resolving,
/// recovering, failed).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum Phase {
    #[default]
    Idle,
    /// Looking up the stream (database, credentials, redirect check).
    Resolving,
    /// The engine is connecting and reading the stream headers.
    Opening,
    /// Waiting for data: before the first frame, or the cache ran dry.
    Buffering,
    Playing,
    Paused,
    Seeking,
    /// A failure was detected; the supervisor is retrying or failing over.
    Recovering,
    /// A movie or episode played to its end.
    Ended,
    /// Gave up (the reason is in the issue / `last_error`).
    Failed,
}

/// The engine's own facts that decide the phase.
#[derive(Debug, Clone, Copy, Default)]
pub struct EngineFacts {
    pub opening: bool,
    pub idle: bool,
    pub restarted: bool,
    pub seeking: bool,
    pub eof: bool,
    pub paused_for_cache: bool,
    pub paused: bool,
    pub live: bool,
}

/// Phase from engine facts alone (the manager overrides it while resolving,
/// recovering or after giving up).
pub fn engine_phase(f: EngineFacts) -> Phase {
    if f.opening {
        Phase::Opening
    } else if f.idle {
        Phase::Idle
    } else if !f.restarted {
        Phase::Buffering
    } else if f.seeking {
        Phase::Seeking
    } else if f.eof && !f.live {
        Phase::Ended
    } else if f.paused_for_cache {
        Phase::Buffering
    } else if f.paused {
        Phase::Paused
    } else {
        Phase::Playing
    }
}

/* ------------------------------------------------------------------ tracks */

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum TrackKind {
    Video,
    Audio,
    Sub,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Track {
    #[ts(type = "number")]
    pub id: i64,
    pub kind: TrackKind,
    pub title: Option<String>,
    pub lang: Option<String>,
    pub codec: Option<String>,
    pub default: bool,
    pub forced: bool,
    pub external: bool,
    pub selected: bool,
    /// Audio channels, when known.
    pub channels: Option<u32>,
}

/// Parses mpv's `track-list` (JSON when read as a string).
pub fn parse_tracks(json: &str) -> Vec<Track> {
    let Ok(serde_json::Value::Array(items)) = serde_json::from_str::<serde_json::Value>(json) else { return Vec::new() };
    let s = |v: &serde_json::Value, k: &str| v.get(k).and_then(|x| x.as_str()).filter(|x| !x.is_empty()).map(str::to_owned);
    let b = |v: &serde_json::Value, k: &str| v.get(k).and_then(serde_json::Value::as_bool).unwrap_or(false);
    items
        .iter()
        .filter_map(|t| {
            let kind = match t.get("type")?.as_str()? {
                "video" => TrackKind::Video,
                "audio" => TrackKind::Audio,
                "sub" => TrackKind::Sub,
                _ => return None,
            };
            // Cover art is reported as a video track; it is not a choice.
            if kind == TrackKind::Video && b(t, "albumart") {
                return None;
            }
            Some(Track {
                id: t.get("id")?.as_i64()?,
                kind,
                title: s(t, "title"),
                lang: s(t, "lang"),
                codec: s(t, "codec"),
                default: b(t, "default"),
                forced: b(t, "forced"),
                external: b(t, "external"),
                selected: b(t, "selected"),
                channels: t
                    .get("demux-channel-count")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|c| u32::try_from(c).ok()),
            })
        })
        .collect()
}

/// The languages the player prefers, in engine syntax ("fr,fre,fra").
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Languages {
    pub audio: String,
    pub subtitles: String,
    /// Subtitles on whenever there are some.
    pub always_subtitles: bool,
}

/// Engine properties for `l`. Subtitles turn on by themselves only when
/// asked to always show: then in the preferred language when offered, else
/// the first there is. Otherwise only those a file marks as wanted show.
pub fn language_properties(l: &Languages) -> Vec<(&'static str, String)> {
    vec![
        ("alang", l.audio.clone()),
        ("slang", if l.always_subtitles { l.subtitles.clone() } else { String::new() }),
        ("subs-fallback", if l.always_subtitles { "yes" } else { "default" }.into()),
    ]
}

/// Language codes the engine should prefer for audio, from a two-letter
/// preference (track tags use two- and three-letter forms).
pub fn audio_languages(preferred: Option<&str>) -> String {
    let Some(p) = preferred else { return String::new() };
    let three: &[&str] = match p {
        "en" => &["eng"],
        "fr" => &["fre", "fra"],
        "de" => &["ger", "deu"],
        "es" => &["spa"],
        "it" => &["ita"],
        "pt" => &["por"],
        "nl" => &["dut", "nld"],
        "ar" => &["ara"],
        "tr" => &["tur"],
        "pl" => &["pol"],
        _ => &[],
    };
    std::iter::once(p).chain(three.iter().copied()).collect::<Vec<_>>().join(",")
}

/* ------------------------------------------------------------- buffering */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum BufferProfile {
    /// Picks per stream: live MPEG-TS opens fast, live HLS keeps a few
    /// segments, movies and episodes buffer deeply.
    #[default]
    Automatic,
    LowLatency,
    Balanced,
    StableConnection,
}

/// The concrete settings a profile resolves to for one stream.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BufferPlan {
    /// The profile actually used (Automatic resolves to one of the others).
    pub effective: BufferProfile,
    pub cache_secs: u32,
    pub readahead_secs: u32,
    /// Wait for the cache to fill before starting (slower start, fewer early stalls).
    pub pause_initial: bool,
    /// How much data to wait for after the cache ran dry, seconds.
    pub pause_wait: f64,
    pub max_bytes_mib: u32,
    pub back_bytes_mib: u32,
    pub network_timeout_secs: u32,
    /// Shorter stream analysis for live MPEG-TS (faster channel opening).
    pub fast_probe: bool,
    /// No progress for this long while playing counts as a stall.
    pub stall_secs: u32,
    /// Opening longer than this counts as a failure.
    pub open_timeout_secs: u32,
}

pub fn buffer_plan(profile: BufferProfile, live: bool, hls: bool) -> BufferPlan {
    let effective = match profile {
        BufferProfile::Automatic if live && !hls => BufferProfile::LowLatency,
        BufferProfile::Automatic if live => BufferProfile::Balanced,
        BufferProfile::Automatic => BufferProfile::StableConnection,
        p => p,
    };
    let mut plan = match effective {
        BufferProfile::LowLatency => BufferPlan {
            effective,
            cache_secs: 6,
            readahead_secs: 2,
            pause_initial: false,
            pause_wait: 0.5,
            max_bytes_mib: 32,
            back_bytes_mib: 8,
            network_timeout_secs: 10,
            fast_probe: true,
            stall_secs: 8,
            open_timeout_secs: 15,
        },
        BufferProfile::Balanced | BufferProfile::Automatic => BufferPlan {
            effective: BufferProfile::Balanced,
            cache_secs: 20,
            readahead_secs: 5,
            pause_initial: false,
            pause_wait: 1.0,
            max_bytes_mib: 96,
            back_bytes_mib: 32,
            network_timeout_secs: 15,
            fast_probe: false,
            stall_secs: 12,
            open_timeout_secs: 20,
        },
        BufferProfile::StableConnection => BufferPlan {
            effective,
            cache_secs: 60,
            readahead_secs: 20,
            pause_initial: true,
            pause_wait: 3.0,
            max_bytes_mib: 256,
            back_bytes_mib: 64,
            network_timeout_secs: 30,
            fast_probe: false,
            stall_secs: 20,
            open_timeout_secs: 30,
        },
    };
    // Probing shortcuts only make sense for live MPEG-TS; containers need a full look.
    plan.fast_probe &= live && !hls;
    // Movies start as soon as possible on Automatic; the deep cache fills while playing.
    if profile == BufferProfile::Automatic && !live {
        plan.pause_initial = false;
    }
    plan
}

impl BufferPlan {
    /// Engine properties for this plan. Every key is always set, so one
    /// stream's settings never leak into the next.
    pub fn properties(&self) -> Vec<(&'static str, String)> {
        vec![
            ("cache", "yes".into()),
            ("cache-secs", self.cache_secs.to_string()),
            ("demuxer-readahead-secs", self.readahead_secs.to_string()),
            ("cache-pause-initial", yn(self.pause_initial)),
            ("cache-pause-wait", format!("{:.1}", self.pause_wait)),
            ("demuxer-max-bytes", format!("{}MiB", self.max_bytes_mib)),
            ("demuxer-max-back-bytes", format!("{}MiB", self.back_bytes_mib)),
            ("network-timeout", self.network_timeout_secs.to_string()),
            // Analyze duration 0 = the demuxer's own default. The probe size
            // has no "default" value in the engine (minimum 32), so the normal
            // case is ffmpeg's own default, 5 000 000 bytes.
            ("demuxer-lavf-analyzeduration", if self.fast_probe { "0.4".into() } else { "0".into() }),
            ("demuxer-lavf-probesize", if self.fast_probe { "262144".into() } else { "5000000".into() }),
        ]
    }
}

fn yn(v: bool) -> String {
    if v { "yes" } else { "no" }.into()
}

/* --------------------------------------------------------------- picture */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum AspectMode {
    #[default]
    Auto,
    Ratio16x9,
    Ratio4x3,
    Ratio21x9,
    /// Fill the frame, cropping the edges.
    Fill,
    /// Fill the frame, distorting the picture.
    Stretch,
}

pub fn aspect_properties(a: AspectMode) -> Vec<(&'static str, String)> {
    let (ratio, panscan, keep) = match a {
        AspectMode::Auto => ("-1", "0", true),
        AspectMode::Ratio16x9 => ("16:9", "0", true),
        AspectMode::Ratio4x3 => ("4:3", "0", true),
        AspectMode::Ratio21x9 => ("2.39:1", "0", true),
        AspectMode::Fill => ("-1", "1", true),
        AspectMode::Stretch => ("-1", "0", false),
    };
    vec![("video-aspect-override", ratio.into()), ("panscan", panscan.into()), ("keepaspect", yn(keep))]
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum DeinterlaceMode {
    /// Only frames flagged as interlaced (typical for broadcast TV).
    #[default]
    Auto,
    On,
    Off,
}

pub fn deinterlace_value(d: DeinterlaceMode) -> &'static str {
    match d {
        DeinterlaceMode::Auto => "auto",
        DeinterlaceMode::On => "yes",
        DeinterlaceMode::Off => "no",
    }
}

/// How HDR video is mapped onto a standard display.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum ToneMapping {
    #[default]
    Auto,
    /// ITU-R BT.2390: balanced highlights.
    Balanced,
    /// Spline: keeps more highlight detail and contrast.
    Detailed,
    /// Hard clip: brightest, loses highlight detail.
    Clip,
}

pub fn tone_mapping_properties(t: ToneMapping, dynamic_peak: bool) -> Vec<(&'static str, String)> {
    let curve = match t {
        ToneMapping::Auto => "auto",
        ToneMapping::Balanced => "bt.2390",
        ToneMapping::Detailed => "spline",
        ToneMapping::Clip => "clip",
    };
    vec![("tone-mapping", curve.into()), ("hdr-compute-peak", if dynamic_peak { "auto".into() } else { "no".into() })]
}

/// HDR transfer functions (PQ for HDR10/Dolby Vision base layers, HLG for broadcast).
pub fn is_hdr(gamma: Option<&str>) -> bool {
    matches!(gamma, Some("pq" | "hlg"))
}

/* ------------------------------------------------------------- subtitles */

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SubtitleSize {
    Small,
    #[default]
    Medium,
    Large,
    ExtraLarge,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SubtitleColor {
    #[default]
    White,
    Yellow,
    Champagne,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub enum SubtitleBackground {
    /// Thin dark outline with a soft shadow.
    #[default]
    Outline,
    /// Shadow only.
    Shadow,
    /// Translucent dark box behind the text.
    Box,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct SubtitleStyle {
    pub size: SubtitleSize,
    pub color: SubtitleColor,
    pub background: SubtitleBackground,
    /// Lift subtitles above the bottom edge (clear of player controls and letterboxing).
    pub raised: bool,
}

/// The subtitles last asked for, as it applies to another file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum SubtitleChoice {
    /// Nothing asked for: whatever the file proposes.
    #[default]
    Auto,
    Off,
    Language(String),
}

impl SubtitleChoice {
    /// Subtitle track `id` of `tracks` was chosen (none: turned off).
    pub fn of(id: Option<i64>, tracks: &[Track]) -> Self {
        let Some(id) = id else { return Self::Off };
        let lang = tracks.iter().find(|t| t.kind == TrackKind::Sub && t.id == id).and_then(|t| t.lang.clone());
        lang.map_or(Self::Auto, Self::Language)
    }
}

pub fn subtitle_choice_properties(c: &SubtitleChoice) -> Vec<(&'static str, String)> {
    let (sid, slang) = match c {
        // The preferred languages (`language_properties`) stay as they are.
        SubtitleChoice::Auto => return vec![("sid", "auto".into())],
        SubtitleChoice::Off => ("no", String::new()),
        SubtitleChoice::Language(l) => ("auto", l.clone()),
    };
    vec![("slang", slang), ("sid", sid.into())]
}

/// Where subtitles sit (mpv's `sub-pos`: 100 is the bottom). `covered` is how
/// much of the picture's height the controls take, from the bottom: subtitles
/// keep just above them. Not among [`subtitle_properties`]: the manager
/// knows where the controls are.
pub fn subtitle_position(raised: bool, covered: f64) -> i64 {
    let base = if raised { 90 } else { 100 };
    if covered <= 0.0 {
        return base;
    }
    // mpv leaves a margin of its own under the text, part of which is gap enough.
    (102 - (covered * 100.0).ceil() as i64).clamp(30, base)
}

/// Applies to text subtitles (SRT, WebVTT, plain ASS); styled ASS keeps its
/// own look except for size.
pub fn subtitle_properties(s: &SubtitleStyle) -> Vec<(&'static str, String)> {
    let scale = match s.size {
        SubtitleSize::Small => "0.8",
        SubtitleSize::Medium => "1.0",
        SubtitleSize::Large => "1.25",
        SubtitleSize::ExtraLarge => "1.5",
    };
    let color = match s.color {
        SubtitleColor::White => "#FFFFFF",
        SubtitleColor::Yellow => "#FFE45C",
        SubtitleColor::Champagne => "#EAD7AE",
    };
    // The box is drawn in the shadow colour (in mpv 0.42 `sub-back-color` is
    // only an alias of `sub-shadow-color`, so it is not set separately).
    let (style, border, shadow, shadow_color) = match s.background {
        SubtitleBackground::Outline => ("outline-and-shadow", "2.5", "1", "#99000000"),
        SubtitleBackground::Shadow => ("outline-and-shadow", "0", "2.5", "#B3000000"),
        SubtitleBackground::Box => ("background-box", "0", "0", "#A6000000"),
    };
    vec![
        ("sub-scale", scale.into()),
        ("sub-color", color.into()),
        ("sub-border-style", style.into()),
        ("sub-outline-size", border.into()),
        ("sub-outline-color", "#E6000000".into()),
        ("sub-shadow-offset", shadow.into()),
        ("sub-shadow-color", shadow_color.into()),
        ("sub-ass-override", "scale".into()),
    ]
}

/// Playback speeds offered for movies and episodes.
pub const SPEEDS: &[f64] = &[0.5, 0.75, 1.0, 1.25, 1.5, 2.0];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn phases_follow_engine_facts() {
        let base = EngineFacts { restarted: true, ..EngineFacts::default() };
        assert_eq!(engine_phase(EngineFacts::default()), Phase::Buffering, "loaded but no frame yet");
        assert_eq!(engine_phase(EngineFacts { idle: true, ..EngineFacts::default() }), Phase::Idle);
        assert_eq!(engine_phase(EngineFacts { opening: true, idle: true, ..base }), Phase::Opening, "opening wins over idle");
        assert_eq!(engine_phase(base), Phase::Playing);
        assert_eq!(engine_phase(EngineFacts { paused: true, ..base }), Phase::Paused);
        assert_eq!(engine_phase(EngineFacts { paused_for_cache: true, ..base }), Phase::Buffering);
        assert_eq!(engine_phase(EngineFacts { seeking: true, paused: true, ..base }), Phase::Seeking);
        assert_eq!(engine_phase(EngineFacts { eof: true, paused: true, ..base }), Phase::Ended);
        assert_eq!(engine_phase(EngineFacts { eof: true, live: true, ..base }), Phase::Playing, "live end is the supervisor's business");
    }

    #[test]
    fn tracks_parse_from_engine_json() {
        let json = r#"[
          {"id":1,"type":"video","codec":"h264","selected":true,"albumart":false},
          {"id":1,"type":"audio","lang":"fre","title":"VF","codec":"aac","default":true,"selected":true,"demux-channel-count":6},
          {"id":2,"type":"audio","lang":"eng","codec":"ac3","selected":false},
          {"id":1,"type":"sub","lang":"fre","external":true,"forced":true,"title":""},
          {"id":2,"type":"video","albumart":true}
        ]"#;
        let t = parse_tracks(json);
        assert_eq!(t.len(), 4, "cover art dropped");
        assert_eq!(t[1].channels, Some(6));
        assert_eq!(t[1].title.as_deref(), Some("VF"));
        assert!(t[3].external && t[3].forced && t[3].title.is_none());
        assert!(parse_tracks("not json").is_empty());
    }

    #[test]
    fn automatic_buffering_depends_on_the_stream() {
        let ts = buffer_plan(BufferProfile::Automatic, true, false);
        assert_eq!(ts.effective, BufferProfile::LowLatency);
        assert!(ts.fast_probe);
        let hls = buffer_plan(BufferProfile::Automatic, true, true);
        assert_eq!(hls.effective, BufferProfile::Balanced);
        assert!(!hls.fast_probe);
        let vod = buffer_plan(BufferProfile::Automatic, false, false);
        assert_eq!(vod.effective, BufferProfile::StableConnection);
        assert!(!vod.pause_initial, "movies start at once on Automatic");
        assert!(buffer_plan(BufferProfile::StableConnection, false, false).pause_initial);
        // Fast probing never applies to containers, even on Low latency.
        assert!(!buffer_plan(BufferProfile::LowLatency, false, false).fast_probe);
        assert!(buffer_plan(BufferProfile::LowLatency, true, false).stall_secs < buffer_plan(BufferProfile::StableConnection, true, false).stall_secs);
    }

    #[test]
    fn every_plan_sets_the_same_keys() {
        let keys = |p: BufferPlan| p.properties().into_iter().map(|(k, _)| k).collect::<Vec<_>>();
        let a = keys(buffer_plan(BufferProfile::LowLatency, true, false));
        for p in [BufferProfile::Balanced, BufferProfile::StableConnection, BufferProfile::Automatic] {
            assert_eq!(keys(buffer_plan(p, false, true)), a);
        }
    }

    #[test]
    fn a_subtitle_choice_carries_over_by_language() {
        let tracks = parse_tracks(r#"[{"id":1,"type":"sub","lang":"fre"},{"id":2,"type":"sub"},{"id":1,"type":"audio","lang":"eng"}]"#);
        assert_eq!(SubtitleChoice::of(Some(1), &tracks), SubtitleChoice::Language("fre".into()));
        assert_eq!(SubtitleChoice::of(Some(2), &tracks), SubtitleChoice::Auto, "no language to go by");
        assert_eq!(SubtitleChoice::of(None, &tracks), SubtitleChoice::Off);
        assert!(subtitle_choice_properties(&SubtitleChoice::Language("fre".into())).contains(&("slang", "fre".into())));
        assert!(subtitle_choice_properties(&SubtitleChoice::Off).contains(&("sid", "no".into())));
    }

    #[test]
    fn picture_and_subtitle_mappings() {
        assert_eq!(aspect_properties(AspectMode::Fill)[1], ("panscan", "1".into()));
        assert_eq!(aspect_properties(AspectMode::Stretch)[2], ("keepaspect", "no".into()));
        assert_eq!(aspect_properties(AspectMode::Ratio4x3)[0].1, "4:3");
        assert_eq!(deinterlace_value(DeinterlaceMode::Auto), "auto");
        assert!(is_hdr(Some("pq")) && is_hdr(Some("hlg")) && !is_hdr(Some("bt.1886")) && !is_hdr(None));
        assert_eq!(tone_mapping_properties(ToneMapping::Balanced, false), vec![("tone-mapping", "bt.2390".into()), ("hdr-compute-peak", "no".into())]);
        let s = subtitle_properties(&SubtitleStyle { size: SubtitleSize::Large, background: SubtitleBackground::Box, raised: true, ..Default::default() });
        assert!(s.contains(&("sub-scale", "1.25".into())));
        assert!(s.contains(&("sub-border-style", "background-box".into())));
        assert_eq!(subtitle_position(true, 0.0), 90);
        assert_eq!(subtitle_position(false, 0.0), 100);
        // The controls show: just above them, and never below where they were.
        assert_eq!(subtitle_position(false, 0.18), 84);
        assert_eq!(subtitle_position(true, 0.05), 90);
        assert_eq!(subtitle_position(false, 0.95), 30, "still on the picture");
        assert_eq!(audio_languages(Some("fr")), "fr,fre,fra");
        assert_eq!(audio_languages(None), "");
        let always = Languages { audio: "fr,fre,fra".into(), subtitles: "en,eng".into(), always_subtitles: true };
        assert!(language_properties(&always).contains(&("slang", "en,eng".into())));
        assert!(language_properties(&always).contains(&("subs-fallback", "yes".into())));
        let asked = Languages { always_subtitles: false, ..always };
        assert!(language_properties(&asked).contains(&("slang", String::new())), "no subtitles by themselves");
        assert!(language_properties(&asked).contains(&("subs-fallback", "default".into())));
        assert_eq!(subtitle_choice_properties(&SubtitleChoice::Auto), vec![("sid", "auto".into())], "keeps the preferred languages");
    }
}
