//! What the interface and the engines exchange: player state, commands,
//! picture settings, surface and dock rectangles, and the engine trait.

use super::*;

#[derive(Debug, Clone, Default, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayerState {
    pub engine: String,
    pub attached: bool,
    pub idle: bool,
    pub paused: bool,
    pub eof: bool,
    pub position: Option<f64>,
    pub duration: Option<f64>,
    pub volume: Option<f64>,
    pub video_width: Option<u32>,
    pub video_height: Option<u32>,
    pub video_codec: Option<String>,
    /// Active hardware decoder (e.g. `d3d11va`), `None` when decoding in software.
    pub hwdec: Option<String>,
    /// True once the video output has been created and is presenting frames.
    pub vo_configured: bool,
    pub media_title: Option<String>,
    pub last_error: Option<String>,
    /// Last network error reported by the demuxer (credentials removed).
    pub last_net_error: Option<String>,
    /// Loads that ended in an error since the engine started (recovery trigger).
    pub error_count: u32,
    /// Files successfully opened since the engine started.
    pub load_count: u32,

    // --- engine facts behind the phase -------------------------------------
    /// A load was issued and the stream is not open yet.
    pub opening: bool,
    /// The first frame after the last load has been shown.
    pub restarted: bool,
    pub seeking: bool,
    /// Playback is waiting for the network (cache ran dry).
    pub paused_for_cache: bool,
    /// Cache fill while buffering, 0–100.
    pub buffering_percent: Option<u8>,
    /// Seconds of media buffered ahead of the playhead.
    pub cache_seconds: Option<f64>,
    pub seekable: bool,
    pub speed: f64,
    pub mute: bool,
    pub tracks: Vec<control::Track>,

    // --- technical information --------------------------------------------
    pub video_fps: Option<f64>,
    pub video_bitrate: Option<f64>,
    pub audio_bitrate: Option<f64>,
    pub audio_codec: Option<String>,
    pub audio_channels: Option<u32>,
    pub file_format: Option<String>,
    pub pixel_format: Option<String>,
    /// Transfer function (`pq`, `hlg` = HDR).
    pub gamma: Option<String>,
    pub primaries: Option<String>,
    #[ts(type = "number | null")]
    pub dropped_frames: Option<i64>,
    #[ts(type = "number | null")]
    pub decoder_dropped_frames: Option<i64>,
    /// The source is interlaced. The engine reports the displayed frame, which
    /// is progressive once deinterlaced; the manager also counts the
    /// Automatic deinterlacer engaging (it only does on interlaced video).
    pub interlaced: Option<bool>,
    /// The deinterlacing filter is running.
    pub deinterlacing: bool,

    // --- timing of the current load (ms after the load was issued) ----------
    pub open_ms: Option<u32>,
    pub first_frame_ms: Option<u32>,

    // --- filled in by the manager ------------------------------------------
    pub phase: control::Phase,
    /// What is playing is a live channel (no speed control, live-end reconnects).
    pub live: bool,
    /// Title of what is playing (or opening).
    pub title: Option<String>,
    /// Resolving the stream (database + credentials + redirect check), ms.
    pub resolve_ms: Option<u32>,
    pub capabilities: Capabilities,
    pub picture: PictureSettings,
}

/// What the current stream supports. Controls for anything false are hidden,
/// never shown as working.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct Capabilities {
    pub seek: bool,
    pub speed: bool,
    pub audio_tracks: bool,
    pub subtitles: bool,
    pub video: bool,
    pub tone_mapping: bool,
}

/// Session picture/audio settings as applied to the engine.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PictureSettings {
    pub aspect: control::AspectMode,
    pub deinterlace: control::DeinterlaceMode,
    pub tone_mapping: control::ToneMapping,
    pub dynamic_peak: bool,
    pub buffer_profile: control::BufferProfile,
    /// The profile Automatic chose for the current stream.
    pub effective_buffer: control::BufferProfile,
    pub subtitle_style: control::SubtitleStyle,
    pub hardware_decoding: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize, TS)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum PlayerCommand {
    SetPaused { paused: bool },
    Stop,
    Seek { seconds: f64 },
    SeekRelative { seconds: f64 },
    SetVolume { volume: f64 },
    SetMute { muted: bool },
    SetSpeed { speed: f64 },
    /// `None` turns audio off.
    SelectAudio {
        #[ts(type = "number | null")]
        id: Option<i64>,
    },
    /// `None` turns subtitles off.
    SelectSubtitle {
        #[ts(type = "number | null")]
        id: Option<i64>,
    },
    SetAspect { aspect: control::AspectMode },
    SetDeinterlace { mode: control::DeinterlaceMode },
    SetToneMapping { mode: control::ToneMapping, dynamic_peak: bool },
    SetSubtitleStyle { style: control::SubtitleStyle },
    /// Applies from the next stream opened (and reopens nothing by itself).
    SetBufferProfile { profile: control::BufferProfile },
    SetHardwareDecoding { enabled: bool },
}

impl PlayerCommand {
    /// Settings worth remembering across sessions (saved by the command handler).
    pub fn is_preference(&self) -> bool {
        matches!(
            self,
            Self::SetDeinterlace { .. } | Self::SetToneMapping { .. } | Self::SetSubtitleStyle { .. } | Self::SetBufferProfile { .. } | Self::SetHardwareDecoding { .. }
        )
    }
}

/// Per-load engine settings.
#[derive(Debug, Clone, Default)]
pub struct LoadOptions {
    pub software_decode: bool,
    /// Start position (VOD resume after a failover or a stall reload).
    pub start: Option<f64>,
    /// Buffering and probing properties for this stream.
    pub properties: Vec<(&'static str, String)>,
}

/// Keeps only the newest of a stream of position updates. The page numbers
/// each update; commands run concurrently, so an older one can arrive after a
/// newer one (while a panel is dragged, every frame sends one) and would put
/// the picture back where it was a moment ago.
///
/// The newest is also applied last: `turn` is held until its move is finished.
/// Checking the number alone let an older update, already past the check, move
/// the picture after a newer one (the corner player's picture stayed at its
/// old place with its controls in the corner).
#[derive(Default)]
pub struct Newest(std::sync::Mutex<u64>);

impl Newest {
    /// The turn to apply `seq`, once the move before it is finished; None when
    /// a newer one came first (no number: always a turn). Keep it until
    /// everything is moved. Never on the main thread: a move may wait for it.
    #[must_use]
    pub fn turn(&self, seq: Option<u64>) -> Option<std::sync::MutexGuard<'_, u64>> {
        let mut newest = self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(s) = seq {
            if s <= *newest {
                return None;
            }
            *newest = s;
        }
        Some(newest)
    }
}

/// Surface rectangle in physical pixels, relative to the window's client area.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize, TS)]
#[ts(export)]
pub struct SurfaceRect {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlayerInfo {
    pub engine: String,
    pub version: String,
}

/// Where a bar of controls sits inside the overlay (physical pixels from the
/// overlay's left, right and bottom edges), so its blurred backdrop moves
/// with the overlay without waiting for the page to report again.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct DockRect {
    pub left: f64,
    pub right: f64,
    pub bottom: f64,
    pub height: f64,
    pub radius: f64,
    /// The overlay page's size when it measured the dock (physical pixels).
    /// After the overlay is resized the page draws the dock at its new place
    /// a few frames later: the backdrop waits for that (a matching report)
    /// instead of sitting at the new place under nothing.
    pub viewport_width: f64,
    pub viewport_height: f64,
}

impl DockRect {
    /// Measured in an overlay of this size (rounding of fractional scales aside).
    pub(super) fn fits(&self, width: i32, height: i32) -> bool {
        (f64::from(width) - self.viewport_width).abs() <= 3.0 && (f64::from(height) - self.viewport_height).abs() <= 3.0
    }
}

pub trait PlaybackEngine: Send + Sync {
    fn name(&self) -> &'static str;
    fn version(&self) -> String;
    fn load(&self, source: &str) -> AppResult<()>;
    /// Opens a stream with its request settings (headers, reconnects) and per-load options.
    fn load_with(&self, req: &request::StreamRequest, url: &str, opts: &LoadOptions) -> AppResult<()>;
    /// Shorthand: default per-load options.
    fn load_request(&self, req: &request::StreamRequest, url: &str, software_decode: bool) -> AppResult<()> {
        self.load_with(req, url, &LoadOptions { software_decode, ..LoadOptions::default() })
    }
    fn execute(&self, cmd: &PlayerCommand) -> AppResult<()>;
    /// Sets engine properties (picture, subtitle and buffering settings).
    fn apply(&self, properties: &[(&'static str, String)]) -> AppResult<()>;
    fn state(&self) -> PlayerState;
    /// Reads an engine property as text (inspection by tools and tests).
    fn property(&self, _name: &str) -> Option<String> {
        None
    }
    /// Adds the subtitle file at `path` to what plays, named `title`, and shows it.
    fn add_subtitle(&self, _path: &str, _title: &str) -> AppResult<()> {
        Err(AppError::Playback("this engine cannot add subtitles".into()))
    }
    /// Runs a raw engine command (tools and tests only).
    fn raw_command(&self, _args: &[&str]) -> AppResult<()> {
        Err(AppError::Playback("raw commands are not supported by this engine".into()))
    }
}
