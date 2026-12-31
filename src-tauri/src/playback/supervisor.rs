//! Watches the engine's state for the current play request and decides when
//! a recovery should run. Engine-agnostic and synchronous; the async part
//! (diagnosis, delay, reload) lives in [`super::recover`].

use std::sync::Mutex;
use std::time::Instant;

use serde::Serialize;
use ts_rs::TS;

use super::machine::{Alarm, Limits, Watchdog};
use super::probe::{Diagnosis, Stage};
use super::recovery::{self, Action, Attempt, Options};
use super::request::StreamRequest;
use super::PlayerState;
use crate::catalog::query::PlayableRef;

/// Sent to the UI as `player://issue`.
#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct PlaybackIssue {
    pub title: String,
    /// "diagnosing" while checking, then "recovering" or "failed".
    pub status: String,
    pub stage: Option<Stage>,
    pub message: String,
    pub action: Option<Action>,
    /// Loads so far for this play request.
    pub attempt: u32,
    pub diagnosis: Option<Diagnosis>,
}

/// Why a recovery started.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cause {
    /// The engine reported a failed load.
    Error,
    /// A live stream ended (server closed it).
    LiveEnd,
    /// Did not open (or show a first frame) in time.
    OpenTimeout,
    /// Stopped making progress while playing.
    Stall,
}

struct Current {
    token: u64,
    req: StreamRequest,
    /// Other versions of the item, best first.
    fallbacks: Vec<PlayableRef>,
    attempt: Attempt,
    hardware: bool,
    errors_seen: u32,
    loads_seen: u32,
    recovering: bool,
    eof_seen: bool,
    watchdog: Watchdog,
    /// Last position seen (resume point for movies after a reload).
    position: Option<f64>,
}

#[derive(Debug, Clone)]
pub struct Trigger {
    pub token: u64,
    pub req: StreamRequest,
    pub attempt: Attempt,
    pub cause: Cause,
    pub hardware: bool,
    pub fallbacks: usize,
}

impl Trigger {
    pub fn url(&self) -> &str {
        url_for(&self.req, self.attempt.form)
    }

    pub fn live_end(&self) -> bool {
        self.cause == Cause::LiveEnd
    }

    pub fn options(&self) -> Options {
        Options { alternates: self.req.alternates.len(), fallbacks: self.fallbacks }
    }

    /// The recovery decision for this trigger (`d` = the network diagnosis,
    /// not needed for a live end).
    pub fn decide(&self, d: Option<&Diagnosis>) -> Action {
        match (self.cause, d) {
            (Cause::LiveEnd, _) => recovery::decide_live_end(&self.attempt),
            (Cause::OpenTimeout | Cause::Stall, Some(d)) => recovery::decide_stall(d, &self.attempt, self.options(), self.hardware, self.cause == Cause::OpenTimeout),
            (Cause::Error, Some(d)) => recovery::decide(d, &self.attempt, self.options(), self.hardware),
            (_, None) => recovery::decide_live_end(&self.attempt),
        }
    }
}

fn url_for(req: &StreamRequest, form: usize) -> &str {
    if form == 0 {
        &req.url
    } else {
        req.alternates.get(form - 1).map_or(&req.url, String::as_str)
    }
}

/// What to do after a recovery decision.
#[derive(Debug, Clone, PartialEq)]
#[allow(clippy::large_enum_variant)] // short-lived, returned once per recovery
pub enum Next {
    /// Reload (same or another form of the stream).
    Load { req: StreamRequest, url: String, software: bool, start: Option<f64> },
    /// Resolve another version of the item, then call [`Supervisor::switch_to`].
    Failover { item: PlayableRef, start: Option<f64> },
    /// Gave up, or the request is no longer current.
    Stop,
}

#[derive(Default)]
pub struct Supervisor {
    current: Mutex<Option<Current>>,
    next_token: Mutex<u64>,
}

impl Supervisor {
    fn lock(&self) -> std::sync::MutexGuard<'_, Option<Current>> {
        self.current.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Starts supervising a new play request. Returns its token.
    pub fn begin(&self, req: StreamRequest, fallbacks: Vec<PlayableRef>, state: &PlayerState, hardware: bool, limits: Limits) -> u64 {
        let token = {
            let mut t = self.next_token.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            *t += 1;
            *t
        };
        *self.lock() = Some(Current {
            token,
            req,
            fallbacks,
            attempt: Attempt { loads: 1, ..Attempt::default() },
            hardware,
            errors_seen: state.error_count,
            loads_seen: state.load_count,
            recovering: false,
            eof_seen: false,
            watchdog: Watchdog::new(Instant::now(), limits),
            position: None,
        });
        token
    }

    pub fn clear(&self) {
        *self.lock() = None;
    }

    pub fn current_request(&self) -> Option<(StreamRequest, String)> {
        self.lock().as_ref().map(|c| (c.req.clone(), url_for(&c.req, c.attempt.form).to_owned()))
    }

    pub fn is_recovering(&self) -> bool {
        self.lock().as_ref().is_some_and(|c| c.recovering)
    }

    /// Feeds an engine state; returns a trigger when recovery should start.
    pub fn observe(&self, s: &PlayerState) -> Option<Trigger> {
        let mut guard = self.lock();
        let c = guard.as_mut()?;
        if s.load_count > c.loads_seen {
            c.loads_seen = s.load_count;
            c.eof_seen = false;
        }
        if s.restarted && s.position.is_some() {
            c.position = s.position;
        }
        if c.recovering {
            return None;
        }
        let failed = s.error_count > c.errors_seen;
        let live_end = !failed && c.req.live && s.eof && !s.paused && !c.eof_seen && c.loads_seen > 0;
        if failed {
            c.errors_seen = s.error_count;
        }
        if live_end {
            c.eof_seen = true;
        }
        if !(failed || live_end) {
            return None;
        }
        Some(Self::trigger(c, if failed { Cause::Error } else { Cause::LiveEnd }))
    }

    /// Time-based checks (call regularly): a stream that never opens, or stalls.
    pub fn tick(&self, now: Instant, s: &PlayerState) -> Option<Trigger> {
        let mut guard = self.lock();
        let c = guard.as_mut()?;
        if c.recovering {
            return None;
        }
        let cause = match c.watchdog.tick(now, s)? {
            Alarm::OpenTimeout => Cause::OpenTimeout,
            Alarm::Stall => Cause::Stall,
        };
        Some(Self::trigger(c, cause))
    }

    fn trigger(c: &mut Current, cause: Cause) -> Trigger {
        c.recovering = true;
        Trigger { token: c.token, req: c.req.clone(), attempt: c.attempt, cause, hardware: c.hardware, fallbacks: c.fallbacks.len() }
    }

    /// Records the chosen action and says what to load next.
    pub fn apply(&self, token: u64, action: &Action, cause: Cause, limits: Limits) -> Next {
        let mut guard = self.lock();
        let Some(c) = guard.as_mut().filter(|c| c.token == token) else { return Next::Stop };
        recovery::advance(&mut c.attempt, action, cause == Cause::LiveEnd);
        // Movies continue where they were; live joins the live edge.
        let start = if c.req.live { None } else { c.position };
        match action {
            Action::GiveUp { .. } => {
                *guard = None;
                Next::Stop
            }
            Action::Failover { index } => match c.fallbacks.get(*index as usize) {
                // Stays "recovering" until the new version is loaded.
                Some(item) => Next::Failover { item: *item, start },
                None => {
                    *guard = None;
                    Next::Stop
                }
            },
            _ => {
                c.recovering = false;
                c.watchdog.reset(Instant::now(), limits);
                Next::Load { req: c.req.clone(), url: url_for(&c.req, c.attempt.form).to_owned(), software: c.attempt.software, start }
            }
        }
    }

    /// The failover version was resolved: it becomes the current request.
    /// Returns false when the request is no longer current.
    pub fn switch_to(&self, token: u64, req: StreamRequest, limits: Limits) -> bool {
        let mut guard = self.lock();
        let Some(c) = guard.as_mut().filter(|c| c.token == token) else { return false };
        c.req = req;
        c.recovering = false;
        c.watchdog.reset(Instant::now(), limits);
        true
    }

    /// Failover could not resolve the version: give up on this request.
    pub fn abandon(&self, token: u64) {
        let mut guard = self.lock();
        if guard.as_ref().is_some_and(|c| c.token == token) {
            *guard = None;
        }
    }

    pub fn is_current(&self, token: u64) -> bool {
        self.lock().as_ref().is_some_and(|c| c.token == token)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use crate::ids::ChannelVariantId;

    const L: Limits = Limits { open_timeout: Duration::from_secs(10), stall: Duration::from_secs(5) };

    fn req(live: bool) -> StreamRequest {
        StreamRequest {
            url: "http://h/1.ts".into(),
            user_agent: "UA".into(),
            referrer: None,
            headers: vec![],
            secret_headers: vec![],
            live,
            alternates: vec!["http://h/1.m3u8".into()],
            scrub: vec![],
            title: "One".into(),
        }
    }

    fn load(n: Next) -> (String, bool, Option<f64>) {
        match n {
            Next::Load { url, software, start, .. } => (url, software, start),
            other => panic!("expected a load, got {other:?}"),
        }
    }

    #[test]
    fn errors_trigger_once_and_alternates_are_followed() {
        let sup = Supervisor::default();
        let mut s = PlayerState { error_count: 3, ..PlayerState::default() };
        let token = sup.begin(req(true), vec![], &s, true, L);
        assert!(sup.observe(&s).is_none(), "old errors are not this request's");
        s.error_count = 4;
        let t = sup.observe(&s).expect("trigger");
        assert_eq!(t.cause, Cause::Error);
        assert!(sup.is_recovering());
        assert!(sup.observe(&s).is_none(), "no second trigger while recovering");
        let (url, sw, _) = load(sup.apply(token, &Action::Alternate { form: 1 }, t.cause, L));
        assert_eq!((url.as_str(), sw), ("http://h/1.m3u8", false));
        s.error_count = 5;
        let t = sup.observe(&s).unwrap();
        assert_eq!(t.url(), "http://h/1.m3u8");
        assert_eq!(sup.apply(token, &Action::GiveUp { reason: "x".into() }, t.cause, L), Next::Stop);
        assert!(sup.current_request().is_none());
    }

    #[test]
    fn live_end_triggers_reconnect_but_vod_end_does_not() {
        let sup = Supervisor::default();
        let mut s = PlayerState::default();
        let token = sup.begin(req(true), vec![], &s, true, L);
        s.load_count = 1;
        assert!(sup.observe(&s).is_none());
        s.eof = true;
        let t = sup.observe(&s).unwrap();
        assert!(t.live_end());
        assert!(matches!(t.decide(None), Action::Retry { .. }));
        load(sup.apply(token, &Action::Retry { delay_ms: 0 }, t.cause, L));
        assert!(sup.observe(&s).is_none(), "same EOF is not re-reported");

        let vod = Supervisor::default();
        let mut s = PlayerState { load_count: 1, ..PlayerState::default() };
        vod.begin(req(false), vec![], &s, true, L);
        s.eof = true;
        assert!(vod.observe(&s).is_none());
    }

    #[test]
    fn stalls_trigger_through_the_watchdog_and_movies_resume() {
        let sup = Supervisor::default();
        let mut s = PlayerState { restarted: true, position: Some(42.0), load_count: 1, ..PlayerState::default() };
        let token = sup.begin(req(false), vec![], &s, true, L);
        assert!(sup.observe(&s).is_none());
        let now = Instant::now();
        assert!(sup.tick(now, &s).is_none());
        s.paused_for_cache = true;
        let t = sup.tick(now + Duration::from_secs(6), &s).expect("stall");
        assert_eq!(t.cause, Cause::Stall);
        let (_, _, start) = load(sup.apply(token, &Action::Retry { delay_ms: 0 }, t.cause, L));
        assert_eq!(start, Some(42.0), "the movie continues where it stalled");
    }

    #[test]
    fn failover_switches_to_another_version() {
        let sup = Supervisor::default();
        let mut s = PlayerState::default();
        let other = PlayableRef::Channel(ChannelVariantId(7));
        let token = sup.begin(req(true), vec![other], &s, true, L);
        s.error_count = 1;
        let t = sup.observe(&s).unwrap();
        assert_eq!(t.fallbacks, 1);
        assert_eq!(sup.apply(token, &Action::Failover { index: 0 }, t.cause, L), Next::Failover { item: other, start: None });
        assert!(sup.is_recovering(), "recovering until the new version is loaded");
        let mut next = req(true);
        next.url = "http://other/7.ts".into();
        assert!(sup.switch_to(token, next, L));
        assert_eq!(sup.current_request().unwrap().1, "http://other/7.ts");
        assert!(!sup.is_recovering());
    }

    #[test]
    fn stale_tokens_are_ignored() {
        let sup = Supervisor::default();
        let s = PlayerState::default();
        let old = sup.begin(req(true), vec![], &s, true, L);
        let _new = sup.begin(req(true), vec![], &s, true, L);
        assert_eq!(sup.apply(old, &Action::Retry { delay_ms: 0 }, Cause::Error, L), Next::Stop);
        assert!(!sup.switch_to(old, req(true), L));
        assert!(!sup.is_current(old));
    }
}
