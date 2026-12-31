//! Bounded byte pipe between an async downloader and a blocking parser.
//!
//! The downloader pushes chunks into a channel of fixed capacity; when the
//! parser (or the database behind it) falls behind, `send` waits, which in
//! turn stops reading from the socket. Memory in flight is therefore at most
//! `capacity` chunks, whatever the size of the source.

use std::io::{self, Read};

use bytes::Bytes;
use tokio::sync::mpsc;

/// Chunks buffered between download and parse.
pub const PIPE_CHUNKS: usize = 32;

pub fn channel(capacity: usize) -> (mpsc::Sender<Bytes>, ChunkReader) {
    let (tx, rx) = mpsc::channel(capacity);
    (tx, ChunkReader { rx, current: Bytes::new() })
}

/// `std::io::Read` over received chunks. Must be used from a blocking thread.
pub struct ChunkReader {
    rx: mpsc::Receiver<Bytes>,
    current: Bytes,
}

impl ChunkReader {
    /// Next whole chunk (for parsers that take chunks directly).
    pub fn next_chunk(&mut self) -> Option<Bytes> {
        if !self.current.is_empty() {
            return Some(std::mem::take(&mut self.current));
        }
        self.rx.blocking_recv()
    }
}

impl Read for ChunkReader {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        while self.current.is_empty() {
            match self.rx.blocking_recv() {
                Some(c) => self.current = c,
                None => return Ok(0), // sender finished (or failed: it reports that itself)
            }
        }
        let n = buf.len().min(self.current.len());
        buf[..n].copy_from_slice(&self.current[..n]);
        let _ = self.current.split_to(n);
        Ok(n)
    }
}

use tokio_util::sync::CancellationToken;

use crate::error::{AppError, AppResult};
use crate::net::HttpFailure;

/* --------------------------------------------------------- fingerprints */

/// Fingerprint of a downloaded body (FNV-1a, 128 bit), to recognise a source
/// that has not changed since its last import. Not a security hash: a
/// collision would only make a refresh keep the catalog it already has.
#[derive(Clone, Copy)]
pub struct Fingerprint(u128);

impl Default for Fingerprint {
    fn default() -> Self {
        Self(0x6c62_272e_07bb_0142_62b8_2175_6295_c58d)
    }
}

impl Fingerprint {
    pub fn update(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = (self.0 ^ u128::from(b)).wrapping_mul(0x0000_0000_0100_0000_0000_0000_0000_013b);
        }
    }

    pub fn hex(self) -> String {
        format!("{:032x}", self.0)
    }
}

/// A body downloaded to a temporary file, removed when this is dropped.
pub struct Spooled {
    pub path: std::path::PathBuf,
    pub fingerprint: String,
}

impl Drop for Spooled {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// Downloads a response to a temporary file, fingerprinting it on the way.
/// A refresh does this before parsing, so an unchanged source costs one
/// download and no database writes, and a slow import never holds the
/// provider's connection open.
pub async fn spool_response(
    mut resp: reqwest::Response,
    limit: usize,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> AppResult<Spooled> {
    use tokio::io::AsyncWriteExt;
    if resp.content_length().is_some_and(|n| n as usize > limit) {
        return Err(HttpFailure::TooLarge.into_error(None));
    }
    let path = std::env::temp_dir().join(format!("tunr-import-{}.part", uuid::Uuid::new_v4().simple()));
    let mut spooled = Spooled { path, fingerprint: String::new() };
    let mut file = tokio::io::BufWriter::with_capacity(1 << 20, tokio::fs::File::create(&spooled.path).await?);
    let mut fp = Fingerprint::default();
    let mut total = 0u64;
    loop {
        let chunk = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            c = resp.chunk() => c.map_err(|e| HttpFailure::from_error(&e).into_error(None))?,
        };
        let Some(chunk) = chunk else { break };
        total += chunk.len() as u64;
        if total as usize > limit {
            return Err(HttpFailure::TooLarge.into_error(None));
        }
        fp.update(&chunk);
        file.write_all(&chunk).await?;
        progress(total);
    }
    file.flush().await?;
    spooled.fingerprint = fp.hex();
    Ok(spooled)
}

/// Fingerprint of a local file.
pub async fn fingerprint_file(path: &std::path::Path, cancel: &CancellationToken) -> AppResult<String> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| AppError::InvalidInput(format!("could not open the playlist file: {e}")))?;
    let mut fp = Fingerprint::default();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        let n = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            r = file.read(&mut buf) => r?,
        };
        if n == 0 {
            return Ok(fp.hex());
        }
        fp.update(&buf[..n]);
    }
}

/* ---------------------------------------------------------------- pumps */

/// Copies a response body into the pipe, waiting whenever the pipe is full.
/// Returns the byte count; stops quietly if the reader hung up (its own
/// error is the one worth reporting).
pub async fn pump_response(
    resp: reqwest::Response,
    tx: mpsc::Sender<Bytes>,
    limit: usize,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> AppResult<u64> {
    pump_response_hashed(resp, tx, limit, cancel, progress, None).await
}

/// [`pump_response`], fingerprinting the body into `fp`.
pub async fn pump_response_hashed(
    mut resp: reqwest::Response,
    tx: mpsc::Sender<Bytes>,
    limit: usize,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64) + Send + Sync),
    mut fp: Option<&mut Fingerprint>,
) -> AppResult<u64> {
    if resp.content_length().is_some_and(|n| n as usize > limit) {
        return Err(HttpFailure::TooLarge.into_error(None));
    }
    let mut total = 0u64;
    loop {
        let chunk = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            c = resp.chunk() => c.map_err(|e| HttpFailure::from_error(&e).into_error(None))?,
        };
        let Some(chunk) = chunk else { return Ok(total) };
        total += chunk.len() as u64;
        if total as usize > limit {
            return Err(HttpFailure::TooLarge.into_error(None));
        }
        progress(total);
        if let Some(fp) = fp.as_deref_mut() {
            fp.update(&chunk);
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            r = tx.send(chunk) => if r.is_err() { return Ok(total) },
        }
    }
}

/// Copies a local file into the pipe in 256 KiB chunks.
pub async fn pump_file(
    path: &std::path::Path,
    tx: mpsc::Sender<Bytes>,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64) + Send + Sync),
) -> AppResult<u64> {
    pump_file_hashed(path, tx, cancel, progress, None).await
}

/// [`pump_file`], fingerprinting the file into `fp`.
pub async fn pump_file_hashed(
    path: &std::path::Path,
    tx: mpsc::Sender<Bytes>,
    cancel: &CancellationToken,
    progress: &(dyn Fn(u64) + Send + Sync),
    mut fp: Option<&mut Fingerprint>,
) -> AppResult<u64> {
    use tokio::io::AsyncReadExt;
    let mut file = tokio::fs::File::open(path)
        .await
        .map_err(|e| AppError::InvalidInput(format!("could not open the playlist file: {e}")))?;
    let mut total = 0u64;
    loop {
        let mut buf = bytes::BytesMut::with_capacity(256 * 1024);
        let n = tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            r = file.read_buf(&mut buf) => r?,
        };
        if n == 0 {
            return Ok(total);
        }
        total += n as u64;
        progress(total);
        if let Some(fp) = fp.as_deref_mut() {
            fp.update(&buf);
        }
        tokio::select! {
            biased;
            () = cancel.cancelled() => return Err(AppError::Cancelled),
            r = tx.send(buf.freeze()) => if r.is_err() { return Ok(total) },
        }
    }
}
