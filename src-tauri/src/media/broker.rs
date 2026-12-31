//! Per-source connection accounting.
//!
//! IPTV accounts allow a fixed number of streams at once. Every stream TUNR
//! opens (the main player, multi-view tiles, recordings, downloads) holds a
//! lease on its source while it runs. When a source is full, watching wins:
//! downloads give their connection back to playback and recordings, and pick
//! up again later. Recordings and playback are never taken over.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::Serialize;
use tokio_util::sync::CancellationToken;
use ts_rs::TS;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, TS)]
#[serde(rename_all = "lowercase")]
#[ts(export, rename = "ConnectionUse")]
pub enum Use {
    Playback,
    Tile,
    Recording,
    Download,
}

impl Use {
    /// Uses that may take a download's connection.
    fn outranks_downloads(self) -> bool {
        !matches!(self, Use::Download)
    }
}

struct Entry {
    id: u64,
    provider: String,
    kind: Use,
    /// Set when the broker takes the connection back; the holder stops.
    preempt: Option<(CancellationToken, Arc<AtomicBool>)>,
}

#[derive(Default)]
struct Inner {
    next: u64,
    leases: Vec<Entry>,
}

#[derive(Default)]
pub struct Broker {
    inner: Mutex<Inner>,
}

/// Why a connection could not be granted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Busy {
    pub limit: u32,
    pub in_use: HashMap<Use, u32>,
}

impl Busy {
    pub fn message(&self) -> String {
        let mut parts: Vec<String> = Vec::new();
        for (kind, label) in [(Use::Playback, "playback"), (Use::Tile, "multi-view"), (Use::Recording, "recording"), (Use::Download, "download")] {
            if let Some(n) = self.in_use.get(&kind).filter(|n| **n > 0) {
                parts.push(format!("{n} {label}"));
            }
        }
        let s = if self.limit == 1 { "" } else { "s" };
        format!("This source allows {} connection{s} at once, all in use ({})", self.limit, parts.join(", "))
    }
}

/// A held connection; released when dropped.
pub struct Lease {
    id: u64,
    broker: Arc<Broker>,
    preempted: Arc<AtomicBool>,
    pub provider: String,
}

impl Lease {
    /// The broker took the connection back for playback or a recording.
    pub fn was_preempted(&self) -> bool {
        self.preempted.load(Ordering::SeqCst)
    }
}

impl std::fmt::Debug for Lease {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Lease").field("id", &self.id).field("provider", &self.provider).finish()
    }
}

impl Drop for Lease {
    fn drop(&mut self) {
        self.broker.lock().leases.retain(|e| e.id != self.id);
    }
}

/// A source's connections in use, by kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, TS)]
#[serde(rename_all = "camelCase")]
#[ts(export)]
pub struct ConnectionUsage {
    pub provider_id: String,
    pub kind: Use,
    pub count: u32,
}

impl Broker {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Takes a connection on `provider`. `limit` is the source's limit (None:
    /// unknown, not enforced). Playback, tiles and recordings stop downloads
    /// on a full source to make room; a download passes `preempt` so it can be
    /// stopped that way.
    pub fn acquire(
        self: &Arc<Self>,
        provider: &str,
        kind: Use,
        limit: Option<u32>,
        preempt: Option<CancellationToken>,
    ) -> Result<Lease, Busy> {
        let mut inner = self.lock();
        let count = |inner: &Inner| inner.leases.iter().filter(|e| e.provider == provider).count() as u32;
        if let Some(limit) = limit {
            if count(&inner) >= limit && kind.outranks_downloads() {
                // Newest downloads first: the oldest is likely nearer the end.
                let mut victims: Vec<usize> =
                    inner.leases.iter().enumerate().filter(|(_, e)| e.provider == provider && e.kind == Use::Download).map(|(i, _)| i).collect();
                while count(&inner) >= limit {
                    let Some(i) = victims.pop() else { break };
                    let e = inner.leases.remove(i);
                    if let Some((token, flag)) = e.preempt {
                        flag.store(true, Ordering::SeqCst);
                        token.cancel();
                    }
                }
            }
            if count(&inner) >= limit {
                let mut in_use = HashMap::new();
                for e in inner.leases.iter().filter(|e| e.provider == provider) {
                    *in_use.entry(e.kind).or_insert(0) += 1;
                }
                return Err(Busy { limit, in_use });
            }
        }
        inner.next += 1;
        let id = inner.next;
        let flag = Arc::new(AtomicBool::new(false));
        inner.leases.push(Entry { id, provider: provider.to_owned(), kind, preempt: preempt.map(|t| (t, Arc::clone(&flag))) });
        Ok(Lease { id, broker: Arc::clone(self), preempted: flag, provider: provider.to_owned() })
    }

    /// Whether a connection of this kind would be granted now (without taking one).
    pub fn would_grant(&self, provider: &str, kind: Use, limit: Option<u32>) -> bool {
        let Some(limit) = limit else { return true };
        let inner = self.lock();
        let held: Vec<&Entry> = inner.leases.iter().filter(|e| e.provider == provider).collect();
        let movable = if kind.outranks_downloads() { held.iter().filter(|e| e.kind == Use::Download).count() } else { 0 };
        (held.len() - movable) < limit as usize
    }

    /// Something is being watched (main player or a multi-view tile).
    pub fn watching(&self) -> bool {
        self.lock().leases.iter().any(|e| matches!(e.kind, Use::Playback | Use::Tile))
    }

    pub fn usage(&self) -> Vec<ConnectionUsage> {
        let inner = self.lock();
        let mut out: Vec<ConnectionUsage> = Vec::new();
        for e in &inner.leases {
            match out.iter_mut().find(|u| u.provider_id == e.provider && u.kind == e.kind) {
                Some(u) => u.count += 1,
                None => out.push(ConnectionUsage { provider_id: e.provider.clone(), kind: e.kind, count: 1 }),
            }
        }
        out
    }
}
