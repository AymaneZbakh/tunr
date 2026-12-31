//! The single SQLite writer: batches in, committed rows out.

use super::*;

/// The import's database connection: its own on disk, the shared one in memory.
pub enum WriteConn {
    Own(Connection),
    Shared(Database),
}

impl WriteConn {
    pub fn open(db: &Database) -> AppResult<Self> {
        Ok(match db.import_connection()? {
            Some(c) => Self::Own(c),
            None => Self::Shared(db.clone()),
        })
    }

    pub fn with<T>(&mut self, f: impl FnOnce(&mut Connection) -> AppResult<T>) -> AppResult<T> {
        match self {
            Self::Own(c) => f(c),
            Self::Shared(db) => db.with_conn(f),
        }
    }
}

pub(super) type WriterResult = (WriteConn, ImportSession, AppResult<()>);

pub(super) fn writer_loop(
    mut conn: WriteConn,
    mut session: ImportSession,
    rx: smpsc::Receiver<CatalogBatch>,
    tracker: Arc<Tracker>,
    cancel: CancellationToken,
) -> WriterResult {
    // Batches follow one another without a gap: now and then the rest of the
    // app (progress, recordings, favourites) gets to write too.
    let mut turns = write::Turns::every(std::time::Duration::from_secs(2));
    for batch in rx {
        if cancel.is_cancelled() {
            return (conn, session, Err(AppError::Cancelled));
        }
        if let Err(e) = conn.with(|c| session.write(c, &batch, Some(&cancel))) {
            return (conn, session, Err(e));
        }
        tracker.committed(&session.summary);
        turns.give_way();
    }
    (conn, session, Ok(()))
}

pub(super) fn writer_stopped() -> AppError {
    AppError::Internal(WRITER_STOPPED.into())
}

pub(super) fn is_writer_stopped(e: &AppError) -> bool {
    matches!(e, AppError::Internal(m) if m == WRITER_STOPPED)
}

/// Accumulates mapped rows and sends full batches to the writer.
pub(super) struct Batcher {
    pub(super) batch: CatalogBatch,
    /// For the per-row values computed here, off the writer thread.
    pub(super) playlist: PlaylistId,
    pub(super) rows: usize,
    pub(super) sent: bool,
    pub(super) opts: ImportOptions,
    pub(super) tx: smpsc::SyncSender<CatalogBatch>,
}

impl Batcher {
    pub(super) fn new(tx: smpsc::SyncSender<CatalogBatch>, opts: ImportOptions, playlist: PlaylistId) -> Self {
        Self { batch: CatalogBatch::default(), playlist, rows: 0, sent: false, opts, tx }
    }

    pub(super) fn added(&mut self) -> AppResult<()> {
        self.rows += 1;
        let limit = if self.sent { self.opts.batch_rows } else { self.opts.first_batch_rows.min(self.opts.batch_rows) };
        if self.rows >= limit.max(1) {
            self.flush()?;
        }
        Ok(())
    }

    pub(super) fn flush(&mut self) -> AppResult<()> {
        if self.rows == 0 && self.batch.categories.is_empty() {
            return Ok(());
        }
        self.rows = 0;
        self.sent = true;
        write::prepare(&mut self.batch, self.playlist.as_str());
        self.tx.send(std::mem::take(&mut self.batch)).map_err(|_| writer_stopped())
    }
}

impl Drop for Batcher {
    fn drop(&mut self) {
        let _ = self.flush();
    }
}
