//! Progress reporting for a running import — Rust port of
//! `apps/backend/src/import/import.progress.ts`.
//!
//! The pipeline (parser → persist) reports coarse progress; this merges it onto the
//! `import` row **and** pushes the same snapshot to the UI as a live
//! [`ImportProgressEvent`](crate::state::ImportProgressEvent). The db write keeps the
//! row durable (a restart, a history refetch, a stopped row all read it back); the
//! event is what actually drives the re-render, so the table updates the moment a
//! checkpoint lands instead of waiting on a poll. Writes (and with them, events) are
//! throttled to a 300 ms minimum gap except on a phase change; warnings always flush
//! immediately. The reporter **owns the connection** it reports through, so the parse
//! and persist phases share one writer for the whole run (the worker thread's only
//! connection).
//!
//! Cancellation is cooperative: the reporter carries the run's cancel token (set
//! when the user presses Stop), and every checkpoint — each [`report`](Self::report)
//! / [`warn`](Self::warn) call — checks it and unwinds with
//! [`ImportError::Cancelled`](crate::import::ImportError::Cancelled) instead of
//! writing more. That's what makes "stop sending events" fall out for free: once the
//! token is set, the run unwinds at its next checkpoint and the sink is never touched
//! again (a quitting process takes the sink with it).

use std::sync::Arc;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;

use diesel::sqlite::SqliteConnection;
use rune::Waker;

use crate::db::{self, DbError};
use crate::import::ImportError;

/// Minimum gap between progress writes (db + event). Loops call
/// [`ProgressReporter::report`] once per item; this caps the rate while still
/// updating often enough for the UI to catch movement.
const MIN_WRITE_INTERVAL_MS: u128 = 300;

/// One live progress snapshot a running import pushes to the UI. The row it
/// belongs to re-renders from this; it mirrors exactly what [`flush`] writes to the
/// `import` row, so the table and the db never disagree about where a run is.
#[derive(Debug, Clone)]
pub struct ImportProgressEvent {
    pub import_id: i64,
    pub message: Option<String>,
    pub processed: Option<i64>,
    pub total: Option<i64>,
    /// JSON-encoded `string[]`, the same shape the `import.warnings` column stores.
    pub warnings: Option<String>,
}

/// The push side of a running import: the reporter appends each
/// [`ImportProgressEvent`] to the shared queue and wakes the app so
/// [`poll`](crate::state::poll) drains it. [`State`](crate::state::State) owns the
/// queue; the sink is a cheap, `Send` handle that rides into the pipeline worker
/// (it holds an `Arc` of the queue plus the app [`Waker`]). Stopping or quitting a
/// run simply stops pushing — nothing here needs to be torn down.
#[derive(Clone)]
pub struct ProgressSink {
    queue: Arc<Mutex<Vec<ImportProgressEvent>>>,
    waker: Option<Waker>,
}

impl ProgressSink {
    pub fn new(queue: Arc<Mutex<Vec<ImportProgressEvent>>>, waker: Option<Waker>) -> Self {
        Self { queue, waker }
    }

    /// Queue one progress snapshot and wake the UI. A locked-away queue (a poisoned
    /// mutex) or a dead waker never fails the run: progress is best-effort, the db
    /// write in [`flush`] is the durable copy.
    fn push(&self, event: ImportProgressEvent) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(event);
        }
        // Mirror how `Latest` fires its waker: a panic here (the app is tearing
        // down) must not unwind through the pipeline and fail the import.
        if let Some(waker) = &self.waker {
            let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| waker()));
        }
    }
}

/// Merges progress updates onto one `import` row until it finishes or fails.
pub struct ProgressReporter {
    conn: SqliteConnection,
    import_id: i64,
    /// The run's cancel token — set when the user presses Stop. Checked at every
    /// checkpoint (see the module docs); the UI thread never touches the db while
    /// the pipeline holds the writer, so this flag is the only stop signal the
    /// pipeline gets.
    cancel: Arc<AtomicBool>,
    // Accumulated progress state (the backend's `Partial<ImportProgress>` patch bag).
    phase: Option<String>,
    message: Option<String>,
    processed: Option<i64>,
    total: Option<i64>,
    warnings: Vec<String>,
    last_write: Option<Instant>,
    current_phase: Option<String>,
    /// Where live progress snapshots are pushed (set once the run is launched from
    /// the UI). `None` for tests and any caller that only wants the durable db copy.
    sink: Option<ProgressSink>,
}

impl ProgressReporter {
    /// A reporter for `import_id`, taking ownership of an open connection and the
    /// run's cancel token (shared with the UI's Stop action).
    pub fn new(conn: SqliteConnection, import_id: i64, cancel: Arc<AtomicBool>) -> Self {
        Self {
            conn,
            import_id,
            cancel,
            phase: None,
            message: None,
            processed: None,
            total: None,
            warnings: Vec::new(),
            last_write: None,
            current_phase: None,
            sink: None,
        }
    }

    /// Attach the live-push sink. Each [`flush`](Self::flush) pushes the same
    /// snapshot it writes to the row, so the UI re-renders the moment a checkpoint
    /// lands.
    pub fn with_sink(mut self, sink: ProgressSink) -> Self {
        self.sink = Some(sink);
        self
    }

    /// The underlying connection — the persist layer runs its queries through it.
    pub fn conn(&mut self) -> &mut SqliteConnection {
        &mut self.conn
    }

    pub fn import_id(&self) -> i64 {
        self.import_id
    }

    /// Whether the user stopped this run (the Stop action set the token).
    pub fn is_cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    /// Merge progress fields onto the Import row. Throttled, except on a phase change.
    /// Unwinds with [`ImportError::Cancelled`] once the user stopped the run.
    pub fn report(
        &mut self,
        phase: &str,
        message: &str,
        processed: i64,
        total: i64,
    ) -> Result<(), ImportError> {
        if self.is_cancelled() {
            return Err(ImportError::Cancelled);
        }
        let phase_changed = self.current_phase.as_deref() != Some(phase);
        if phase_changed {
            self.current_phase = Some(phase.to_owned());
        }
        self.phase = Some(phase.to_owned());
        self.message = Some(message.to_owned());
        self.processed = Some(processed);
        self.total = Some(total);

        let due = match self.last_write {
            None => true,
            Some(last) => last.elapsed().as_millis() >= MIN_WRITE_INTERVAL_MS,
        };
        if phase_changed || due {
            self.flush().map_err(ImportError::Db)
        } else {
            Ok(())
        }
    }

    /// Append a non-fatal warning to the row's warnings array (always flushed).
    /// Unwinds with [`ImportError::Cancelled`] once the user stopped the run.
    pub fn warn(&mut self, message: &str) -> Result<(), ImportError> {
        if self.is_cancelled() {
            return Err(ImportError::Cancelled);
        }
        self.warnings.push(message.to_owned());
        self.flush().map_err(ImportError::Db)
    }

    /// Mark the import complete (progress fields cleared, `finished_at` stamped).
    /// A stop that lands after the last checkpoint still wins: the row is already
    /// `stopped`, so this becomes a no-op instead of resurrecting it as `complete`.
    pub fn finish(&mut self) -> Result<(), ImportError> {
        if self.is_cancelled() {
            return Ok(());
        }
        db::imports::finish(&mut self.conn, self.import_id).map_err(ImportError::Db)
    }

    /// Mark the import failed with `error_message`. Only applies while the row is
    /// `running` — a stop that landed first keeps the row `stopped`.
    pub fn fail(&mut self, error_message: &str) -> Result<(), ImportError> {
        db::imports::fail(&mut self.conn, self.import_id, error_message).map_err(ImportError::Db)
    }

    /// Write the accumulated state + warnings onto the row (all fields, `None` clears —
    /// mirroring the backend's `state.phase ?? null` flush). Pushes the same snapshot
    /// to the live sink so the UI re-renders without waiting on a poll.
    fn flush(&mut self) -> Result<(), DbError> {
        self.last_write = Some(Instant::now());
        let warnings = if self.warnings.is_empty() {
            None
        } else {
            Some(serde_json::to_string(&self.warnings).map_err(|err| {
                DbError(format!("cannot encode import warnings: {err}"))
            })?)
        };
        db::imports::update_progress(
            &mut self.conn,
            self.import_id,
            self.phase.as_deref(),
            self.message.as_deref(),
            self.processed,
            self.total,
            warnings.as_deref(),
        )?;
        if let Some(sink) = &self.sink {
            sink.push(ImportProgressEvent {
                import_id: self.import_id,
                message: self.message.clone(),
                processed: self.processed,
                total: self.total,
                warnings,
            });
        }
        Ok(())
    }
}
