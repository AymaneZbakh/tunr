//! Subtitle files the user adds to what plays, from a file of theirs or a web
//! address. Each is kept in the app's own folder (emptied at every start) and
//! handed to the engine from there.
//!
//! A web address is fetched here, with a plain client, not by the engine: the
//! engine sends the stream's own headers (the provider's user agent, referer,
//! any authorization) with what it opens, and they must not go to another site.

use std::path::{Path, PathBuf};

use crate::error::{AppError, AppResult};

/// Larger than any subtitle file of a film or an episode.
pub const MAX_BYTES: usize = 4 * 1024 * 1024;

/// Subtitle formats the engine reads, by file extension.
const KINDS: &[&str] = &["srt", "ass", "ssa", "vtt", "sub", "smi", "txt"];

/// The subtitle format a file name says, lower case.
pub fn kind_of(name: &str) -> Option<&'static str> {
    let ext = Path::new(name.trim()).extension()?.to_str()?.to_ascii_lowercase();
    KINDS.iter().copied().find(|k| *k == ext)
}

/// How the subtitle shows in the player's list: its file name, without the
/// extension, kept short.
pub fn title_of(name: &str) -> String {
    let stem = Path::new(name.trim()).file_stem().and_then(|s| s.to_str()).unwrap_or("").trim();
    let title: String = stem.chars().filter(|c| !c.is_control()).take(60).collect();
    if title.is_empty() {
        "Added subtitles".into()
    } else {
        title
    }
}

/// Keeps `bytes` (a file called `name`) in `dir` for the engine to read.
pub fn store(dir: &Path, name: &str, bytes: &[u8]) -> AppResult<PathBuf> {
    let Some(kind) = kind_of(name) else {
        return Err(AppError::InvalidInput("This is not a subtitle file (.srt, .ass, .ssa, .vtt, .sub).".into()));
    };
    if bytes.is_empty() {
        return Err(AppError::InvalidInput("This subtitle file is empty.".into()));
    }
    if bytes.len() > MAX_BYTES {
        return Err(AppError::InvalidInput("This file is too large to be subtitles.".into()));
    }
    std::fs::create_dir_all(dir)?;
    let path = dir.join(format!("{}.{kind}", uuid::Uuid::new_v4()));
    std::fs::write(&path, bytes)?;
    Ok(path)
}

/// Removes the subtitles added before (at startup: nothing plays yet).
pub fn clear(dir: &Path) {
    if dir.exists() {
        if let Err(e) = std::fs::remove_dir_all(dir) {
            tracing::debug!("added subtitles not cleared: {e}");
        }
    }
}

/// Fetches the subtitle file at `address`: its name (for the format) and its
/// content. Only web addresses; never more than `MAX_BYTES`.
pub async fn download(address: &str) -> AppResult<(String, Vec<u8>)> {
    let url = reqwest::Url::parse(address.trim()).map_err(|_| AppError::InvalidInput("This is not a web address.".into()))?;
    if !matches!(url.scheme(), "http" | "https") || url.host_str().is_none() {
        return Err(AppError::InvalidInput("Subtitles can be loaded from http or https addresses only.".into()));
    }
    let client = crate::net::build_client()?;
    let unreachable = |_| AppError::Playback("The subtitles could not be downloaded.".into());
    let mut response = client.get(url.clone()).send().await.map_err(unreachable)?;
    if !response.status().is_success() {
        return Err(AppError::Playback(format!("The subtitles could not be downloaded (HTTP {}).", response.status().as_u16())));
    }
    if response.content_length().is_some_and(|n| n > MAX_BYTES as u64) {
        return Err(AppError::InvalidInput("This file is too large to be subtitles.".into()));
    }
    let vtt = response
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.to_ascii_lowercase().starts_with("text/vtt"));
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(unreachable)? {
        if bytes.len() + chunk.len() > MAX_BYTES {
            return Err(AppError::InvalidInput("This file is too large to be subtitles.".into()));
        }
        bytes.extend_from_slice(&chunk);
    }
    // The address's last part names the file; without a subtitle extension,
    // the server's type says WebVTT or it is taken as SubRip (the engine
    // reads the content whatever the name says).
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("").to_owned();
    let name = match kind_of(&last) {
        Some(_) => last,
        None if vtt => format!("{}.vtt", if last.is_empty() { "subtitles" } else { &last }),
        None => format!("{}.srt", if last.is_empty() { "subtitles" } else { &last }),
    };
    Ok((name, bytes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_subtitle_files_are_kept_and_named_by_their_file() {
        assert_eq!(kind_of("Mr.Robot.S01E01.FR.SRT"), Some("srt"));
        assert_eq!(kind_of("movie.ass"), Some("ass"));
        assert_eq!(kind_of("movie.exe"), None);
        assert_eq!(kind_of("subtitles"), None);
        assert_eq!(title_of("Mr.Robot.S01E01.FR.srt"), "Mr.Robot.S01E01.FR");
        assert_eq!(title_of("  "), "Added subtitles");

        let dir = std::env::temp_dir().join(format!("tunr-subs-{}", uuid::Uuid::new_v4()));
        let kept = store(&dir, "a.srt", b"1\n00:00:01,000 --> 00:00:02,000\nHello\n").unwrap();
        assert!(kept.starts_with(&dir) && kept.extension().and_then(|e| e.to_str()) == Some("srt"));
        assert!(store(&dir, "a.exe", b"MZ").is_err());
        assert!(store(&dir, "a.srt", b"").is_err());
        assert!(store(&dir, "a.srt", &vec![b'a'; MAX_BYTES + 1]).is_err());
        clear(&dir);
        assert!(!dir.exists());
    }

    #[tokio::test]
    async fn only_web_addresses_are_fetched() {
        assert!(download("file:///C:/Windows/win.ini").await.is_err());
        assert!(download("ftp://example.com/a.srt").await.is_err());
        assert!(download("not an address").await.is_err());
    }
}
