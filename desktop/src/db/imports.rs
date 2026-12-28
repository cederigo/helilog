//! Import domain — the `import` table: row lifecycle (create → progress →
//! finish/fail, or `cancel` when the user stops a run), the history list with
//! per-import entity counts, and the startup stale-running sweep.
//!
//! Port of the `Import` model handling in `apps/backend/src/import/import.service.ts`.
//! The parse→persist pipeline itself lives in [`crate::import`]; this module is the
//! drop-in boundary for the import table only. Writes go through plain Diesel queries
//! (the desktop is the first writer in this codebase). Deleting or re-importing an
//! import removes its flights (→ telemetry points) and any models/batteries that
//! belong exclusively to it, while preserving shared models/batteries still
//! referenced by other imports, manual flights, or maintenance records.
//!
//! Datetimes are stored as UTC `NaiveDateTime` (the convention of the whole db layer;
//! see [`crate::format::timestamp`] for the local-time rendering).

use std::collections::HashMap;

use chrono::{NaiveDateTime, Utc};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::{flight, flight_source, flight_telemetry_point, import};
use super::DbError;
use crate::import::fingerprint::{EDGETX_FILE_PREFIX, EDGETX_SHA256_PREFIX};

/// Lifecycle state of an import, mirroring the backend's `ImportStatus`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportStatus {
    /// Pipeline still running; the row streams its progress via pushed events.
    Running,
    /// Parse + persist finished; counts are final.
    Complete,
    /// The pipeline failed; [`ImportRecord::error_message`] explains.
    Error,
    /// A clean, restartable stop — written by [`cancel`] when the user presses Stop,
    /// and by [`mark_stale_running_stopped`] for rows orphaned by a process exit (an
    /// interrupted run isn't a failure, so it shouldn't wear an "Error" badge). The
    /// pipeline unwinds at its next checkpoint. Desktop-only (the web has no stop).
    Stopped,
}

impl ImportStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Running => "running",
            Self::Complete => "complete",
            Self::Error => "error",
            Self::Stopped => "stopped",
        }
    }

    fn from_db(value: &str) -> Result<Self, DbError> {
        match value {
            "running" => Ok(Self::Running),
            "complete" => Ok(Self::Complete),
            "error" => Ok(Self::Error),
            "stopped" => Ok(Self::Stopped),
            other => Err(DbError(format!("unknown import status: {other}"))),
        }
    }
}

/// How many entities an import created — the backend's `_count: { models, flights, batteries }`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImportCounts {
    pub models: i64,
    pub flights: i64,
    pub batteries: i64,
}

/// One `import` row plus its entity counts, mirroring the backend's
/// `importService.getById`/`list` results. Columns the desktop UI does not
/// render yet (`description`, `updated_at`, `finished_at`) are kept for parity.
#[derive(Debug, Clone)]
pub struct ImportRecord {
    pub id: i64,
    /// Parser key: `"edgetx"` or `"vbar-cloud"`.
    pub format: String,
    #[allow(dead_code)]
    pub description: Option<String>,
    /// Directory holding the import's raw files (`""` until the creator saved them).
    pub raw_data_path: String,
    pub created_at: NaiveDateTime,
    #[allow(dead_code)]
    pub updated_at: NaiveDateTime,
    pub status: ImportStatus,
    /// Coarse pipeline phase (`"parse"`, `"persist"`, `"login"`, …), `None` when
    /// idle/finished. Kept for parity with the backend's row; the desktop table
    /// renders the human-readable `message` instead.
    #[allow(dead_code)]
    pub phase: Option<String>,
    /// Human-readable progress line (`"Reading <file>"`, `"Saving flight 3 of 12…"`).
    pub message: Option<String>,
    pub processed: Option<i64>,
    pub total: Option<i64>,
    pub error_message: Option<String>,
    /// JSON-encoded `string[]` (see [`crate::import::types::parse_warnings`]).
    pub warnings: Option<String>,
    #[allow(dead_code)]
    pub finished_at: Option<NaiveDateTime>,
    pub counts: ImportCounts,
}

/// Raw row shape for the shared SELECT (import columns + the three count subqueries).
#[derive(QueryableByName)]
struct ImportRow {
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    id: i64,
    #[diesel(sql_type = diesel::sql_types::Text)]
    format: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    description: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Text)]
    raw_data_path: String,
    #[diesel(sql_type = diesel::sql_types::Timestamp)]
    created_at: NaiveDateTime,
    #[diesel(sql_type = diesel::sql_types::Timestamp)]
    updated_at: NaiveDateTime,
    #[diesel(sql_type = diesel::sql_types::Text)]
    status: String,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    phase: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    message: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    processed: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
    total: Option<i64>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    error_message: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Text>)]
    warnings: Option<String>,
    #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Timestamp>)]
    finished_at: Option<NaiveDateTime>,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    model_count: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    flight_count: i64,
    #[diesel(sql_type = diesel::sql_types::BigInt)]
    battery_count: i64,
}

impl ImportRow {
    fn into_record(self) -> Result<ImportRecord, DbError> {
        Ok(ImportRecord {
            id: self.id,
            format: self.format,
            description: self.description,
            raw_data_path: self.raw_data_path,
            created_at: self.created_at,
            updated_at: self.updated_at,
            status: ImportStatus::from_db(&self.status)?,
            phase: self.phase,
            message: self.message,
            processed: self.processed,
            total: self.total,
            error_message: self.error_message,
            warnings: self.warnings,
            finished_at: self.finished_at,
            counts: ImportCounts {
                models: self.model_count,
                flights: self.flight_count,
                batteries: self.battery_count,
            },
        })
    }
}

const SELECT_WITH_COUNTS: &str = "SELECT i.id, i.format, i.description, i.raw_data_path, \
         i.created_at, i.updated_at, i.status, i.phase, i.message, i.processed, i.total, \
         i.error_message, i.warnings, i.finished_at, \
         (SELECT COUNT(*) FROM model m WHERE m.import_id = i.id) AS model_count, \
         (SELECT COUNT(*) FROM flight f WHERE f.import_id = i.id) AS flight_count, \
         (SELECT COUNT(*) FROM battery b WHERE b.import_id = i.id) AS battery_count \
         FROM import i";

/// Insert a fresh import row (`status = 'running'`, empty `raw_data_path`) and return
/// its id. The creator saves the raw files next and records the directory with
/// [`set_raw_data_path`], mirroring the backend's `importService.create`.
pub fn create(conn: &mut SqliteConnection, format: &str, description: Option<&str>) -> Result<i64, DbError> {
    let now = Utc::now().naive_utc();
    let id = diesel::insert_into(import::table)
        .values((
            import::format.eq(format),
            import::description.eq(description),
            import::raw_data_path.eq(""),
            import::created_at.eq(now),
            import::updated_at.eq(now),
            import::status.eq(ImportStatus::Running.as_str()),
        ))
        .returning(import::id)
        .get_result::<i64>(conn)?;
    Ok(id)
}

/// Record the directory holding the import's raw files (empty until the files are saved).
pub fn set_raw_data_path(conn: &mut SqliteConnection, id: i64, path: &str) -> Result<(), DbError> {
    let now = Utc::now().naive_utc();
    diesel::update(import::table.filter(import::id.eq(id)))
        .set((
            import::raw_data_path.eq(path),
            import::updated_at.eq(now),
        ))
        .execute(conn)?;
    Ok(())
}

/// One import by id with its entity counts, `None` when the row does not exist.
pub fn find(conn: &mut SqliteConnection, id: i64) -> Result<Option<ImportRecord>, DbError> {
    let row = diesel::sql_query(format!("{SELECT_WITH_COUNTS} WHERE i.id = ?"))
        .bind::<diesel::sql_types::BigInt, _>(id)
        .load::<ImportRow>(conn)?
        .into_iter()
        .next();
    row.map(|row| row.into_record()).transpose()
}

/// All imports, newest first (id breaks ties within a second), each with its counts.
pub fn list(conn: &mut SqliteConnection) -> Result<Vec<ImportRecord>, DbError> {
    let rows = diesel::sql_query(format!(
        "{SELECT_WITH_COUNTS} ORDER BY i.created_at DESC, i.id DESC"
    ))
    .load::<ImportRow>(conn)?;
    rows.into_iter().map(|row| row.into_record()).collect()
}

/// Merge the progress fields onto the row (the reporter's accumulated state, not a diff —
/// `None` clears the column, mirroring the backend's `state.phase ?? null` flush).
pub fn update_progress(
    conn: &mut SqliteConnection,
    id: i64,
    phase: Option<&str>,
    message: Option<&str>,
    processed: Option<i64>,
    total: Option<i64>,
    warnings: Option<&str>,
) -> Result<(), DbError> {
    let now = Utc::now().naive_utc();
    diesel::update(import::table.filter(import::id.eq(id)))
        .set((
            import::phase.eq(phase),
            import::message.eq(message),
            import::processed.eq(processed),
            import::total.eq(total),
            import::warnings.eq(warnings),
            import::updated_at.eq(now),
        ))
        .execute(conn)?;
    Ok(())
}

/// Mark a finished import: `status = 'complete'`, progress fields cleared, `finished_at` set.
/// Only applies while the row is `running`: the first terminal write wins, so a
/// concurrent user stop ([`cancel`]) can never be overwritten by a late finish.
pub fn finish(conn: &mut SqliteConnection, id: i64) -> Result<(), DbError> {
    let now = Utc::now().naive_utc();
    diesel::update(
        import::table.filter(import::id.eq(id).and(import::status.eq(ImportStatus::Running.as_str()))),
    )
    .set((
        import::status.eq(ImportStatus::Complete.as_str()),
        import::phase.eq(None::<&str>),
        import::message.eq(None::<&str>),
        import::processed.eq(None::<i64>),
        import::total.eq(None::<i64>),
        import::finished_at.eq(now),
        import::updated_at.eq(now),
    ))
    .execute(conn)?;
    Ok(())
}

/// Mark a failed import: `status = 'error'` + `error_message`, `phase` cleared and
/// `finished_at` set. `message`/`processed`/`total` keep their last values, matching the
/// backend's failure update (the UI shows the error text, not the stale progress).
/// Only applies while the row is `running` (see [`finish`]).
pub fn fail(conn: &mut SqliteConnection, id: i64, error_message: &str) -> Result<(), DbError> {
    let now = Utc::now().naive_utc();
    diesel::update(
        import::table.filter(import::id.eq(id).and(import::status.eq(ImportStatus::Running.as_str()))),
    )
    .set((
        import::status.eq(ImportStatus::Error.as_str()),
        import::phase.eq(None::<&str>),
        import::error_message.eq(error_message),
        import::finished_at.eq(now),
        import::updated_at.eq(now),
    ))
    .execute(conn)?;
    Ok(())
}

/// Mark a stopped import (the user pressed Stop): `status = 'stopped'`, `phase`
/// cleared and `finished_at` stamped, like [`fail`]. Only applies while the row
/// is `running` — if the pipeline's own `finish`/`fail` already landed, the stop
/// is a no-op and that terminal state stands. Progress fields keep their last
/// values, so the row shows where the run stopped.
pub fn cancel(conn: &mut SqliteConnection, id: i64) -> Result<(), DbError> {
    let now = Utc::now().naive_utc();
    diesel::update(
        import::table.filter(import::id.eq(id).and(import::status.eq(ImportStatus::Running.as_str()))),
    )
    .set((
        import::status.eq(ImportStatus::Stopped.as_str()),
        import::phase.eq(None::<&str>),
        import::finished_at.eq(now),
        import::updated_at.eq(now),
    ))
    .execute(conn)?;
    Ok(())
}

/// Reset a row for re-import: back to `running` with every progress field cleared
/// (mirrors the backend's `reimport` update; `raw_data_path` is kept so the pipeline
/// can re-read the saved raw files).
pub fn reset_for_reimport(conn: &mut SqliteConnection, id: i64) -> Result<(), DbError> {
    let now = Utc::now().naive_utc();
    diesel::update(import::table.filter(import::id.eq(id)))
        .set((
            import::status.eq(ImportStatus::Running.as_str()),
            import::phase.eq(None::<&str>),
            import::message.eq(None::<&str>),
            import::processed.eq(None::<i64>),
            import::total.eq(None::<i64>),
            import::error_message.eq(None::<&str>),
            import::warnings.eq(None::<&str>),
            import::finished_at.eq(None::<NaiveDateTime>),
            import::updated_at.eq(now),
        ))
        .execute(conn)?;
    Ok(())
}

/// Delete everything an import owns that is not referenced elsewhere, inside an
/// active transaction:
/// - telemetry points and flights belonging to `import_id`,
/// - batteries created by `import_id` with no remaining referencing flights,
/// - models created by `import_id` with no remaining referencing flights or
///   maintenance records.
///
/// Models and batteries shared with other imports (or manual flights / maintenance
/// records) are preserved so `flight.model_id`'s `ON DELETE CASCADE` never wipes
/// other imports' flights and `flight.battery_id`'s `ON DELETE SET NULL` never
/// clears their battery links.
fn delete_linked_entities_tx(conn: &mut SqliteConnection, import_id: i64) -> Result<(), DbError> {
    let imported_flight_ids = flight::table
        .filter(flight::import_id.eq(import_id))
        .select(flight::id);
    diesel::delete(
        flight_telemetry_point::table
            .filter(flight_telemetry_point::flight_id.eq_any(imported_flight_ids)),
    )
    .execute(conn)?;
    diesel::delete(flight::table.filter(flight::import_id.eq(import_id))).execute(conn)?;
    diesel::sql_query(
        "DELETE FROM battery \
         WHERE import_id = ? \
           AND NOT EXISTS (SELECT 1 FROM flight WHERE flight.battery_id = battery.id)",
    )
    .bind::<diesel::sql_types::BigInt, _>(import_id)
    .execute(conn)?;
    diesel::sql_query(
        "DELETE FROM model \
         WHERE import_id = ? \
           AND NOT EXISTS (SELECT 1 FROM flight WHERE flight.model_id = model.id) \
           AND NOT EXISTS (SELECT 1 FROM maintenance_record WHERE maintenance_record.model_id = model.id)",
    )
    .bind::<diesel::sql_types::BigInt, _>(import_id)
    .execute(conn)?;
    Ok(())
}

/// Delete everything an import created that is not referenced elsewhere (used
/// before re-running the pipeline on re-import). Runs in one transaction.
pub fn delete_linked_entities(conn: &mut SqliteConnection, import_id: i64) -> Result<(), DbError> {
    conn.immediate_transaction(|conn| delete_linked_entities_tx(conn, import_id))
}

/// Delete the import row along with its flights (→ telemetry points) and any
/// models/batteries that belong exclusively to it. Models and batteries still
/// referenced by other imports, manual flights, or maintenance records have
/// their `import_id` reassigned to another referencing import (or `NULL` if
/// only manual flights / maintenance records remain) before the import row is
/// removed, so `ON DELETE CASCADE` never wipes shared entities or other
/// imports' flights.
pub fn delete(conn: &mut SqliteConnection, id: i64) -> Result<(), DbError> {
    conn.immediate_transaction(|conn| -> Result<(), DbError> {
        delete_linked_entities_tx(conn, id)?;
        diesel::sql_query(
            "UPDATE battery \
             SET import_id = ( \
                 SELECT f.import_id \
                 FROM flight f \
                 WHERE f.battery_id = battery.id AND f.import_id IS NOT NULL \
                 ORDER BY f.import_id ASC \
                 LIMIT 1 \
             ) \
             WHERE import_id = ?",
        )
        .bind::<diesel::sql_types::BigInt, _>(id)
        .execute(conn)?;
        diesel::sql_query(
            "UPDATE model \
             SET import_id = ( \
                 SELECT f.import_id \
                 FROM flight f \
                 WHERE f.model_id = model.id AND f.import_id IS NOT NULL \
                 ORDER BY f.import_id ASC \
                 LIMIT 1 \
             ) \
             WHERE import_id = ?",
        )
        .bind::<diesel::sql_types::BigInt, _>(id)
        .execute(conn)?;
        diesel::delete(import::table.filter(import::id.eq(id))).execute(conn)?;
        Ok(())
    })
}

/// Any import still `running` at startup belonged to a process that is now gone — mark
/// it `stopped` so the user can hit **Resume** on it. An interrupted run isn't a
/// failure, so it gets no "Error" badge and no error message. The progress fields keep
/// their last values, so the row shows where the run stopped. Returns how many rows
/// were swept.
pub fn mark_stale_running_stopped(conn: &mut SqliteConnection) -> Result<usize, DbError> {
    let now = Utc::now().naive_utc();
    let swept = diesel::update(import::table.filter(import::status.eq(ImportStatus::Running.as_str())))
        .set((
            import::status.eq(ImportStatus::Stopped.as_str()),
            import::phase.eq(None::<&str>),
            import::error_message.eq(None::<&str>),
            import::finished_at.eq(now),
            import::updated_at.eq(now),
        ))
        .execute(conn)?;
    Ok(swept)
}

/// All known EdgeTX file-metadata fingerprints (`edgetx:file:<filename>:<size>`)
/// mapped to their owning `flight_id`. Used for fast pre-flight USB filtering
/// without reading file contents.
pub fn known_edgetx_file_fingerprints(
    conn: &mut SqliteConnection,
) -> Result<HashMap<String, i64>, DbError> {
    let pattern = format!("{EDGETX_FILE_PREFIX}%");
    let rows: Vec<(String, i64)> = flight_source::table
        .filter(flight_source::fingerprint.like(pattern))
        .select((flight_source::fingerprint, flight_source::flight_id))
        .load::<(String, i64)>(conn)?;
    Ok(rows.into_iter().collect())
}

/// True when `flight_source` has at least one `edgetx:sha256:%` row and zero
/// `edgetx:file:%` rows — the fast startup gate for the one-time backfill pass.
pub fn has_edgetx_sha_without_file_metadata(conn: &mut SqliteConnection) -> Result<bool, DbError> {
    let has_sha = flight_source::table
        .filter(flight_source::fingerprint.like(format!("{EDGETX_SHA256_PREFIX}%")))
        .select(flight_source::id)
        .first::<i64>(conn)
        .optional()?
        .is_some();
    if !has_sha {
        return Ok(false);
    }
    let has_file = flight_source::table
        .filter(flight_source::fingerprint.like(format!("{EDGETX_FILE_PREFIX}%")))
        .select(flight_source::id)
        .first::<i64>(conn)
        .optional()?
        .is_some();
    Ok(!has_file)
}

/// Look up the `flight_id` associated with an exact `flight_source.fingerprint`.
pub fn find_flight_id_by_fingerprint(
    conn: &mut SqliteConnection,
    fingerprint: &str,
) -> Result<Option<i64>, DbError> {
    let found = flight_source::table
        .filter(flight_source::fingerprint.eq(fingerprint))
        .select(flight_source::flight_id)
        .first::<i64>(conn)
        .optional()?;
    Ok(found)
}

/// Persist one `(flight_id, fingerprint)` pair in `flight_source`, ignoring duplicates.
pub fn record_flight_source_fingerprint(
    conn: &mut SqliteConnection,
    flight_id: i64,
    fingerprint: &str,
) -> Result<(), DbError> {
    if fingerprint.is_empty() {
        return Ok(());
    }
    diesel::insert_or_ignore_into(flight_source::table)
        .values((
            flight_source::flight_id.eq(flight_id),
            flight_source::fingerprint.eq(fingerprint),
        ))
        .execute(conn)?;
    Ok(())
}

/// Batch-insert `(flight_id, fingerprint)` pairs into `flight_source` inside a
/// single immediate transaction, returning how many new rows were inserted.
pub fn record_flight_source_fingerprints_batch(
    conn: &mut SqliteConnection,
    entries: &[(i64, String)],
) -> Result<usize, DbError> {
    if entries.is_empty() {
        return Ok(0);
    }
    conn.immediate_transaction(|tx| {
        let mut inserted = 0usize;
        for (flight_id, fp) in entries {
            if fp.is_empty() {
                continue;
            }
            inserted += diesel::insert_or_ignore_into(flight_source::table)
                .values((
                    flight_source::flight_id.eq(*flight_id),
                    flight_source::fingerprint.eq(fp.as_str()),
                ))
                .execute(tx)?;
        }
        Ok(inserted)
    })
}

/// Non-empty `raw_data_path` directories recorded for EdgeTX imports (used by
/// the one-time startup metadata backfill).
pub fn edgetx_raw_data_paths(conn: &mut SqliteConnection) -> Result<Vec<String>, DbError> {
    let paths: Vec<String> = import::table
        .filter(import::format.eq("edgetx"))
        .filter(import::raw_data_path.ne(""))
        .select(import::raw_data_path)
        .load::<String>(conn)?;
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::{TempDb, insert_battery, insert_flight, insert_model};
    use chrono::{NaiveDate, NaiveTime};

    fn day(n: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 1, n)
            .expect("valid day")
            .and_time(NaiveTime::MIN)
    }

    /// `create` starts a row in `running` with an empty raw path; the counts are zero.
    #[test]
    fn create_starts_running() {
        let db = TempDb::new("imports-create");
        let conn = &mut db.connect();
        let id = create(conn, "edgetx", Some("SD card batch")).expect("create");
        let record = find(conn, id).expect("find").expect("row exists");
        assert_eq!(record.format, "edgetx");
        assert_eq!(record.description.as_deref(), Some("SD card batch"));
        assert_eq!(record.raw_data_path, "");
        assert_eq!(record.status, ImportStatus::Running);
        assert_eq!(record.counts, ImportCounts::default());
        assert!(record.phase.is_none() && record.finished_at.is_none());
    }

    /// Progress updates merge onto the row; `finish` clears them and stamps `finished_at`.
    #[test]
    fn progress_finish_roundtrip() {
        let db = TempDb::new("imports-progress");
        let conn = &mut db.connect();
        let id = create(conn, "edgetx", None).expect("create");

        update_progress(conn, id, Some("parse"), Some("Reading log.csv"), Some(2), Some(5), None)
            .expect("progress");
        let record = find(conn, id).expect("find").expect("row exists");
        assert_eq!(record.phase.as_deref(), Some("parse"));
        assert_eq!(record.message.as_deref(), Some("Reading log.csv"));
        assert_eq!(record.processed, Some(2));
        assert_eq!(record.total, Some(5));

        finish(conn, id).expect("finish");
        let record = find(conn, id).expect("find").expect("row exists");
        assert_eq!(record.status, ImportStatus::Complete);
        assert!(record.phase.is_none() && record.message.is_none());
        assert!(record.processed.is_none() && record.total.is_none());
        assert!(record.finished_at.is_some());
    }

    /// `fail` keeps the last progress values but clears `phase` and records the error.
    #[test]
    fn fail_keeps_progress_fields() {
        let db = TempDb::new("imports-fail");
        let conn = &mut db.connect();
        let id = create(conn, "edgetx", None).expect("create");
        update_progress(conn, id, Some("persist"), Some("Saving flight 1 of 3…"), Some(1), Some(3), None)
            .expect("progress");

        fail(conn, id, "disk full").expect("fail");
        let record = find(conn, id).expect("find").expect("row exists");
        assert_eq!(record.status, ImportStatus::Error);
        assert_eq!(record.error_message.as_deref(), Some("disk full"));
        assert!(record.phase.is_none());
        assert_eq!(record.message.as_deref(), Some("Saving flight 1 of 3…"));
        assert!(record.finished_at.is_some());
    }

    /// `cancel` stamps a stopped row and keeps its last progress values, like `fail`.
    #[test]
    fn cancel_stops_row_keeping_progress() {
        let db = TempDb::new("imports-cancel");
        let conn = &mut db.connect();
        let id = create(conn, "edgetx", None).expect("create");
        update_progress(conn, id, Some("persist"), Some("Saving flight 2 of 5…"), Some(2), Some(5), None)
            .expect("progress");

        cancel(conn, id).expect("cancel");
        let record = find(conn, id).expect("find").expect("row exists");
        assert_eq!(record.status, ImportStatus::Stopped);
        assert!(record.phase.is_none());
        assert_eq!(record.message.as_deref(), Some("Saving flight 2 of 5…"));
        assert_eq!(record.processed, Some(2));
        assert_eq!(record.total, Some(5));
        assert!(record.finished_at.is_some());
    }

    /// The first terminal write wins: a late `finish` after a `cancel` is a no-op,
    /// and so is a `cancel` after the pipeline already finished.
    #[test]
    fn first_terminal_write_wins() {
        let db = TempDb::new("imports-terminal");
        let conn = &mut db.connect();
        let stopped = create(conn, "edgetx", None).expect("stopped row");
        cancel(conn, stopped).expect("cancel");
        finish(conn, stopped).expect("late finish must not error");
        let record = find(conn, stopped).expect("find").expect("row exists");
        assert_eq!(record.status, ImportStatus::Stopped);

        let finished = create(conn, "edgetx", None).expect("finished row");
        finish(conn, finished).expect("finish");
        cancel(conn, finished).expect("late cancel must not error");
        let record = find(conn, finished).expect("find").expect("row exists");
        assert_eq!(record.status, ImportStatus::Complete);
    }

    /// `list` returns newest-first with per-import entity counts.
    #[test]
    fn list_orders_and_counts() {
        let db = TempDb::new("imports-list");
        let conn = &mut db.connect();
        let first = create(conn, "edgetx", None).expect("create first");
        let second = create(conn, "edgetx", None).expect("create second");
        // Give the rows distinct creation times so the order is deterministic.
        diesel::sql_query("UPDATE import SET created_at = ? WHERE id = ?")
            .bind::<diesel::sql_types::Timestamp, _>(day(1))
            .bind::<diesel::sql_types::BigInt, _>(first)
            .execute(conn)
            .expect("backdate");

        insert_model(conn, 1, "Logo 700");
        insert_flight(conn, 1, 10, day(10), 100, None, None);
        // Tag the second import as the owner of that model + flight.
        diesel::sql_query("UPDATE model SET import_id = ? WHERE id = ?")
            .bind::<diesel::sql_types::BigInt, _>(second)
            .bind::<diesel::sql_types::BigInt, _>(1_i64)
            .execute(conn)
            .expect("tag model");
        diesel::sql_query("UPDATE flight SET import_id = ? WHERE id = ?")
            .bind::<diesel::sql_types::BigInt, _>(second)
            .bind::<diesel::sql_types::BigInt, _>(10_i64)
            .execute(conn)
            .expect("tag flight");

        let imports = list(conn).expect("list");
        assert_eq!(imports.len(), 2);
        assert_eq!(imports[0].id, second);
        assert_eq!(imports[0].counts.flights, 1);
        assert_eq!(imports[0].counts.models, 1);
        assert_eq!(imports[1].id, first);
        assert_eq!(imports[1].counts, ImportCounts::default());
    }

    /// `delete` cascades to the import's flights, models and batteries (migration FKs).
    #[test]
    fn delete_cascades_to_entities() {
        let db = TempDb::new("imports-delete");
        let conn = &mut db.connect();
        let id = create(conn, "edgetx", None).expect("create");
        insert_model(conn, 1, "Logo 700");
        insert_flight(conn, 1, 10, day(10), 100, None, None);
        diesel::sql_query("UPDATE model SET import_id = ? WHERE id = ?")
            .bind::<diesel::sql_types::BigInt, _>(id)
            .bind::<diesel::sql_types::BigInt, _>(1_i64)
            .execute(conn)
            .expect("tag model");
        diesel::sql_query("UPDATE flight SET import_id = ? WHERE id = ?")
            .bind::<diesel::sql_types::BigInt, _>(id)
            .bind::<diesel::sql_types::BigInt, _>(10_i64)
            .execute(conn)
            .expect("tag flight");

        delete(conn, id).expect("delete");
        #[derive(QueryableByName)]
        struct CountRow {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            count: i64,
        }
        let models: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM model")
            .get_result::<CountRow>(conn)
            .expect("count models")
            .count;
        let flights: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM flight")
            .get_result::<CountRow>(conn)
            .expect("count flights")
            .count;
        assert_eq!(models, 0, "model cascaded with the import");
        assert_eq!(flights, 0, "flight cascaded with the import");
        assert!(find(conn, id).expect("find").is_none());
    }

    /// `mark_stale_running_stopped` sweeps every running row to `stopped` (restartable,
    /// no error message) and leaves others alone.
    #[test]
    fn mark_stale_sweeps_running_rows() {
        let db = TempDb::new("imports-stale");
        let conn = &mut db.connect();
        let stale = create(conn, "edgetx", None).expect("stale running row");
        let done = create(conn, "edgetx", None).expect("second row");
        finish(conn, done).expect("finish");

        let swept = mark_stale_running_stopped(conn).expect("sweep");
        assert_eq!(swept, 1);
        let record = find(conn, stale).expect("find").expect("row exists");
        assert_eq!(record.status, ImportStatus::Stopped);
        assert_eq!(record.error_message.as_deref(), None);
        // Sweeping again finds nothing left running.
        assert_eq!(mark_stale_running_stopped(conn).expect("sweep again"), 0);
    }

    #[derive(QueryableByName)]
    struct CountRow {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        count: i64,
    }

    #[derive(QueryableByName)]
    struct OwnerRow {
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
        import_id: Option<i64>,
    }

    fn count_rows(conn: &mut SqliteConnection, table: &str) -> i64 {
        diesel::sql_query(format!("SELECT COUNT(*) AS count FROM {table}"))
            .get_result::<CountRow>(conn)
            .expect("count")
            .count
    }

    fn insert_telemetry(conn: &mut SqliteConnection, flight_id: i64, ts: NaiveDateTime) {
        diesel::sql_query(
            "INSERT INTO flight_telemetry_point \
             (flight_id, timestamp, current, voltage, charge_used, headspeed, pwm, temp) \
             VALUES (?, ?, 10.0, 22.0, 50.0, 2000, 60, 40.0)",
        )
        .bind::<diesel::sql_types::BigInt, _>(flight_id)
        .bind::<diesel::sql_types::Timestamp, _>(ts)
        .execute(conn)
        .expect("insert telemetry");
    }

    fn insert_maintenance(conn: &mut SqliteConnection, model_id: i64, date: NaiveDateTime) {
        let now = Utc::now().naive_utc();
        diesel::sql_query(
            "INSERT INTO maintenance_record \
             (model_id, date, description, hours_at_maintenance, created_at, updated_at) \
             VALUES (?, ?, 'Head rebuild', 10.0, ?, ?)",
        )
        .bind::<diesel::sql_types::BigInt, _>(model_id)
        .bind::<diesel::sql_types::Timestamp, _>(date)
        .bind::<diesel::sql_types::Timestamp, _>(now)
        .bind::<diesel::sql_types::Timestamp, _>(now)
        .execute(conn)
        .expect("insert maintenance");
    }

    /// Re-import cleanup must not delete models or batteries still referenced by
    /// another import's flights — otherwise `flight.model_id`'s `ON DELETE CASCADE`
    /// wipes the other import's flights and `flight.battery_id`'s `SET NULL` clears
    /// their battery links.
    #[test]
    fn delete_linked_entities_preserves_shared_models_batteries_and_other_flights() {
        let db = TempDb::new("imports-reimport-shared");
        let conn = &mut db.connect();
        let imp1 = create(conn, "edgetx", None).expect("create imp1");
        let imp2 = create(conn, "edgetx", None).expect("create imp2");

        // Import 1 creates both a shared model/battery and an exclusive model/battery.
        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Oxy 3");
        insert_battery(conn, 1, "Pack Shared", 5000, 12);
        insert_battery(conn, 2, "Pack Exclusive", 1800, 4);
        for id in [1_i64, 2] {
            diesel::sql_query("UPDATE model SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(id)
                .execute(conn)
                .expect("tag model");
            diesel::sql_query("UPDATE battery SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(id)
                .execute(conn)
                .expect("tag battery");
        }

        // Import 1 flights on both models; Import 2 shares Logo 700 and Pack Shared.
        insert_flight(conn, 1, 10, day(1), 300, None, Some(1));
        insert_flight(conn, 2, 11, day(2), 200, None, Some(2));
        insert_flight(conn, 1, 20, day(3), 310, None, Some(1));
        for fid in [10_i64, 11] {
            diesel::sql_query("UPDATE flight SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(fid)
                .execute(conn)
                .expect("tag imp1 flight");
        }
        diesel::sql_query("UPDATE flight SET import_id = ? WHERE id = ?")
            .bind::<diesel::sql_types::BigInt, _>(imp2)
            .bind::<diesel::sql_types::BigInt, _>(20_i64)
            .execute(conn)
            .expect("tag imp2 flight");
        insert_telemetry(conn, 10, day(1));
        insert_telemetry(conn, 20, day(3));

        delete_linked_entities(conn, imp1).expect("delete_linked_entities");

        // Import 1's flights and exclusive model/battery are gone.
        assert_eq!(count_rows(conn, "flight"), 1, "only imp2 flight remains");
        assert_eq!(count_rows(conn, "flight_telemetry_point"), 1, "imp2 telemetry preserved");
        assert_eq!(count_rows(conn, "model"), 1, "exclusive model deleted, shared kept");
        assert_eq!(count_rows(conn, "battery"), 1, "exclusive battery deleted, shared kept");

        // Import 2's flight keeps its model and battery links intact.
        #[derive(QueryableByName)]
        struct FlightCheck {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            id: i64,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            model_id: i64,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
            battery_id: Option<i64>,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
            import_id: Option<i64>,
        }
        let remaining: FlightCheck =
            diesel::sql_query("SELECT id, model_id, battery_id, import_id FROM flight")
                .get_result::<FlightCheck>(conn)
                .expect("load remaining flight");
        assert_eq!(remaining.id, 20);
        assert_eq!(remaining.model_id, 1);
        assert_eq!(remaining.battery_id, Some(1));
        assert_eq!(remaining.import_id, Some(imp2));
    }

    /// Re-import cleanup preserves models referenced by manual flights or
    /// maintenance records (so neither is lost to `ON DELETE CASCADE`).
    #[test]
    fn delete_linked_entities_preserves_manual_flights_and_maintenance() {
        let db = TempDb::new("imports-reimport-manual-maint");
        let conn = &mut db.connect();
        let imp1 = create(conn, "edgetx", None).expect("create imp1");

        insert_model(conn, 1, "Manual Shared");
        insert_model(conn, 2, "Maintained Model");
        for id in [1_i64, 2] {
            diesel::sql_query("UPDATE model SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(id)
                .execute(conn)
                .expect("tag model");
        }
        // Import 1 flight + manual flight (import_id = NULL) on model 1.
        insert_flight(conn, 1, 10, day(1), 300, None, None);
        diesel::sql_query("UPDATE flight SET import_id = ? WHERE id = ?")
            .bind::<diesel::sql_types::BigInt, _>(imp1)
            .bind::<diesel::sql_types::BigInt, _>(10_i64)
            .execute(conn)
            .expect("tag flight");
        insert_flight(conn, 1, 11, day(2), 250, None, None);
        // Maintenance record on model 2 (no remaining flights after imp1 cleanup).
        insert_maintenance(conn, 2, day(3));

        delete_linked_entities(conn, imp1).expect("delete_linked_entities");

        assert_eq!(count_rows(conn, "model"), 2, "both models preserved");
        assert_eq!(count_rows(conn, "flight"), 1, "manual flight preserved");
        assert_eq!(count_rows(conn, "maintenance_record"), 1, "maintenance record preserved");
    }

    /// Deleting an import transfers shared models/batteries to another referencing
    /// import so the other import's flights survive; deleting the last referencing
    /// import then cleans them up completely.
    #[test]
    fn delete_preserves_shared_entities_and_transfers_ownership() {
        let db = TempDb::new("imports-delete-shared");
        let conn = &mut db.connect();
        let imp1 = create(conn, "edgetx", None).expect("create imp1");
        let imp2 = create(conn, "edgetx", None).expect("create imp2");

        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Oxy 3");
        insert_battery(conn, 1, "Pack Shared", 5000, 12);
        insert_battery(conn, 2, "Pack Exclusive", 1800, 4);
        for id in [1_i64, 2] {
            diesel::sql_query("UPDATE model SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(id)
                .execute(conn)
                .expect("tag model");
            diesel::sql_query("UPDATE battery SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(id)
                .execute(conn)
                .expect("tag battery");
        }

        insert_flight(conn, 1, 10, day(1), 300, None, Some(1));
        insert_flight(conn, 2, 11, day(2), 200, None, Some(2));
        insert_flight(conn, 1, 20, day(3), 310, None, Some(1));
        for fid in [10_i64, 11] {
            diesel::sql_query("UPDATE flight SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(fid)
                .execute(conn)
                .expect("tag imp1 flight");
        }
        diesel::sql_query("UPDATE flight SET import_id = ? WHERE id = ?")
            .bind::<diesel::sql_types::BigInt, _>(imp2)
            .bind::<diesel::sql_types::BigInt, _>(20_i64)
            .execute(conn)
            .expect("tag imp2 flight");

        // Deleting imp1 removes imp1's flights and exclusive model/battery,
        // keeps shared model/battery (reassigned to imp2), and preserves imp2's flight.
        delete(conn, imp1).expect("delete imp1");
        assert!(find(conn, imp1).expect("find imp1").is_none());
        assert_eq!(count_rows(conn, "flight"), 1);
        assert_eq!(count_rows(conn, "model"), 1);
        assert_eq!(count_rows(conn, "battery"), 1);

        let model_owner = diesel::sql_query("SELECT import_id FROM model WHERE id = 1")
            .get_result::<OwnerRow>(conn)
            .expect("model owner")
            .import_id;
        let battery_owner = diesel::sql_query("SELECT import_id FROM battery WHERE id = 1")
            .get_result::<OwnerRow>(conn)
            .expect("battery owner")
            .import_id;
        assert_eq!(model_owner, Some(imp2));
        assert_eq!(battery_owner, Some(imp2));

        // Deleting the last referencing import cleans up the now-unreferenced entities.
        delete(conn, imp2).expect("delete imp2");
        assert_eq!(count_rows(conn, "flight"), 0);
        assert_eq!(count_rows(conn, "model"), 0);
        assert_eq!(count_rows(conn, "battery"), 0);
    }

    /// Deleting an import whose model is still referenced only by a manual flight
    /// or maintenance record detaches (`import_id = NULL`) and preserves it.
    #[test]
    fn delete_detaches_model_with_manual_flight_or_maintenance() {
        let db = TempDb::new("imports-delete-detach");
        let conn = &mut db.connect();
        let imp1 = create(conn, "edgetx", None).expect("create imp1");

        insert_model(conn, 1, "Manual Model");
        insert_model(conn, 2, "Maintained Model");
        for id in [1_i64, 2] {
            diesel::sql_query("UPDATE model SET import_id = ? WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(imp1)
                .bind::<diesel::sql_types::BigInt, _>(id)
                .execute(conn)
                .expect("tag model");
        }
        insert_flight(conn, 1, 10, day(1), 300, None, None);
        insert_maintenance(conn, 2, day(2));

        delete(conn, imp1).expect("delete imp1");

        assert_eq!(count_rows(conn, "model"), 2);
        assert_eq!(count_rows(conn, "flight"), 1);
        assert_eq!(count_rows(conn, "maintenance_record"), 1);
        for id in [1_i64, 2] {
            let owner = diesel::sql_query("SELECT import_id FROM model WHERE id = ?")
                .bind::<diesel::sql_types::BigInt, _>(id)
                .get_result::<OwnerRow>(conn)
                .expect("model owner")
                .import_id;
            assert_eq!(owner, None, "model {id} detached from deleted import");
        }
    }
}
