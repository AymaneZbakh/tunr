//! [`Tracker`]: shared progress of one import, cheap to update from any stage,
//! and the fingerprints a refresh compares with the last import.

use super::*;

pub(super) struct State {
    pub(super) phase: ImportPhase,
    pub(super) strategy: Option<String>,
    pub(super) progressive: bool,
    pub(super) summary: ImportSummary,
    pub(super) sections: Vec<SectionState>,
    pub(super) samples: Vec<MalformedSample>,
    pub(super) warnings: Vec<String>,
    pub(super) message: Option<String>,
    pub(super) last_emit: Instant,
    /// Fingerprints of the bodies the last successful import read, by part
    /// ("m3u", "xtream:live", …), and those read by this import.
    pub(super) previous_fingerprints: HashMap<String, String>,
    pub(super) fingerprints: HashMap<String, String>,
    /// Mixed into every fingerprint: what else decides the stored rows.
    pub(super) salt: String,
    /// Parts whose body matched the last import: not parsed or written again.
    pub(super) unchanged: HashSet<String>,
}

/// Shared progress state for one import; cheap to update from any stage.
pub struct Tracker {
    pub(super) playlist: PlaylistId,
    pub(super) start: Instant,
    pub(super) bytes: AtomicU64,
    pub(super) total_bytes: AtomicU64,
    pub(super) parsed: AtomicU64,
    pub(super) malformed: AtomicU64,
    /// Microseconds since start + 1 (0 = not yet).
    pub(super) first_record: AtomicU64,
    pub(super) first_commit: AtomicU64,
    pub(super) state: Mutex<State>,
    pub(super) sink: ProgressFn,
}

impl Tracker {
    pub fn new(playlist: PlaylistId, sink: ProgressFn) -> Arc<Self> {
        Arc::new(Self {
            playlist,
            start: Instant::now(),
            bytes: AtomicU64::new(0),
            total_bytes: AtomicU64::new(0),
            parsed: AtomicU64::new(0),
            malformed: AtomicU64::new(0),
            first_record: AtomicU64::new(0),
            first_commit: AtomicU64::new(0),
            state: Mutex::new(State {
                phase: ImportPhase::Connecting,
                strategy: None,
                progressive: false,
                summary: ImportSummary::default(),
                sections: Vec::new(),
                samples: Vec::new(),
                warnings: Vec::new(),
                message: None,
                last_emit: Instant::now(),
                previous_fingerprints: HashMap::new(),
                fingerprints: HashMap::new(),
                salt: String::new(),
                unchanged: HashSet::new(),
            }),
            sink,
        })
    }

    pub(super) fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// True (and `part` marked unchanged) when a refresh read exactly the body
    /// the last import read. The fingerprint is recorded by [`Self::read`] once
    /// the body has been parsed, or here when it is unchanged.
    pub(super) fn unchanged(&self, part: &str, fingerprint: &str) -> bool {
        let mut s = self.lock();
        let salted = format!("{}{fingerprint}", s.salt);
        if s.progressive || s.previous_fingerprints.get(part) != Some(&salted) {
            return false;
        }
        s.fingerprints.insert(part.to_owned(), salted);
        s.unchanged.insert(part.to_owned());
        true
    }

    /// Records the fingerprint of a body that was read in full.
    pub(super) fn read(&self, part: &str, fingerprint: String) {
        let mut s = self.lock();
        let salted = format!("{}{fingerprint}", s.salt);
        s.fingerprints.insert(part.to_owned(), salted);
    }

    pub(super) fn is_unchanged(&self, part: &str) -> bool {
        self.lock().unchanged.contains(part)
    }

    pub(super) fn refreshing(&self) -> bool {
        !self.lock().progressive
    }

    pub(super) fn mark(&self, cell: &AtomicU64) {
        let us = self.start.elapsed().as_micros() as u64 + 1;
        let _ = cell.compare_exchange(0, us, Ordering::Relaxed, Ordering::Relaxed);
    }

    pub(super) fn ms(cell: &AtomicU64) -> Option<u64> {
        match cell.load(Ordering::Relaxed) {
            0 => None,
            us => Some((us - 1) / 1000),
        }
    }

    pub fn snapshot(&self) -> ImportProgress {
        let s = self.lock();
        let elapsed = self.start.elapsed();
        let secs = elapsed.as_secs_f64().max(1e-3);
        let bytes = self.bytes.load(Ordering::Relaxed);
        let written = written(&s.summary);
        ImportProgress {
            playlist_id: self.playlist.clone(),
            phase: s.phase,
            strategy: s.strategy.clone(),
            progressive: s.progressive,
            bytes,
            total_bytes: Some(self.total_bytes.load(Ordering::Relaxed)).filter(|t| *t > 0),
            parsed: self.parsed.load(Ordering::Relaxed),
            summary: ImportSummary { malformed: self.malformed.load(Ordering::Relaxed) as u32, ..s.summary.clone() },
            elapsed_ms: elapsed.as_millis() as u64,
            bytes_per_sec: bytes as f64 / secs,
            records_per_sec: written as f64 / secs,
            sections: s.sections.clone(),
            message: s.message.clone(),
        }
    }

    pub fn emit(&self) {
        self.lock().last_emit = Instant::now();
        (self.sink)(self.snapshot());
    }

    /// Emits if the last event is older than the throttle interval.
    pub fn tick(&self) {
        let due = {
            let mut s = self.lock();
            if s.last_emit.elapsed() >= EMIT_EVERY {
                s.last_emit = Instant::now();
                true
            } else {
                false
            }
        };
        if due {
            (self.sink)(self.snapshot());
        }
    }

    pub fn phase(&self, phase: ImportPhase) {
        {
            let mut s = self.lock();
            if s.phase == phase {
                return;
            }
            s.phase = phase;
        }
        self.emit();
    }

    /// Moves forward through Downloading → Parsing → Importing only.
    pub(super) fn advance_to(&self, phase: ImportPhase) {
        let rank = |p: ImportPhase| match p {
            ImportPhase::Queued | ImportPhase::Connecting | ImportPhase::Authenticating => 0,
            ImportPhase::Downloading => 1,
            ImportPhase::Parsing => 2,
            ImportPhase::Importing => 3,
            _ => 9,
        };
        let current = self.lock().phase;
        if rank(phase) > rank(current) && rank(current) <= 3 {
            self.phase(phase);
        }
    }

    pub(super) fn add_bytes(&self, n: u64) {
        self.bytes.fetch_add(n, Ordering::Relaxed);
        self.tick();
    }

    pub(super) fn parsed_one(&self) {
        if self.parsed.fetch_add(1, Ordering::Relaxed) == 0 {
            self.mark(&self.first_record);
            self.advance_to(ImportPhase::Parsing);
        }
    }

    pub(super) fn malformed(&self, line: u64, reason: &str, snippet: String) {
        self.malformed.fetch_add(1, Ordering::Relaxed);
        let mut s = self.lock();
        if s.samples.len() < MAX_SAMPLES {
            s.samples.push(MalformedSample { line, reason: reason.to_owned(), snippet });
        }
    }

    pub(super) fn committed(&self, summary: &ImportSummary) {
        self.mark(&self.first_commit);
        let first = {
            let mut s = self.lock();
            s.summary = summary.clone();
            s.phase != ImportPhase::Importing
        };
        if first {
            self.advance_to(ImportPhase::Importing);
        }
        self.tick();
    }

    pub(super) fn warn(&self, w: String) {
        self.lock().warnings.push(crate::logging::redact(&w));
    }

    pub(super) fn section(&self, name: &str, state: &str, items: u64, error: Option<String>) {
        if matches!(state, "ready" | "failed") {
            // Downloaded and parsed (not yet necessarily written): with the totals logged at the
            // end, this separates network time from writing time.
            tracing::info!(section = name, state, items, ms = self.start.elapsed().as_millis() as u64, "import section received");
        }
        {
            let mut s = self.lock();
            let entry = SectionState { name: name.to_owned(), state: state.to_owned(), items, error };
            match s.sections.iter_mut().find(|x| x.name == name) {
                Some(x) => *x = entry,
                None => s.sections.push(entry),
            }
        }
        self.emit();
    }

    pub(super) fn report(&self, summary: ImportSummary, strategy: &str) -> ImportReport {
        let s = self.lock();
        let elapsed = self.start.elapsed();
        ImportReport {
            records_per_sec: written(&summary) as f64 / elapsed.as_secs_f64().max(1e-3),
            summary: ImportSummary { malformed: self.malformed.load(Ordering::Relaxed) as u32, ..summary },
            strategy: strategy.to_owned(),
            warnings: s.warnings.clone(),
            malformed_samples: s.samples.clone(),
            bytes: self.bytes.load(Ordering::Relaxed),
            elapsed_ms: elapsed.as_millis() as u64,
            first_record_ms: Self::ms(&self.first_record),
            first_commit_ms: Self::ms(&self.first_commit),
        }
    }
}

pub(super) fn written(s: &ImportSummary) -> u64 {
    u64::from(s.channels) + u64::from(s.movies) + u64::from(s.series) + u64::from(s.episodes)
}
