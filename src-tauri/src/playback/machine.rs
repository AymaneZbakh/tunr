//! Time-based failure detection: a stream that never opens, or one that stops
//! making progress while it should be playing. Pure (time is passed in), so
//! the rules are unit-tested without waiting.

use std::time::{Duration, Instant};

use super::PlayerState;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Alarm {
    /// Still opening (or no first frame) after the profile's open timeout.
    OpenTimeout,
    /// Playing, not paused, but the position has not moved for the stall limit.
    Stall,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Limits {
    pub open_timeout: Duration,
    pub stall: Duration,
}

impl Limits {
    pub fn from_plan(p: &super::control::BufferPlan) -> Self {
        Self { open_timeout: Duration::from_secs(p.open_timeout_secs.into()), stall: Duration::from_secs(p.stall_secs.into()) }
    }
}

#[derive(Debug, Clone)]
pub struct Watchdog {
    limits: Limits,
    load_at: Instant,
    last_progress: Instant,
    last_pos: Option<f64>,
    /// One alarm per load: the recovery that follows resets the watchdog.
    fired: bool,
}

impl Watchdog {
    pub fn new(now: Instant, limits: Limits) -> Self {
        Self { limits, load_at: now, last_progress: now, last_pos: None, fired: false }
    }

    /// A new load was issued (first play, retry, failover).
    pub fn reset(&mut self, now: Instant, limits: Limits) {
        *self = Self::new(now, limits);
    }

    pub fn tick(&mut self, now: Instant, s: &PlayerState) -> Option<Alarm> {
        if self.fired {
            return None;
        }
        if !s.restarted {
            // Not started yet: opening, or loaded and waiting for the first frame.
            if (s.opening || !s.idle) && now.duration_since(self.load_at) > self.limits.open_timeout {
                self.fired = true;
                return Some(Alarm::OpenTimeout);
            }
            return None;
        }
        let moved = match (self.last_pos, s.position) {
            (Some(a), Some(b)) => (b - a).abs() > 0.01,
            (None, Some(_)) => true,
            _ => false,
        };
        // Time the user (or the end of a movie) holds playback does not count.
        if moved || (s.paused && !s.paused_for_cache) || s.seeking || s.eof || s.idle {
            self.last_progress = now;
        }
        self.last_pos = s.position;
        if now.duration_since(self.last_progress) > self.limits.stall {
            self.fired = true;
            return Some(Alarm::Stall);
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const L: Limits = Limits { open_timeout: Duration::from_secs(10), stall: Duration::from_secs(5) };

    fn at(t0: Instant, secs: u64) -> Instant {
        t0 + Duration::from_secs(secs)
    }

    #[test]
    fn a_stream_that_never_opens_times_out_once() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(t0, L);
        let opening = PlayerState { opening: true, idle: true, ..PlayerState::default() };
        assert_eq!(w.tick(at(t0, 9), &opening), None);
        assert_eq!(w.tick(at(t0, 11), &opening), Some(Alarm::OpenTimeout));
        assert_eq!(w.tick(at(t0, 30), &opening), None, "one alarm per load");
        w.reset(at(t0, 30), L);
        let loaded_no_frame = PlayerState::default();
        assert_eq!(w.tick(at(t0, 41), &loaded_no_frame), Some(Alarm::OpenTimeout), "loaded but no first frame also counts");
    }

    #[test]
    fn stalls_are_detected_but_pauses_are_not() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(t0, L);
        let mut s = PlayerState { restarted: true, position: Some(1.0), ..PlayerState::default() };
        assert_eq!(w.tick(at(t0, 1), &s), None);
        s.position = Some(2.0);
        assert_eq!(w.tick(at(t0, 2), &s), None);
        // The user pauses for a long time: no alarm.
        s.paused = true;
        assert_eq!(w.tick(at(t0, 60), &s), None);
        s.paused = false;
        assert_eq!(w.tick(at(t0, 61), &s), None);
        // The cache runs dry and nothing moves.
        s.paused_for_cache = true;
        assert_eq!(w.tick(at(t0, 64), &s), None);
        assert_eq!(w.tick(at(t0, 67), &s), Some(Alarm::Stall));
    }

    #[test]
    fn idle_or_ended_streams_never_stall() {
        let t0 = Instant::now();
        let mut w = Watchdog::new(t0, L);
        let ended = PlayerState { restarted: true, eof: true, paused: true, position: Some(100.0), ..PlayerState::default() };
        assert_eq!(w.tick(at(t0, 1), &ended), None);
        assert_eq!(w.tick(at(t0, 100), &ended), None);
        let stopped = PlayerState { idle: true, ..PlayerState::default() };
        let mut w = Watchdog::new(t0, L);
        assert_eq!(w.tick(at(t0, 100), &stopped), None);
    }
}
