//! Progress reporting for a running import — Rust port of
//! `apps/backend/src/import/import.progress.ts`.
//!
//! The pipeline (parser → persist) reports coarse progress; this merges it onto the
//! `import` row so the UI can poll it. Writes are throttled (300 ms minimum gap)
//! except on a phase change; warnings are always flushed immediately. The reporter
//! **owns the connection** it reports through, so the parse and persist phases share
//! one writer for the whole run (the worker thread's only connection).

use std::time::Instant;

use diesel::sqlite::SqliteConnection;

use crate::db::{self, DbError};

/// Minimum gap between progress DB writes. Loops call [`ProgressReporter::report`] once
/// per item; this caps the write rate while still updating often enough for a poll
/// (~0.5 s) to catch movement.
const MIN_WRITE_INTERVAL_MS: u128 = 300;

/// Merges progress updates onto one `import` row until it finishes or fails.
pub struct ProgressReporter {
    conn: SqliteConnection,
    import_id: i64,
    // Accumulated progress state (the backend's `Partial<ImportProgress>` patch bag).
    phase: Option<String>,
    message: Option<String>,
    processed: Option<i64>,
    total: Option<i64>,
    warnings: Vec<String>,
    last_write: Option<Instant>,
    current_phase: Option<String>,
}

impl ProgressReporter {
    /// A reporter for `import_id`, taking ownership of an open connection.
    pub fn new(conn: SqliteConnection, import_id: i64) -> Self {
        Self {
            conn,
            import_id,
            phase: None,
            message: None,
            processed: None,
            total: None,
            warnings: Vec::new(),
            last_write: None,
            current_phase: None,
        }
    }

    /// The underlying connection — the persist layer runs its queries through it.
    pub fn conn(&mut self) -> &mut SqliteConnection {
        &mut self.conn
    }

    pub fn import_id(&self) -> i64 {
        self.import_id
    }

    /// Merge progress fields onto the Import row. Throttled, except on a phase change.
    pub fn report(
        &mut self,
        phase: &str,
        message: &str,
        processed: i64,
        total: i64,
    ) -> Result<(), DbError> {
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
            self.flush()
        } else {
            Ok(())
        }
    }

    /// Append a non-fatal warning to the row's warnings array (always flushed).
    pub fn warn(&mut self, message: &str) -> Result<(), DbError> {
        self.warnings.push(message.to_owned());
        self.flush()
    }

    /// Mark the import complete (progress fields cleared, `finished_at` stamped).
    pub fn finish(&mut self) -> Result<(), DbError> {
        db::imports::finish(&mut self.conn, self.import_id)
    }

    /// Mark the import failed with `error_message`.
    pub fn fail(&mut self, error_message: &str) -> Result<(), DbError> {
        db::imports::fail(&mut self.conn, self.import_id, error_message)
    }

    /// Write the accumulated state + warnings onto the row (all fields, `None` clears —
    /// mirroring the backend's `state.phase ?? null` flush).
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
        )
    }
}
