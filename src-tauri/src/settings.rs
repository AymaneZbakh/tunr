//! Persisted user settings, stored as one JSON document in the `settings` table.
//! Unknown/missing fields fall back to defaults, so older rows keep loading
//! after new settings are added.

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use ts_rs::TS;

use crate::error::{AppError, AppResult};

const SETTINGS_KEY: &str = "app";

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
    Black,
    Sand,
    Forest,
    Ocean,
    Violet,
    Ember,
}

/// Interface animation preference.
///
/// Defaults to `Full`: Windows' "Animation effects" switch is very often
/// turned off for performance rather than motion sensitivity, and following
/// it by default left TUNR with no smooth scrolling at all. `System` and
/// `Reduced` remain available in Settings.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum Motion {
    /// Follow Windows' "Animation effects" setting.
    System,
    /// Always animate, even when Windows asks for reduced motion.
    #[default]
    Full,
    /// Never animate.
    Reduced,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase", default)]
#[ts(export)]
pub struct AppSettings {
    pub theme: Theme,
    /// Let the playback engine use GPU video decoding when it is safe to.
    pub hardware_decoding: bool,
    /// Initial player volume, 0–100.
    pub default_volume: u8,
    pub motion: Motion,
    /// Language to prefer among a title's versions ("fr", "en", "multi" …); none = no preference.
    pub preferred_language: Option<String>,
    /// Picture quality to prefer among versions.
    pub preferred_quality: PreferredQuality,
    /// Refresh sources in the background after startup when they are older than `refresh_hours`.
    pub background_refresh: bool,
    pub refresh_hours: u16,
    /// How much the player buffers (Automatic picks per stream type).
    pub buffer_profile: BufferProfile,
    pub subtitle_style: SubtitleStyle,
    /// Turn subtitles on whenever a title has some (in `subtitle_language` when offered).
    pub subtitles_always: bool,
    /// Subtitle language to prefer ("fr", "en" …); none = the preferred language.
    pub subtitle_language: Option<String>,
    pub deinterlace: DeinterlaceMode,
    pub tone_mapping: ToneMapping,
    /// Measure each HDR scene's brightness for tone mapping.
    pub dynamic_peak: bool,
    /// Play the next episode when one ends.
    pub auto_next_episode: bool,
    /// Look titles up in online catalogues (TVmaze, Wikidata) to identify
    /// them. Off until the user turns it on: it sends titles to those services.
    pub online_metadata: bool,
    /// Look for a newer TUNR now and then (it is installed only on a click).
    pub check_updates: bool,
}

pub use crate::playback::control::{BufferProfile, DeinterlaceMode, SubtitleStyle, ToneMapping};

impl AppSettings {
    /// The audio and subtitle languages the player prefers.
    pub fn languages(&self) -> crate::playback::control::Languages {
        use crate::playback::control::audio_languages as codes;
        crate::playback::control::Languages {
            audio: codes(self.preferred_language.as_deref()),
            subtitles: codes(self.subtitle_language.as_deref().or(self.preferred_language.as_deref())),
            always_subtitles: self.subtitles_always,
        }
    }

    /// The player settings these preferences describe.
    pub fn picture(&self) -> crate::playback::PictureSettings {
        crate::playback::PictureSettings {
            aspect: crate::playback::control::AspectMode::Auto,
            deinterlace: self.deinterlace,
            tone_mapping: self.tone_mapping,
            dynamic_peak: self.dynamic_peak,
            buffer_profile: self.buffer_profile,
            effective_buffer: self.buffer_profile,
            subtitle_style: self.subtitle_style,
            hardware_decoding: self.hardware_decoding,
        }
    }

    /// Records a preference changed from the player controls.
    pub fn remember(&mut self, cmd: &crate::playback::PlayerCommand) {
        use crate::playback::PlayerCommand as C;
        match *cmd {
            C::SetDeinterlace { mode } => self.deinterlace = mode,
            C::SetToneMapping { mode, dynamic_peak } => {
                self.tone_mapping = mode;
                self.dynamic_peak = dynamic_peak;
            }
            C::SetSubtitleStyle { style } => self.subtitle_style = style,
            C::SetBufferProfile { profile } => self.buffer_profile = profile,
            C::SetHardwareDecoding { enabled } => self.hardware_decoding = enabled,
            _ => {}
        }
    }
}

/// Which version plays first when a title has several.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum PreferredQuality {
    /// Full HD first, then HD, then 4K (bandwidth-friendly).
    #[default]
    Auto,
    Best,
    Fhd,
    Hd,
    Sd,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            hardware_decoding: true,
            default_volume: 80,
            motion: Motion::Full,
            preferred_language: None,
            preferred_quality: PreferredQuality::Auto,
            background_refresh: true,
            refresh_hours: 12,
            buffer_profile: BufferProfile::Automatic,
            subtitle_style: SubtitleStyle::default(),
            subtitles_always: false,
            subtitle_language: None,
            deinterlace: DeinterlaceMode::Auto,
            tone_mapping: ToneMapping::Auto,
            dynamic_peak: true,
            auto_next_episode: true,
            online_metadata: false,
            check_updates: true,
        }
    }
}

impl AppSettings {
    pub fn validate(&self) -> AppResult<()> {
        if self.default_volume > 100 {
            return Err(AppError::InvalidInput("defaultVolume must be between 0 and 100".into()));
        }
        if !(1..=168).contains(&self.refresh_hours) {
            return Err(AppError::InvalidInput("refreshHours must be between 1 and 168".into()));
        }
        if self.preferred_language.as_deref().is_some_and(|l| l.is_empty() || l.len() > 8 || !l.chars().all(|c| c.is_ascii_lowercase())) {
            return Err(AppError::InvalidInput("preferredLanguage must be a short lowercase code".into()));
        }
        if self.subtitle_language.as_deref().is_some_and(|l| l.is_empty() || l.len() > 8 || !l.chars().all(|c| c.is_ascii_lowercase())) {
            return Err(AppError::InvalidInput("subtitleLanguage must be a short lowercase code".into()));
        }
        Ok(())
    }
}

pub fn load(conn: &Connection) -> AppResult<AppSettings> {
    let raw: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [SETTINGS_KEY], |r| r.get(0))
        .optional()?;
    let Some(raw) = raw else { return Ok(AppSettings::default()) };
    match serde_json::from_str::<AppSettings>(&raw) {
        Ok(s) if s.validate().is_ok() => Ok(s),
        Ok(_) | Err(_) => {
            // Keep startup predictable: never fail because of a bad settings row.
            tracing::warn!("stored settings are invalid; using defaults until next save");
            Ok(AppSettings::default())
        }
    }
}

pub fn save(conn: &Connection, settings: &AppSettings) -> AppResult<()> {
    settings.validate()?;
    let json = serde_json::to_string(settings)?;
    conn.execute(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, unixepoch())
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![SETTINGS_KEY, json],
    )?;
    Ok(())
}

/// Changes only the settings named in `changes` (an object with the same
/// names as `AppSettings`; an object inside it names only what changes there)
/// and returns the result. Several windows and the player save settings: each
/// saving its own whole copy undid what the others had changed.
pub fn update(conn: &Connection, changes: &serde_json::Value) -> AppResult<AppSettings> {
    fn merge(into: &mut serde_json::Value, changes: &serde_json::Value) -> AppResult<()> {
        let (Some(into), Some(changes)) = (into.as_object_mut(), changes.as_object()) else {
            return Err(AppError::InvalidInput("settings changes must be an object".into()));
        };
        for (name, value) in changes {
            let Some(old) = into.get_mut(name) else { return Err(AppError::InvalidInput(format!("unknown setting '{name}'"))) };
            if old.is_object() && value.is_object() {
                merge(old, value)?;
            } else {
                *old = value.clone();
            }
        }
        Ok(())
    }
    let mut all = serde_json::to_value(load(conn)?)?;
    merge(&mut all, changes)?;
    let next: AppSettings = serde_json::from_value(all).map_err(|e| AppError::InvalidInput(format!("invalid setting: {e}")))?;
    save(conn, &next)?;
    Ok(next)
}

/* ---------------------------------------------------------------- UI state */

const UI_STATE_KEY: &str = "ui";

/// Screens the app can reopen at startup.
pub const VIEWS: &[&str] =
    &["home", "live", "movies", "series", "discover", "favorites", "history", "multiview", "recordings", "downloads", "library", "settings"];
pub const SETTINGS_TABS: &[&str] =
    &["general", "sources", "playback", "guide", "recordings", "metadata", "privacy", "storage", "diagnostics", "lab", "preview"];

/// Where the user was, restored at the next start.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct UiState {
    pub view: String,
    pub settings_tab: String,
}

impl Default for UiState {
    fn default() -> Self {
        Self { view: "home".into(), settings_tab: "general".into() }
    }
}

impl UiState {
    fn valid(&self) -> bool {
        VIEWS.contains(&self.view.as_str()) && SETTINGS_TABS.contains(&self.settings_tab.as_str())
    }
}

pub fn load_ui_state(conn: &Connection) -> AppResult<UiState> {
    let raw: Option<String> = conn.query_row("SELECT value FROM settings WHERE key = ?1", [UI_STATE_KEY], |r| r.get(0)).optional()?;
    Ok(raw.and_then(|r| serde_json::from_str::<UiState>(&r).ok()).filter(UiState::valid).unwrap_or_default())
}

pub fn save_ui_state(conn: &Connection, state: &UiState) -> AppResult<()> {
    if !state.valid() {
        return Err(AppError::InvalidInput("unknown screen".into()));
    }
    conn.execute(
        "INSERT INTO settings (key, value, updated_at) VALUES (?1, ?2, unixepoch())
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        params![UI_STATE_KEY, serde_json::to_string(state)?],
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn a_change_leaves_every_other_setting_as_it_is() {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|c| {
            // The player changed the subtitles while a settings page was open.
            update(c, &serde_json::json!({"subtitleStyle": {"color": "yellow"}, "defaultVolume": 40}))?;
            let saved = update(c, &serde_json::json!({"subtitleStyle": {"size": "large"}, "theme": "black"}))?;
            assert_eq!((saved.default_volume, saved.subtitle_style.color), (40, crate::playback::control::SubtitleColor::Yellow));
            assert_eq!(saved.subtitle_style.size, crate::playback::control::SubtitleSize::Large);
            assert_eq!(load(c)?, saved);
            for bad in [serde_json::json!({"defaultVolum": 1}), serde_json::json!({"defaultVolume": 101}), serde_json::json!({"theme": 3}), serde_json::json!(1)] {
                assert!(update(c, &bad).is_err(), "{bad}");
            }
            assert_eq!(load(c)?, saved, "a refused change saves nothing");
            Ok(())
        })
        .unwrap();
    }

    #[test]
    fn defaults_when_nothing_saved() {
        let db = Database::open_in_memory().unwrap();
        assert_eq!(db.with_conn(|c| load(c)).unwrap(), AppSettings::default());
    }

    /// Settings persistence smoke test: save, close the database, reopen from disk, reload.
    #[test]
    fn settings_survive_reopen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tunr.db");
        let wanted = AppSettings { theme: Theme::Dark, hardware_decoding: false, default_volume: 42, preferred_language: Some("fr".into()), ..AppSettings::default() };
        {
            let db = Database::open(&path).unwrap();
            db.with_conn(|c| save(c, &wanted)).unwrap();
        }
        let db = Database::open(&path).unwrap();
        assert_eq!(db.with_conn(|c| load(c)).unwrap(), wanted);
    }

    #[test]
    fn rejects_out_of_range_volume() {
        let db = Database::open_in_memory().unwrap();
        let bad = AppSettings { default_volume: 101, ..AppSettings::default() };
        assert!(matches!(db.with_conn(|c| save(c, &bad)), Err(AppError::InvalidInput(_))));
    }

    #[test]
    fn tolerates_partial_and_corrupt_rows() {
        let db = Database::open_in_memory().unwrap();
        db.with_conn(|c| {
            c.execute("INSERT INTO settings (key, value) VALUES ('app', '{\"theme\":\"light\"}')", [])?;
            Ok(())
        })
        .unwrap();
        let s = db.with_conn(|c| load(c)).unwrap();
        assert_eq!(s.theme, Theme::Light);
        assert_eq!(s.default_volume, AppSettings::default().default_volume);

        db.with_conn(|c| {
            c.execute("UPDATE settings SET value = '{\"defaultVolume\":\"loud\"}' WHERE key = 'app'", [])?;
            Ok(())
        })
        .unwrap();
        assert_eq!(db.with_conn(|c| load(c)).unwrap(), AppSettings::default());
    }
}
