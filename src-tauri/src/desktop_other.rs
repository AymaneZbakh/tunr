//! `desktop` where the system itself keeps one copy of an app running.

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};

/// The library is always ours: the system runs one copy of the app.
pub fn claim(_data_dir: &Path, _show: impl Fn() + Send + 'static) -> bool {
    true
}

pub fn release() {}

/// Remembers what was asked. Nothing is recorded or downloaded there yet.
#[derive(Default)]
pub struct KeepAwake(AtomicBool);

impl KeepAwake {
    pub fn set(&self, on: bool) {
        self.0.store(on, Ordering::SeqCst);
    }

    pub fn is_on(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }
}
