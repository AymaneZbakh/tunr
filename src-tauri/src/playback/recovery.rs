//! Bounded, explainable recovery after a playback failure.
//!
//! The decision is a pure function of the [`Diagnosis`] and what has already
//! been tried, so it is testable and can never loop:
//!
//! * 401 → stop (credentials are wrong; retrying only risks a lockout).
//! * 403 / 404 / other 4xx / unusable content → the next form of the stream
//!   (e.g. HLS instead of MPEG-TS), then another version of the item from
//!   another source, else stop.
//! * Transient network trouble (connect, timeout, 5xx, 429, dropped
//!   transfer, DNS) → retry the same form up to twice with backoff, then the
//!   next form, then another version, then stop.
//! * Network fine → decoder problem: switch hardware decoding off once,
//!   then the next form, then another version, then stop.
//! * Stalled or never opened, while the network looks fine → reconnect up to
//!   twice, then the next form, then another version, then stop.
//! * DRM-style encryption → stop immediately.
//! * A live stream that simply ended → reconnect up to three times.
//!
//! At most [`MAX_ATTEMPTS`] loads per play request, whatever happens.

use serde::Serialize;
use ts_rs::TS;

use super::probe::{Diagnosis, Stage};
use crate::net::HttpFailure;

pub const MAX_ATTEMPTS: u32 = 8;
const MAX_RETRIES: u32 = 2;
const MAX_LIVE_RECONNECTS: u32 = 3;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Attempt {
    /// 0 = primary URL, n = alternates[n - 1].
    pub form: usize,
    /// Retries of the current form.
    pub retries: u32,
    pub software: bool,
    /// Loads so far (the first one included).
    pub loads: u32,
    pub reconnects: u32,
    /// 0 = the version the user chose, n = fallbacks[n - 1].
    pub fallback: usize,
}

#[derive(Debug, Clone, PartialEq, Serialize, TS)]
#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]
#[ts(export)]
pub enum Action {
    Retry { delay_ms: u32 },
    Alternate { form: u32 },
    SoftwareDecode,
    /// Switch to another version of the same channel or title (fallbacks[index]).
    Failover { index: u32 },
    GiveUp { reason: String },
}

/// What is left to try besides the current URL.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Options {
    /// Other forms of the current stream.
    pub alternates: usize,
    /// Other versions of the item.
    pub fallbacks: usize,
}

/// The next form of this stream, else the next version of the item.
fn next_source(a: &Attempt, o: Options) -> Option<Action> {
    if a.form < o.alternates {
        Some(Action::Alternate { form: (a.form + 1) as u32 })
    } else if a.fallback < o.fallbacks {
        Some(Action::Failover { index: a.fallback as u32 })
    } else {
        None
    }
}

fn exhausted(a: &Attempt, d: &Diagnosis) -> Option<Action> {
    (a.loads >= MAX_ATTEMPTS).then(|| Action::GiveUp { reason: format!("stopped after {} attempts: {}", a.loads, d.message) })
}

pub fn decide(d: &Diagnosis, a: &Attempt, o: Options, hardware_active: bool) -> Action {
    if let Some(stop) = exhausted(a, d) {
        return stop;
    }
    let give_up = |why: &str| Action::GiveUp { reason: why.to_owned() };

    if d.network_ok() {
        if !a.software && hardware_active {
            return Action::SoftwareDecode;
        }
        return next_source(a, o).unwrap_or_else(|| give_up(&format!("the stream is reachable but could not be decoded ({})", d.message)));
    }
    if d.failed_stage == Some(Stage::Key) && d.failure.is_none() && d.message.contains("DRM") {
        return give_up(&d.message);
    }
    match d.failure {
        // Another source has its own account: worth a try, this one is not.
        Some(HttpFailure::Unauthorized) => if a.fallback < o.fallbacks { Action::Failover { index: a.fallback as u32 } } else { give_up(&d.message) },
        Some(f) if f.is_transient() || f == HttpFailure::Dns => {
            if a.retries < MAX_RETRIES {
                Action::Retry { delay_ms: 1000 * 3u32.pow(a.retries) }
            } else {
                next_source(a, o).unwrap_or_else(|| give_up(&d.message))
            }
        }
        _ => next_source(a, o).unwrap_or_else(|| give_up(&d.message)),
    }
}

/// The stream stalled or never opened. When the network check fails, the
/// usual rules apply; when it passes, reconnect a little, then move on.
pub fn decide_stall(d: &Diagnosis, a: &Attempt, o: Options, hardware_active: bool, opening: bool) -> Action {
    if !d.network_ok() {
        return decide(d, a, o, hardware_active);
    }
    if let Some(stop) = exhausted(a, d) {
        return stop;
    }
    if a.retries < MAX_RETRIES {
        return Action::Retry { delay_ms: 500 * (a.retries + 1) };
    }
    next_source(a, o).unwrap_or_else(|| Action::GiveUp {
        reason: if opening { "the stream did not start in time".into() } else { "the stream keeps stalling; the connection may be too slow".into() },
    })
}

/// A live stream reached its end (the server closed it): reconnect, bounded.
pub fn decide_live_end(a: &Attempt) -> Action {
    if a.reconnects < MAX_LIVE_RECONNECTS && a.loads < MAX_ATTEMPTS + MAX_LIVE_RECONNECTS {
        Action::Retry { delay_ms: 500 * (a.reconnects + 1) }
    } else {
        Action::GiveUp { reason: "the live stream keeps ending; the channel may be offline".into() }
    }
}

/// Applies an action to the attempt state.
pub fn advance(a: &mut Attempt, action: &Action, live_end: bool) {
    a.loads += 1;
    match action {
        Action::Retry { .. } if live_end => a.reconnects += 1,
        Action::Retry { .. } => a.retries += 1,
        Action::Alternate { form } => {
            a.form = *form as usize;
            a.retries = 0;
        }
        Action::SoftwareDecode => a.software = true,
        Action::Failover { index } => {
            a.fallback = *index as usize + 1;
            a.form = 0;
            a.retries = 0;
            a.software = false;
        }
        Action::GiveUp { .. } => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::playback::probe::StreamFormat;

    fn diag(stage: Option<Stage>, failure: Option<HttpFailure>) -> Diagnosis {
        Diagnosis {
            failed_stage: stage,
            failure,
            http_status: None,
            format: StreamFormat::MpegTs,
            message: "m".into(),
            passed: vec![],
            variants: 0,
            encrypted: false,
            cross_origin_redirect: false,
        }
    }

    fn opts(alternates: usize, fallbacks: usize) -> Options {
        Options { alternates, fallbacks }
    }

    fn run(d: &Diagnosis, o: Options, hw: bool) -> Vec<Action> {
        let mut a = Attempt { loads: 1, ..Attempt::default() };
        let mut out = Vec::new();
        loop {
            let act = decide(d, &a, o, hw);
            out.push(act.clone());
            if matches!(act, Action::GiveUp { .. }) || out.len() > 20 {
                return out;
            }
            advance(&mut a, &act, false);
        }
    }

    #[test]
    fn unauthorized_never_retries_the_same_account() {
        let d = diag(Some(Stage::Authentication), Some(HttpFailure::Unauthorized));
        let acts = run(&d, opts(1, 0), true);
        assert_eq!(acts.len(), 1);
        assert!(matches!(acts[0], Action::GiveUp { .. }));
        // Another source's version has its own account.
        assert_eq!(run(&d, opts(1, 1), true)[0], Action::Failover { index: 0 });
    }

    #[test]
    fn not_found_tries_the_alternate_form_then_other_versions() {
        let acts = run(&diag(Some(Stage::Segment), Some(HttpFailure::NotFound)), opts(1, 2), true);
        // Each version gets its own forms tried before the next version.
        assert_eq!(
            acts[..5],
            [Action::Alternate { form: 1 }, Action::Failover { index: 0 }, Action::Alternate { form: 1 }, Action::Failover { index: 1 }, Action::Alternate { form: 1 }]
        );
        assert!(matches!(acts[5], Action::GiveUp { .. }));
        assert_eq!(acts.len(), 6);
    }

    #[test]
    fn transient_errors_retry_with_backoff_then_fall_back() {
        let acts = run(&diag(Some(Stage::Connection), Some(HttpFailure::Timeout)), opts(1, 0), true);
        assert_eq!(acts[..3], [Action::Retry { delay_ms: 1000 }, Action::Retry { delay_ms: 3000 }, Action::Alternate { form: 1 }]);
        assert!(acts.len() <= MAX_ATTEMPTS as usize + 1);
        assert!(matches!(acts.last(), Some(Action::GiveUp { .. })));
    }

    #[test]
    fn attempts_are_bounded_even_with_many_versions() {
        let acts = run(&diag(Some(Stage::Connection), Some(HttpFailure::Timeout)), opts(1, 10), true);
        assert!(acts.len() <= MAX_ATTEMPTS as usize, "{acts:?}");
        assert!(matches!(acts.last(), Some(Action::GiveUp { .. })));
    }

    #[test]
    fn decoder_failures_switch_to_software_once() {
        let acts = run(&diag(None, None), opts(0, 0), true);
        assert_eq!(acts, vec![Action::SoftwareDecode, Action::GiveUp { reason: "the stream is reachable but could not be decoded (m)".into() }]);
        assert_eq!(run(&diag(None, None), opts(0, 0), false).len(), 1, "already in software");
        // A new version starts on the hardware decoder again.
        let mut a = Attempt { loads: 2, software: true, ..Attempt::default() };
        advance(&mut a, &Action::Failover { index: 0 }, false);
        assert!(!a.software && a.fallback == 1 && a.form == 0);
    }

    #[test]
    fn stalls_reconnect_then_move_on() {
        let ok = diag(None, None);
        let mut a = Attempt { loads: 1, ..Attempt::default() };
        let mut acts = Vec::new();
        loop {
            let act = decide_stall(&ok, &a, opts(1, 1), true, false);
            acts.push(act.clone());
            if matches!(act, Action::GiveUp { .. }) {
                break;
            }
            advance(&mut a, &act, false);
        }
        assert_eq!(acts[..4], [Action::Retry { delay_ms: 500 }, Action::Retry { delay_ms: 1000 }, Action::Alternate { form: 1 }, Action::Retry { delay_ms: 500 }]);
        assert!(acts.contains(&Action::Failover { index: 0 }));
        // A failing network check falls back to the normal rules.
        let net = diag(Some(Stage::Authentication), Some(HttpFailure::Unauthorized));
        assert!(matches!(decide_stall(&net, &Attempt { loads: 1, ..Attempt::default() }, opts(0, 0), true, true), Action::GiveUp { .. }));
    }

    #[test]
    fn drm_stops_and_live_ends_reconnect_bounded() {
        let mut d = diag(Some(Stage::Key), None);
        d.message = "the stream uses SAMPLE-AES encryption, which needs a DRM system".into();
        assert!(matches!(run(&d, opts(1, 1), true)[0], Action::GiveUp { .. }));
        let mut a = Attempt { loads: 1, ..Attempt::default() };
        let mut n = 0;
        while let Action::Retry { .. } = decide_live_end(&a) {
            advance(&mut a, &Action::Retry { delay_ms: 0 }, true);
            n += 1;
        }
        assert_eq!(n, MAX_LIVE_RECONNECTS);
    }
}
