//! Import domain — the `import` table: row lifecycle (create → progress →
//! finish/fail, or `cancel` when the user stops a run), the history list with
//! per-import entity counts, and the startup stale-running sweep.
//!
//! Port of the `Import` model handling in `apps/backend/src/import/import.service.ts`.
//! The parse→persist pipeline itself lives in [`crate::import`]; this module is the
//! drop-in boundary for the import table only. Writes go through plain Diesel queries
//! (the desktop is the first writer in this codebase); deletes of an import row cascade
//! to its flights (→ telemetry points), models and batteries via the migration's
//! `ON DELETE CASCADE` foreign keys — matching the backend's Prisma schema.
//!
//! Datetimes are stored as UTC `NaiveDateTime` (the convention of the whole db layer;
//! see [`crate::format::timestamp`] for the local-time rendering).

use chrono::{NaiveDateTime, Utc};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::import;
use super::DbError;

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
    /// Parser key: `"edgetx"` (or `"vbar_v2"` once the VBar stub is implemented).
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

/// Delete the import row. The migration's `ON DELETE CASCADE` foreign keys remove the
/// import's flights (→ telemetry points), models and batteries; a battery still
/// referenced by another import's flight keeps the flight (`SET NULL` on the link),
/// exactly like the backend's delete.
pub fn delete(conn: &mut SqliteConnection, id: i64) -> Result<(), DbError> {
    diesel::delete(import::table.filter(import::id.eq(id))).execute(conn)?;
    Ok(())
}

/// Any import still `running` at startup belonged to a process that is now gone — mark
/// it `stopped` so the user can hit **Start again** on it. An interrupted run isn't a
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::{TempDb, insert_flight, insert_model};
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
}
