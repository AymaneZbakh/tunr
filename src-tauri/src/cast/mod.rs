//! Playing on a TV instead of here: DLNA/UPnP media renderers on the home
//! network ([`dlna`]), fed through a private relay ([`relay`]).
//!
//! Chromecast is deliberately absent: its devices present certificates that
//! cannot be verified, and TUNR always verifies certificates.

pub mod dlna;
pub mod relay;

use std::collections::HashMap;
use std::sync::{Arc, Mutex, RwLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

use crate::error::{AppError, AppResult};
use crate::playback::request::StreamRequest;

use dlna::{soap, value, Renderer};
use relay::{Relay, Source};

pub const CAST_EVENT: &str = "cast://state";
/// How long a TV may take to start playing.
const START_LIMIT: Duration = Duration::from_secs(40);
/// Unanswered polls before the TV is given up.
const LOST_AFTER: u32 = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CastDevice {
    pub id: String,
    pub name: String,
    pub model: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Default, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export)]
pub enum CastPhase {
    /// Nothing on a TV.
    #[default]
    Off,
    Connecting,
    Playing,
    Paused,
    /// Played to the end.
    Ended,
    /// Stopped, here or on the TV.
    Stopped,
    /// Something else plays here now.
    Replaced,
    Failed,
}

impl CastPhase {
    pub fn active(self) -> bool {
        matches!(self, Self::Connecting | Self::Playing | Self::Paused)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Default, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct CastState {
    pub phase: CastPhase,
    pub device: String,
    pub title: String,
    pub live: bool,
    /// Seconds.
    pub position: f64,
    pub duration: Option<f64>,
    pub seekable: bool,
    /// 0–100; None: the TV does not say.
    pub volume: Option<u32>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize, TS)]
#[serde(rename_all = "camelCase", tag = "type")]
#[ts(export)]
pub enum CastCommand {
    Play,
    Pause,
    Stop,
    Seek { seconds: f64 },
    Volume { level: u32 },
}

type Emit = Arc<dyn Fn(&CastState) + Send + Sync>;

struct Session {
    http: reqwest::Client,
    tv: Renderer,
    cancel: CancellationToken,
    state: Mutex<CastState>,
    emit: Option<Emit>,
}

impl Session {
    fn snapshot(&self) -> CastState {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Changes the state (nothing more once it is over) and tells everyone.
    fn update(&self, f: impl FnOnce(&mut CastState)) {
        let changed = {
            let mut s = self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if !s.phase.active() {
                return;
            }
            let before = s.clone();
            f(&mut s);
            (*s != before).then(|| s.clone())
        };
        if let (Some(s), Some(emit)) = (changed, &self.emit) {
            emit(&s);
        }
    }

    /// Ends the session: the TV is told to stop, in the background.
    fn finish(self: &Arc<Self>, phase: CastPhase, error: Option<String>) {
        let was = self.snapshot().phase.active();
        self.update(|s| {
            s.phase = phase;
            s.error = error;
        });
        self.cancel.cancel();
        if was {
            let me = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                let _ = soap(&me.http, &me.tv.transport, "Stop", &[]).await;
            });
        }
    }

    async fn start(&self, title: &str, relay: &Relay) -> AppResult<()> {
        let src = relay.source();
        let meta = dlna::didl(title, &relay.url, &src.mime, src.seekable(), src.len);
        // Some TVs refuse a new stream while still on the last one.
        let _ = soap(&self.http, &self.tv.transport, "Stop", &[]).await;
        soap(&self.http, &self.tv.transport, "SetAVTransportURI", &[("CurrentURI", &relay.url), ("CurrentURIMetaData", &meta)]).await?;
        // Some need a moment between the two.
        if soap(&self.http, &self.tv.transport, "Play", &[("Speed", "1")]).await.is_err() {
            tokio::time::sleep(Duration::from_millis(1200)).await;
            soap(&self.http, &self.tv.transport, "Play", &[("Speed", "1")]).await?;
        }
        Ok(())
    }

    async fn seek(&self, seconds: f64) -> AppResult<()> {
        soap(&self.http, &self.tv.transport, "Seek", &[("Unit", "REL_TIME"), ("Target", &dlna::clock(seconds))]).await.map(|_| ())
    }

    async fn read_volume(&self) {
        let Some(rc) = &self.tv.rendering else { return };
        if let Ok(v) = soap(&self.http, rc, "GetVolume", &[("Channel", "Master")]).await {
            let level = value(&v, "CurrentVolume").and_then(|v| v.parse::<u32>().ok());
            self.update(|s| s.volume = level.map(|l| l.min(100)));
        }
    }

    /// Follows what the TV does until it is over.
    async fn follow(self: Arc<Self>, relay: Relay, start: f64) {
        let began = Instant::now();
        let (mut played, mut lost, mut stopped, mut tick) = (false, 0u32, 0u32, 0u32);
        let mut resume = (start > 5.0 && relay.source().seekable()).then_some(start);
        loop {
            tokio::select! {
                () = self.cancel.cancelled() => return,
                () = tokio::time::sleep(Duration::from_secs(1)) => {}
            }
            if tick % 6 == 0 {
                self.read_volume().await;
            }
            tick += 1;
            if !played && began.elapsed() >= START_LIMIT {
                let why = relay.error().unwrap_or_else(|| {
                    "The TV did not start playing. It may not support this video format, or the Windows firewall may be blocking TUNR.".into()
                });
                self.finish(CastPhase::Failed, Some(why));
                return;
            }
            let Ok(info) = soap(&self.http, &self.tv.transport, "GetTransportInfo", &[]).await else {
                lost += 1;
                if lost >= LOST_AFTER {
                    self.finish(CastPhase::Failed, Some("The TV no longer answers.".into()));
                    return;
                }
                continue;
            };
            lost = 0;
            match value(&info, "CurrentTransportState").unwrap_or("") {
                state @ ("PLAYING" | "PAUSED_PLAYBACK") => {
                    stopped = 0;
                    if state == "PLAYING" && !played {
                        played = true;
                        self.update(|s| s.phase = CastPhase::Playing);
                        if let Some(at) = resume.take() {
                            let _ = self.seek(at).await;
                            continue;
                        }
                    }
                    let at = soap(&self.http, &self.tv.transport, "GetPositionInfo", &[]).await.unwrap_or_default();
                    let position = value(&at, "RelTime").and_then(dlna::seconds);
                    let duration = value(&at, "TrackDuration").and_then(dlna::seconds).filter(|d| *d > 0.0);
                    let phase = if state == "PLAYING" { CastPhase::Playing } else { CastPhase::Paused };
                    self.update(|s| {
                        s.phase = phase;
                        if let Some(p) = position {
                            s.position = p;
                        }
                        if !s.live {
                            s.duration = duration.or(s.duration);
                        }
                    });
                }
                "STOPPED" | "NO_MEDIA_PRESENT" if played => {
                    // Twice: some TVs pass through it while skipping.
                    stopped += 1;
                    if stopped >= 2 {
                        let s = self.snapshot();
                        let end = s.duration.is_some_and(|d| s.position >= d - 20.0);
                        match relay.error().filter(|_| !end) {
                            Some(e) => self.finish(CastPhase::Failed, Some(e)),
                            None => self.finish(if end { CastPhase::Ended } else { CastPhase::Stopped }, None),
                        }
                        return;
                    }
                }
                _ => {}
            }
        }
    }
}

/// What to play, from the player.
pub struct CastItem {
    pub req: StreamRequest,
    pub url: String,
    pub title: String,
    pub position: f64,
    pub duration: Option<f64>,
}

#[derive(Default)]
pub struct CastService {
    devices: Mutex<HashMap<String, Renderer>>,
    session: Mutex<Option<Arc<Session>>>,
    emit: RwLock<Option<Emit>>,
}

impl CastService {
    pub fn set_emitter(&self, emit: Emit) {
        *self.emit.write().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(emit);
    }

    fn session(&self) -> Option<Arc<Session>> {
        self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    pub fn state(&self) -> CastState {
        self.session().map(|s| s.snapshot()).unwrap_or_default()
    }

    pub fn active(&self) -> bool {
        self.state().phase.active()
    }

    pub async fn discover(&self) -> AppResult<Vec<CastDevice>> {
        let found = dlna::discover(&dlna::client()?, Duration::from_secs(3)).await;
        let list = found.iter().map(|r| CastDevice { id: r.id.clone(), name: r.name.clone(), model: r.model.clone() }).collect();
        let mut known = self.devices.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        known.extend(found.into_iter().map(|r| (r.id.clone(), r)));
        Ok(list)
    }

    /// Marks a cast to `device` as begun, before the stream moves over: from
    /// here the source's connection counts as in use.
    pub fn begin(&self, device: &str, item: &CastItem) -> AppResult<()> {
        let tv = self.devices.lock().unwrap_or_else(std::sync::PoisonError::into_inner).get(device).cloned();
        let tv = tv.ok_or_else(|| AppError::InvalidInput("That TV is no longer there. Search again.".into()))?;
        self.end(CastPhase::Replaced);
        let state = CastState {
            phase: CastPhase::Connecting,
            device: tv.name.clone(),
            title: item.title.clone(),
            live: item.req.live,
            position: if item.req.live { 0.0 } else { item.position },
            duration: item.duration.filter(|_| !item.req.live),
            ..CastState::default()
        };
        let emit = self.emit.read().unwrap_or_else(std::sync::PoisonError::into_inner).clone();
        let s = Session { http: dlna::client()?, tv, cancel: CancellationToken::new(), state: Mutex::new(state.clone()), emit: emit.clone() };
        *self.session.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Arc::new(s));
        if let Some(e) = &emit {
            e(&state);
        }
        Ok(())
    }

    /// Sends the item begun with [`Self::begin`] to its TV.
    pub async fn start(&self, http: reqwest::Client, item: CastItem) -> AppResult<CastState> {
        let s = self.session().ok_or(AppError::Cancelled)?;
        let started = async {
            let src = Source::probe(http, item.req, item.url, &s.cancel).await.map_err(|f| match f {
                crate::media::fetch::Failure::Cancelled => AppError::Cancelled,
                f => AppError::Playback(f.message().to_owned()),
            })?;
            let relay = Relay::start(src, s.tv.ip.into(), s.cancel.clone()).await?;
            s.update(|st| st.seekable = relay.source().seekable());
            s.start(&item.title, &relay).await?;
            tracing::info!(live = s.snapshot().live, "casting");
            tauri::async_runtime::spawn(Arc::clone(&s).follow(relay, item.position));
            Ok::<_, AppError>(())
        };
        let r = tokio::select! {
            () = s.cancel.cancelled() => Err(AppError::Cancelled),
            r = started => r,
        };
        if let Err(e) = r {
            s.finish(CastPhase::Failed, Some(crate::logging::redact(&e.to_string())));
            return Err(e);
        }
        Ok(s.snapshot())
    }

    pub async fn command(&self, cmd: CastCommand) -> AppResult<()> {
        let Some(s) = self.session().filter(|s| s.snapshot().phase.active()) else { return Ok(()) };
        match cmd {
            CastCommand::Play => {
                soap(&s.http, &s.tv.transport, "Play", &[("Speed", "1")]).await?;
                s.update(|st| st.phase = CastPhase::Playing);
            }
            CastCommand::Pause => {
                soap(&s.http, &s.tv.transport, "Pause", &[]).await?;
                s.update(|st| st.phase = CastPhase::Paused);
            }
            CastCommand::Stop => s.finish(CastPhase::Stopped, None),
            CastCommand::Seek { seconds } => {
                if !seconds.is_finite() || seconds < 0.0 {
                    return Err(AppError::InvalidInput("invalid position".into()));
                }
                s.seek(seconds).await?;
                s.update(|st| st.position = seconds);
            }
            CastCommand::Volume { level } => {
                let rc = s.tv.rendering.as_ref().ok_or_else(|| AppError::Playback("This TV's volume cannot be set from here".into()))?;
                let level = level.min(100);
                soap(&s.http, rc, "SetVolume", &[("Channel", "Master"), ("DesiredVolume", &level.to_string())]).await?;
                s.update(|st| st.volume = Some(level));
            }
        }
        Ok(())
    }

    /// Ends the cast, if there is one.
    pub fn end(&self, phase: CastPhase) {
        if let Some(s) = self.session() {
            s.finish(phase, None);
        }
    }
}
