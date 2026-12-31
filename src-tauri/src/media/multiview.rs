//! Multi-view: up to four live channels side by side, each in its own native
//! surface with its own engine. One tile has sound at a time.
//!
//! Resource limits: at most `multiview_max` tiles (≤ 4), the main player is
//! stopped while multi-view is open, tiles keep small demuxer caches and
//! pick the lightest variant of adaptive streams, and every tile holds a
//! connection on its source, so a full source refuses another tile rather
//! than exceeding the account's limit.

use std::sync::Mutex;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, Manager, Runtime};
use ts_rs::TS;

use super::broker::{self, Lease};
use crate::catalog::library::{ItemKind, ItemRef};
use crate::error::{AppError, AppResult};
use crate::playback::{PlaybackEngine, PlayerCommand, PlayerState, SurfaceRect};
use crate::state::AppState;

pub const TILE_EVENT: &str = "multiview://tile";
pub const MAX_TILES: u8 = 4;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export, rename = "TileStatus")]
pub enum Status {
    Loading,
    Playing,
    Buffering,
    Stopped,
}

fn status_of(s: &PlayerState) -> Status {
    if s.last_error.is_some() && !s.restarted || s.eof || s.idle && s.load_count > 0 && !s.opening {
        Status::Stopped
    } else if s.paused_for_cache || s.seeking {
        Status::Buffering
    } else if s.restarted && s.vo_configured {
        Status::Playing
    } else {
        Status::Loading
    }
}

/// A tile as the interface shows it.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TileView {
    pub slot: u8,
    #[ts(type = "number")]
    pub channel_id: i64,
    pub title: String,
    pub status: Status,
    /// This tile has the sound.
    pub audio: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct TileRect {
    pub slot: u8,
    pub rect: Option<SurfaceRect>,
}

/// Where a new tile goes and what it shows.
struct Placement {
    slot: u8,
    channel: i64,
    title: String,
    audible: bool,
}

struct Tile {
    slot: u8,
    channel: i64,
    title: String,
    engine: Box<dyn PlaybackEngine>,
    surface: Option<crate::playback::native::VideoSurface>,
    _lease: Lease,
}

impl super::MediaService {
    /// The version of `channel` a multi-view tile plays, with its connection.
    /// Versions are tried in order; each takes a connection on its source
    /// *before* anything is opened (resolving may already read the stream, to
    /// check where it redirects), so a full source is refused without the
    /// provider ever seeing an extra connection. A download gives way first.
    pub async fn tile_source(&self, channel: i64, cancel: &tokio_util::sync::CancellationToken) -> AppResult<(crate::playback::Resolved, Lease)> {
        let item = ItemRef { kind: ItemKind::Channel, id: channel };
        let (first, others) = self.db.read(move |c| crate::catalog::library::resolve_with_fallbacks(c, item, None, 3)).await?;
        let mut last: Option<AppError> = None;
        for candidate in std::iter::once(first).chain(others) {
            let (provider, limit) = self
                .db
                .read(move |c| {
                    let stream = crate::catalog::query::stream_ref(c, candidate)?;
                    let p = super::provider_of_playlist(c, stream.playlist.as_str())?;
                    let l = super::connection_limit(c, &p)?;
                    Ok((p, l))
                })
                .await?;
            let lease = match self.broker.acquire(&provider, broker::Use::Tile, limit, None) {
                Ok(lease) => lease,
                Err(busy) => {
                    last = Some(AppError::Provider(busy.message()));
                    continue;
                }
            };
            match crate::playback::resolve_stream(&self.db, &self.sources, candidate, cancel).await {
                // Dropping the lease on failure gives the connection back.
                Ok(resolved) => return Ok((resolved, lease)),
                Err(AppError::Cancelled) => return Err(AppError::Cancelled),
                Err(e) => last = Some(e),
            }
        }
        Err(last.unwrap_or_else(|| AppError::InvalidInput("no enabled source offers this channel".into())))
    }
}

#[derive(Default)]
pub struct MultiView {
    /// Orders the page's position updates (see `playback::Newest`).
    pub bounds_seq: crate::playback::Newest,
    tiles: Mutex<Vec<Tile>>,
    audio: Mutex<Option<u8>>,
}

impl MultiView {
    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Tile>> {
        self.tiles.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn audio_slot(&self) -> Option<u8> {
        *self.audio.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub fn tiles(&self) -> Vec<TileView> {
        let audio = self.audio_slot();
        let mut v: Vec<TileView> = self
            .lock()
            .iter()
            .map(|t| TileView { slot: t.slot, channel_id: t.channel, title: t.title.clone(), status: status_of(&t.engine.state()), audio: audio == Some(t.slot) })
            .collect();
        v.sort_by_key(|t| t.slot);
        v
    }

    pub fn is_open(&self) -> bool {
        !self.lock().is_empty()
    }

    /// Puts `channel` in `slot` (replacing what was there).
    pub async fn set<R: Runtime>(&self, app: &AppHandle<R>, state: &AppState, slot: u8, channel: i64) -> AppResult<Vec<TileView>> {
        let settings = state.db.read(super::load_settings).await?;
        let max = (settings.multiview_max as u8).min(MAX_TILES);
        if slot >= max {
            return Err(AppError::InvalidInput(format!("multi-view shows at most {max} channels; change it in Settings → Recordings")));
        }
        // Whatever was in the slot goes first, so its connection can be reused.
        self.clear(app, slot);
        // Multi-view replaces the main player.
        let _ = state.playback.stop();
        state.cast.end(crate::cast::CastPhase::Replaced);
        let _ = state.playback.set_bounds(app, None);
        state.media.release_playback();

        let cancel = tokio_util::sync::CancellationToken::new();
        let (resolved, lease) = state.media.tile_source(channel, &cancel).await?;
        let title = state
            .db
            .read(move |c| Ok(c.query_row("SELECT name FROM channels WHERE id = ?1", [channel], |r| r.get::<_, String>(0))?))
            .await
            .unwrap_or(resolved.title);
        let audio = match self.audio_slot() {
            Some(a) if a != slot && self.lock().iter().any(|t| t.slot == a) => a,
            _ => slot,
        };
        *self.audio.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(audio);
        let tile = self.open_tile(app, Placement { slot, channel, title, audible: audio == slot }, &resolved.req, lease).await?;
        self.lock().push(tile);
        Ok(self.tiles())
    }

    async fn open_tile<R: Runtime>(&self, app: &AppHandle<R>, at: Placement, req: &crate::playback::request::StreamRequest, lease: Lease) -> AppResult<Tile> {
        let Placement { slot, channel, title, audible } = at;
        use crate::playback::mpv::{MpvEngine, MpvOptions};
        use crate::playback::native::{self, VideoSurface};
        let main = app.get_webview_window("main").ok_or_else(|| AppError::Internal("main window missing".into()))?;
        let parent = native::parent_handle(&main.as_ref().window())?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        app.run_on_main_thread(move || {
            let _ = tx.send(VideoSurface::create_child(parent));
        })
        .map_err(|e| AppError::Internal(format!("main thread dispatch: {e}")))?;
        let surface = rx.await.map_err(|_| AppError::Internal("surface creation was dropped".into()))??;
        let emitter = app.clone();
        let extra = vec![
            // Small caches: four streams at once must stay light.
            ("demuxer-max-bytes".to_owned(), "24MiB".to_owned()),
            ("demuxer-max-back-bytes".to_owned(), "4MiB".to_owned()),
            ("hls-bitrate".to_owned(), "min".to_owned()),
            ("mute".to_owned(), if audible { "no" } else { "yes" }.to_owned()),
        ];
        let engine = MpvEngine::new(
            MpvOptions { wid: Some(surface.hwnd() as i64), hardware_decoding: true, volume: 100, extra },
            Box::new({
                // Engine states arrive often; the interface only needs status changes.
                let last = std::sync::atomic::AtomicU8::new(u8::MAX);
                move |s| {
                    let status = status_of(s);
                    if last.swap(status as u8, std::sync::atomic::Ordering::SeqCst) != status as u8 {
                        let _ = emitter.emit(TILE_EVENT, (slot, status));
                    }
                }
            }),
        );
        let engine = match engine {
            Ok(e) => e,
            Err(e) => {
                let _ = app.run_on_main_thread(move || surface.destroy());
                return Err(e);
            }
        };
        if let Err(e) = engine.load_with(req, &req.url, &crate::playback::LoadOptions::default()) {
            drop(engine);
            let _ = app.run_on_main_thread(move || surface.destroy());
            return Err(e);
        }
        tracing::info!(slot, live = req.live, "multi-view tile opened");
        Ok(Tile { slot, channel, title, engine: Box::new(engine), surface: Some(surface), _lease: lease })
    }

    /// Places tiles (physical pixels in the main window's client area; None hides).
    pub fn bounds(&self, rects: &[TileRect]) -> AppResult<()> {
        for r in rects {
            if let Some(rect) = r.rect {
                let valid = [rect.x, rect.y, rect.width, rect.height].iter().all(|v| v.is_finite()) && rect.width >= 0.0 && rect.height >= 0.0;
                if !valid {
                    return Err(AppError::InvalidInput("invalid tile rectangle".into()));
                }
            }
        }
        for t in self.lock().iter() {
            if let (Some(r), Some(s)) = (rects.iter().find(|r| r.slot == t.slot), t.surface.as_ref()) {
                s.set_bounds(r.rect);
            }
        }
        Ok(())
    }

    /// Gives the sound to one tile.
    pub fn set_audio(&self, slot: u8) -> AppResult<Vec<TileView>> {
        {
            let tiles = self.lock();
            if !tiles.iter().any(|t| t.slot == slot) {
                return Err(AppError::InvalidInput("that tile is empty".into()));
            }
            for t in tiles.iter() {
                if let Err(e) = t.engine.execute(&PlayerCommand::SetMute { muted: t.slot != slot }) {
                    tracing::warn!(slot = t.slot, "multi-view mute: {e}");
                }
            }
        }
        *self.audio.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(slot);
        Ok(self.tiles())
    }

    /// Empties one tile, releasing its engine, surface and connection.
    pub fn clear<R: Runtime>(&self, app: &AppHandle<R>, slot: u8) {
        let tile = {
            let mut tiles = self.lock();
            tiles.iter().position(|t| t.slot == slot).map(|i| tiles.remove(i))
        };
        if let Some(t) = tile {
            Self::dispose(app, t);
        }
    }

    /// Closes multi-view.
    pub fn close<R: Runtime>(&self, app: &AppHandle<R>) {
        let tiles: Vec<Tile> = std::mem::take(&mut *self.lock());
        for t in tiles {
            Self::dispose(app, t);
        }
        *self.audio.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    fn dispose<R: Runtime>(app: &AppHandle<R>, mut t: Tile) {
        let surface = t.surface.take();
        if let Some(s) = surface.as_ref() {
            s.set_bounds(None);
        }
        // Stops the engine (and its network use) before the window goes.
        drop(t);
        if let Some(s) = surface {
            let _ = app.run_on_main_thread(move || s.destroy());
        }
    }
}
