//! Orchestration for the import screens — Rust port of the service layer in
//! `apps/backend/src/import/import.service.ts` (`create`/`list`/`getById`/
//! `delete`/`reimport` + `markStaleImportsFailed`, the latter living in
//! [`crate::db::imports`]).
//!
//! Everything here is a blocking call meant to run on the background worker pool
//! (the UI shows progress live: the pipeline pushes progress events as it runs).
//! The row lifecycle mirrors the backend exactly:
//!
//! - **create**: insert a `running` row → save the raw files under
//!   `<config dir>/imports/<id>_<format>/` → record the directory → run
//!   parse → persist → `complete`/`error`.
//! - **reimport**: delete the linked entities (telemetry → flights → unreferenced
//!   batteries → unreferenced models, in one transaction) → reset the row → re-run
//!   the pipeline on the saved raw files.
//! - **delete**: remove the row along with its flights → telemetry and any
//!   unreferenced models/batteries (reassigning shared models/batteries so other
//!   imports' flights stay intact) and best-effort remove the raw-files directory.
//!
//! Manual entry is the odd one out: it writes the flight directly (resolve-or-create
//! the model by normalized name, no import row), mirroring the web's
//! `POST /api/flights` from `ManualFlightForm.tsx`.

use std::collections::{BTreeSet, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, TryLockError};
use std::sync::atomic::AtomicBool;
use std::time::Duration;

use chrono::{NaiveDate, NaiveDateTime, NaiveTime, Utc};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::edgetx::{
    build_import, classify_edgetx_paths, merge_continuation_logs, parse_edgetx_bytes,
    parse_edgetx_dir, parse_model_name,
};
use super::fingerprint::{edgetx_file_fingerprint, edgetx_fingerprint};
use super::persist::persist_parsed_import;
use super::progress::{ProgressReporter, ProgressSink};
use super::types::{ParsedFlight, ParsedImport, local_naive_to_utc};
use super::vbar;
use super::ImportError;
use crate::config::Config;
use crate::db::{self, DbError, schema::{flight, model}};

/// The parser key for EdgeTX imports (the backend's `parsers` map key).
pub const FORMAT_EDGETX: &str = "edgetx";

/// The parser key for VBar Cloud imports.
pub const FORMAT_VBAR: &str = "vbar-cloud";

/// Legacy VBar Cloud parser key written by earlier versions of the app.
pub const FORMAT_VBAR_LEGACY: &str = "vbar_v2";

/// True when `format` identifies a VBar Cloud import (current or legacy key).
pub fn is_vbar_format(format: &str) -> bool {
    format == FORMAT_VBAR || format == FORMAT_VBAR_LEGACY
}

/// Canonical source badge label for an import's `format` column.
pub fn source_format_label(format: &str) -> &str {
    if is_vbar_format(format) {
        FORMAT_VBAR
    } else {
        format
    }
}

/// `<data_dir>/imports/<id>_<format>/` — where an import's raw files live
/// (the backend's `data/imports/<id>_<format>`).
fn import_dir(config: &Config, import_id: i64, format: &str) -> PathBuf {
    config.imports_dir().join(format!("{import_id}_{format}"))
}

/// One-time startup backfill for existing EdgeTX imports that already have
/// `edgetx:sha256:...` fingerprints in `flight_source` but no
/// `edgetx:file:<filename>:<size>` metadata keys yet.
///
/// Fast-paths with a single indexed query when already up to date (or empty DB).
/// Only reads local files already saved under `<data_dir>/imports/` on SSD.
pub fn backfill_edgetx_file_metadata(
    _config: &Config,
    conn: &mut SqliteConnection,
) -> Result<usize, DbError> {
    if !db::imports::has_edgetx_sha_without_file_metadata(conn)? {
        return Ok(0);
    }

    let raw_dirs = db::imports::edgetx_raw_data_paths(conn)?;
    let mut seen_dirs: HashSet<String> = HashSet::new();
    let mut to_insert: Vec<(i64, String)> = Vec::new();

    for dir_str in raw_dirs {
        if !seen_dirs.insert(dir_str.clone()) {
            continue;
        }
        let dir = Path::new(&dir_str);
        let Ok(entries) = fs::read_dir(dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_file() {
                continue;
            }
            let filename = entry.file_name().to_string_lossy().into_owned();
            if parse_model_name(&filename).is_none() {
                continue;
            }
            let Ok(raw_bytes) = fs::read(&path) else {
                continue;
            };
            let sha_fp = edgetx_fingerprint(&raw_bytes);
            if let Some(flight_id) = db::imports::find_flight_id_by_fingerprint(conn, &sha_fp)? {
                let file_fp = edgetx_file_fingerprint(&filename, raw_bytes.len() as u64);
                to_insert.push((flight_id, file_fp));
            }
        }
    }

    db::imports::record_flight_source_fingerprints_batch(conn, &to_insert)
}

/// Record the import as failed on a *fresh* connection (used when the pipeline's
/// own connection is the problem). Best effort: a second failure here only logs.
fn fail_row(db_path: &Path, import_id: i64, err: &ImportError) {
    if let Err(write_err) = db::connect(db_path)
        .and_then(|mut conn| db::imports::fail(&mut conn, import_id, &err.to_string()))
    {
        eprintln!("HeliLog: cannot record the import failure: {write_err}");
    }
}

/// Process-wide lock serializing multi-table import DB mutations (model/battery
/// resolution, flight deduplication/inserts, and linked-entity cleanup/deletion)
/// while slow downloads and CSV parsing run fully in parallel.
static PERSIST_LOCK: Mutex<()> = Mutex::new(());

fn lock_persist() -> MutexGuard<'static, ()> {
    PERSIST_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Acquire [`PERSIST_LOCK`] while honoring cooperative cancellation and surfacing
/// a live status line when another import is currently saving.
fn lock_persist_cancellable(
    reporter: &mut ProgressReporter,
) -> Result<MutexGuard<'static, ()>, ImportError> {
    let mut waited = false;
    loop {
        if reporter.is_cancelled() {
            return Err(ImportError::Cancelled);
        }
        match PERSIST_LOCK.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(TryLockError::Poisoned(poisoned)) => return Ok(poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => {
                if !waited {
                    reporter.report(
                        "persist",
                        "Waiting for another import to finish saving…",
                        0,
                        0,
                    )?;
                    waited = true;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }
}

/// Parse + persist for one format, finishing or failing the row through `reporter`.
fn parse_and_persist(
    reporter: &mut ProgressReporter,
    format: &str,
    dir: &Path,
    creds: Option<&vbar::VbarCredentials>,
) -> Result<(), ImportError> {
    let parsed: ParsedImport = match format {
        FORMAT_EDGETX => parse_edgetx_dir(dir, Some(reporter))?,
        f if is_vbar_format(f) => {
            let creds = creds.ok_or_else(|| {
                ImportError::Pipeline("VBar Cloud import requires credentials".to_owned())
            })?;
            vbar::parse_vbar_dir(dir, creds, Some(reporter))?
        }
        other => {
            return Err(ImportError::Pipeline(format!(
                "Unknown import format: {other}. Available: {FORMAT_EDGETX}, {FORMAT_VBAR}"
            )))
        }
    };
    let _persist_guard = lock_persist_cancellable(reporter)?;
    persist_parsed_import(reporter, reporter.import_id(), &parsed)?;
    Ok(())
}

/// Run parse → persist on a fresh connection (owned by the reporter for the whole
/// run) and finish or fail the row. Shared by create, reimport and the two start
/// pipelines. `cancel` is the run's stop token: the reporter checks it at every
/// checkpoint, and a stopped run unwinds with [`ImportError::Cancelled`] — the row
/// is already `stopped` (written when Stop was pressed), so the run just ends
/// quietly instead of finishing or failing. `sink` is the live-progress push channel
/// (see [`ProgressSink`](crate::import::progress::ProgressSink)); `None` runs
/// silently, writing only the durable db copy.
fn run_pipeline(
    config: &Config,
    import_id: i64,
    format: &str,
    dir: &Path,
    creds: Option<&vbar::VbarCredentials>,
    cancel: Arc<AtomicBool>,
    sink: Option<ProgressSink>,
) -> Result<(), ImportError> {
    let conn = db::connect(&config.db_path)?;
    let mut reporter = ProgressReporter::new(conn, import_id, cancel);
    if let Some(sink) = sink {
        reporter = reporter.with_sink(sink);
    }
    match parse_and_persist(&mut reporter, format, dir, creds) {
        Ok(()) => reporter.finish(),
        // The user pressed Stop: nothing to write (the Stop action already
        // marked the row), just end the run without an error.
        Err(ImportError::Cancelled) => {
            eprintln!("HeliLog: import {import_id} stopped by the user");
            Ok(())
        }
        Err(err) => {
            eprintln!("HeliLog: import {import_id} failed: {err}");
            // Mark the row failed on the pipeline's connection; if that itself
            // fails (the connection may be the problem), fall back to a fresh one.
            if reporter.fail(&err.to_string()).is_err() {
                fail_row(&config.db_path, import_id, &err);
            }
            Err(err)
        }
    }
}

/// Phase 1 of an EdgeTX import: create the `running` row, create its empty
/// `<data_dir>/imports/<id>_edgetx/` directory and record the path. Instant (no
/// slow USB file copy here) — [`run_edge_tx_pipeline`] pre-filters and reads
/// only new files sequentially in the background with live progress and Stop.
pub fn start_edge_tx_import(config: &Config, files: &[PathBuf]) -> Result<i64, ImportError> {
    if files.is_empty() {
        return Err(ImportError::Pipeline("No files to import".to_owned()));
    }
    let mut conn = db::connect(&config.db_path)?;
    let import_id = db::imports::create(&mut conn, FORMAT_EDGETX, None)?;

    let dir = import_dir(config, import_id, FORMAT_EDGETX);
    let setup: Result<(), ImportError> = (|| {
        fs::create_dir_all(&dir)?;
        let dir_str = dir.to_str().ok_or_else(|| {
            ImportError::Pipeline(format!(
                "import directory is not valid UTF-8: {}",
                dir.display()
            ))
        })?;
        db::imports::set_raw_data_path(&mut conn, import_id, dir_str).map_err(ImportError::Db)
    })();
    if let Err(err) = setup {
        eprintln!("HeliLog: import {import_id} failed: {err}");
        fail_row(&config.db_path, import_id, &err);
        return Err(err);
    }
    Ok(import_id)
}

/// Single-pass EdgeTX ingestion for Phase 2:
/// 1. Pre-filter `source_files` via metadata (`edgetx:file:<name>:<size>`) and
///    ignored-model rules without reading file bytes over USB.
/// 2. Read each remaining candidate sequentially once into memory, check SHA-256
///    dedup (backfilling the metadata key if matched), parse in memory, and write
///    only newly discovered valid flight CSVs into `archive_dir`.
/// 3. Merge continuation logs and persist under [`PERSIST_LOCK`].
fn ingest_edgetx_and_persist(
    reporter: &mut ProgressReporter,
    archive_dir: &Path,
    source_files: &[PathBuf],
    include_already_imported: bool,
) -> Result<(), ImportError> {
    let plan = classify_edgetx_paths(reporter.conn(), source_files)?;

    let mut ignored_names: BTreeSet<String> = BTreeSet::new();
    for (_, model_name) in &plan.ignored_models {
        ignored_names.insert(model_name.clone());
    }
    let ignored_count = plan.ignored_models.len();

    let mut already_imported_flights: HashSet<i64> = HashSet::new();
    if !include_already_imported {
        for &(_, flight_id) in &plan.already_imported {
            already_imported_flights.insert(flight_id);
        }
    }

    let candidates = plan.candidate_paths(include_already_imported);
    let total = candidates.len() as i64;
    let mut skipped_files = plan.invalid_names.len();
    let mut flights: Vec<ParsedFlight> = Vec::new();

    fs::create_dir_all(archive_dir)?;

    for (i, source_path) in candidates.iter().enumerate() {
        let Some(filename) = source_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
        else {
            skipped_files += 1;
            continue;
        };
        reporter.report("parse", &format!("Reading {filename}"), i as i64 + 1, total)?;

        let raw_bytes = fs::read(source_path)?;
        let sha_fp = edgetx_fingerprint(&raw_bytes);
        let file_fp = edgetx_file_fingerprint(&filename, raw_bytes.len() as u64);

        if let Some(existing_flight_id) =
            db::imports::find_flight_id_by_fingerprint(reporter.conn(), &sha_fp)?
        {
            // Backfill the metadata key so future scans skip this file with 0 USB reads.
            db::imports::record_flight_source_fingerprint(
                reporter.conn(),
                existing_flight_id,
                &file_fp,
            )?;
            already_imported_flights.insert(existing_flight_id);
            continue;
        }

        match parse_edgetx_bytes(&filename, &raw_bytes) {
            Some(flight) => {
                fs::write(archive_dir.join(&filename), &raw_bytes)?;
                flights.push(flight);
            }
            None => skipped_files += 1,
        }
    }

    if skipped_files > 0 {
        reporter.warn(&format!(
            "{} file{} skipped: not an EdgeTX log or no usable flight",
            skipped_files,
            if skipped_files == 1 { "" } else { "s" }
        ))?;
    }

    let (merged, merged_count) = merge_continuation_logs(flights);
    if merged_count > 0 {
        reporter.warn(&format!(
            "{} continuation log{} merged into the preceding flight (motor restart on the same battery)",
            merged_count,
            if merged_count == 1 { "" } else { "s" }
        ))?;
    }

    let parsed = build_import(merged);
    if !parsed.flights.is_empty() {
        let _persist_guard = lock_persist_cancellable(reporter)?;
        persist_parsed_import(reporter, reporter.import_id(), &parsed)?;
    }

    if ignored_count > 0 {
        let names: Vec<&str> = ignored_names.iter().map(String::as_str).collect();
        reporter.warn(&format!(
            "{} flight{} skipped from ignored model{}: {}",
            ignored_count,
            if ignored_count == 1 { "" } else { "s" },
            if names.len() == 1 { "" } else { "s" },
            names.join(", ")
        ))?;
    }

    let pre_skipped_flights = already_imported_flights.len();
    if pre_skipped_flights > 0 {
        reporter.warn(&format!(
            "{} flight{} already imported — skipped",
            pre_skipped_flights,
            if pre_skipped_flights == 1 { "" } else { "s" }
        ))?;
    }

    Ok(())
}

/// Phase 2 of an EdgeTX import: pre-filter → single-pass sequential read & archive
/// → parse → persist, finishing or failing the row (the history table shows it
/// live). Opens its own connection and hands it to the reporter, so parse and
/// persist share one writer for the whole run and progress writes never fight over
/// the write lock. `cancel` is the run's stop token and `sink` the live-progress
/// channel (see [`run_pipeline`]).
pub fn run_edge_tx_pipeline(
    config: &Config,
    import_id: i64,
    source_files: &[PathBuf],
    include_already_imported: bool,
    cancel: Arc<AtomicBool>,
    sink: Option<ProgressSink>,
) -> Result<(), ImportError> {
    let mut conn = db::connect(&config.db_path)?;
    let record = db::imports::find(&mut conn, import_id)?
        .ok_or_else(|| ImportError::Pipeline(format!("Import {import_id} not found")))?;
    let dir = PathBuf::from(&record.raw_data_path);
    drop(conn);

    let conn = db::connect(&config.db_path)?;
    let mut reporter = ProgressReporter::new(conn, import_id, cancel);
    if let Some(sink) = sink {
        reporter = reporter.with_sink(sink);
    }
    match ingest_edgetx_and_persist(&mut reporter, &dir, source_files, include_already_imported) {
        Ok(()) => reporter.finish(),
        Err(ImportError::Cancelled) => {
            eprintln!("HeliLog: import {import_id} stopped by the user");
            Ok(())
        }
        Err(err) => {
            eprintln!("HeliLog: import {import_id} failed: {err}");
            if reporter.fail(&err.to_string()).is_err() {
                fail_row(&config.db_path, import_id, &err);
            }
            Err(err)
        }
    }
}

/// Phase 1 of a VBar Cloud import: create the `running` row (with the optional
/// description) and record its (initially empty) raw-files directory. The flights
/// are downloaded into it by [`run_vbar_pipeline`] — credentials live in memory
/// only, so they are *not* stored with the row. Returns the new import id; the UI
/// tracks it (and shows its pushed progress) from here on.
pub fn start_vbar_import(
    config: &Config,
    creds: &vbar::VbarCredentials,
    description: Option<&str>,
) -> Result<i64, ImportError> {
    if creds.username.trim().is_empty() || creds.password.is_empty() {
        return Err(ImportError::Pipeline(
            "vbar-cloud requires options.username and options.password".to_owned(),
        ));
    }
    let mut conn = db::connect(&config.db_path)?;
    let import_id = db::imports::create(&mut conn, FORMAT_VBAR, description)?;

    let dir = import_dir(config, import_id, FORMAT_VBAR);
    let setup: Result<(), ImportError> = (|| {
        fs::create_dir_all(&dir)?;
        let dir_str = dir.to_str().ok_or_else(|| {
            ImportError::Pipeline(format!(
                "import directory is not valid UTF-8: {}",
                dir.display()
            ))
        })?;
        db::imports::set_raw_data_path(&mut conn, import_id, dir_str).map_err(ImportError::Db)
    })();
    if let Err(err) = setup {
        eprintln!("HeliLog: import {import_id} failed: {err}");
        fail_row(&config.db_path, import_id, &err);
        return Err(err);
    }
    Ok(import_id)
}

/// Phase 2 of a VBar Cloud import: log in → download the cloud's flights and
/// battery logs → parse → persist, finishing or failing the row (the history table
/// shows it live). Credentials are held in memory for this call only. `cancel` is
/// the run's stop token and `sink` the live-progress channel (see [`run_pipeline`]).
pub fn run_vbar_pipeline(
    config: &Config,
    import_id: i64,
    creds: &vbar::VbarCredentials,
    cancel: Arc<AtomicBool>,
    sink: Option<ProgressSink>,
) -> Result<(), ImportError> {
    let mut conn = db::connect(&config.db_path)?;
    let record = db::imports::find(&mut conn, import_id)?
        .ok_or_else(|| ImportError::Pipeline(format!("Import {import_id} not found")))?;
    let format = record.format.clone();
    let dir = PathBuf::from(&record.raw_data_path);
    drop(conn);
    run_pipeline(config, import_id, &format, &dir, Some(creds), cancel, sink)
}

/// Re-run a previous import: reset the row to `running`, delete its linked
/// entities, and run the pipeline again on the saved raw files (the row keeps
/// its `raw_data_path`). VBar Cloud imports need their credentials again — they
/// were never stored, so the UI re-prompts for them (the web's re-import flow
/// does the same). `cancel` is the run's stop token and `sink` the live-progress
/// channel (see [`run_pipeline`]).
pub fn reimport(
    config: &Config,
    import_id: i64,
    creds: Option<&vbar::VbarCredentials>,
    cancel: Arc<AtomicBool>,
    sink: Option<ProgressSink>,
) -> Result<(), ImportError> {
    let mut conn = db::connect(&config.db_path)?;
    let record = db::imports::find(&mut conn, import_id)?
        .ok_or_else(|| ImportError::Pipeline(format!("Import {import_id} not found")))?;
    let format = record.format.clone();
    let raw_data_path = PathBuf::from(&record.raw_data_path);
    if is_vbar_format(&format) && creds.is_none() {
        return Err(ImportError::Pipeline(
            "VBar Cloud import requires credentials".to_owned(),
        ));
    }

    // Reset first, before touching any entity: the row must be `running` for
    // the whole re-run — the terminal writes (finish/fail) and the user's Stop
    // (cancel) only apply to a running row, and a failure between here and the
    // pipeline must be able to fail the row itself.
    if let Err(err) = db::imports::reset_for_reimport(&mut conn, import_id) {
        eprintln!("HeliLog: cannot reset import {import_id} for re-import: {err}");
        return Err(ImportError::Db(err));
    }
    let delete_result = {
        let _persist_guard = lock_persist();
        db::imports::delete_linked_entities(&mut conn, import_id).map_err(ImportError::Db)
    };
    if let Err(err) = delete_result {
        // The row is `running`, so the failure write applies; surface it and
        // stop before the pipeline.
        eprintln!("HeliLog: re-import {import_id} failed while deleting linked entities: {err}");
        let _ = db::imports::fail(&mut conn, import_id, &err.to_string());
        return Err(err);
    }
    drop(conn);

    run_pipeline(config, import_id, &format, &raw_data_path, creds, cancel, sink)
}

/// Delete an import: the row along with its flights → telemetry and unreferenced
/// models/batteries (preserving shared models/batteries and other imports'
/// flights) and, best effort, the raw-files directory.
pub fn delete_import(config: &Config, import_id: i64) -> Result<(), ImportError> {
    let mut conn = db::connect(&config.db_path)?;
    let record = db::imports::find(&mut conn, import_id)?
        .ok_or_else(|| ImportError::Pipeline(format!("Import {import_id} not found")))?;
    let _persist_guard = lock_persist();
    db::imports::delete(&mut conn, import_id)?;
    drop(_persist_guard);
    drop(conn);

    if !record.raw_data_path.is_empty() {
        // Best effort like the backend's `rmSync(…, { force: true })`: a missing
        // directory is fine, a leftover one is cosmetic — the row is already gone.
        match fs::remove_dir_all(&record.raw_data_path) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => {
                eprintln!(
                    "HeliLog: cannot remove raw import files {}: {err}",
                    record.raw_data_path
                );
            }
        }
    }
    Ok(())
}

/// Parse the manual form's date field: `YYYY-MM-DD` (local midnight, like the web's
/// `new Date(dateInput)`) or `YYYY-MM-DD HH:MM(:SS)`; radio-local wall time → the
/// db's UTC-naive storage (like the EdgeTX parser's timestamps). `None` when the
/// text does not validate.
pub fn parse_manual_date(input: &str) -> Option<NaiveDateTime> {
    let input = input.trim();
    let (date_part, time_part) = match input.split_once([' ', 'T']) {
        Some((date, time)) => (date, Some(time)),
        None => (input, None),
    };
    let date = NaiveDate::parse_from_str(date_part, "%Y-%m-%d").ok()?;
    let time = match time_part {
        Some(time) => NaiveTime::parse_from_str(time, "%H:%M:%S")
            .or_else(|_| NaiveTime::parse_from_str(time, "%H:%M"))
            .ok()?,
        None => NaiveTime::MIN,
    };
    Some(local_naive_to_utc(date.and_time(time)))
}

/// Log one flight by hand (the manual-entry form): match an existing model by
/// case-insensitive display name or active import alias, or create a new model
/// (registering its initial import alias), then insert the flight — no import row.
/// Returns the newly created flight's id.
pub fn create_manual_flight(
    config: &Config,
    model_name: &str,
    date: NaiveDateTime,
    duration_seconds: i64,
) -> Result<i64, ImportError> {
    let name = model_name.trim();
    if name.is_empty() {
        return Err(ImportError::Pipeline("Model name is required".to_owned()));
    }
    if duration_seconds <= 0 {
        return Err(ImportError::Pipeline("Duration must be positive".to_owned()));
    }

    let mut conn = db::connect(&config.db_path)?;
    let flight_id = conn
        .immediate_transaction::<i64, db::DbError, _>(|tx| {
            let existing: Vec<(i64, String)> = model::table
                .select((model::id, model::name))
                .load::<(i64, String)>(tx)?;
            let name_lower = name.to_lowercase();
            let model_id = if let Some((id, _)) = existing
                .iter()
                .find(|(_, existing_name)| existing_name.to_lowercase() == name_lower)
            {
                *id
            } else if let Some(id) = db::import_rules::find_target_model_id(tx, name)? {
                id
            } else {
                let now = Utc::now().naive_utc();
                let id = diesel::insert_into(model::table)
                    .values((
                        model::name.eq(name),
                        model::created_at.eq(now),
                        model::updated_at.eq(now),
                    ))
                    .returning(model::id)
                    .get_result::<i64>(tx)?;
                db::import_rules::ensure_alias_tx(tx, id, name)?;
                id
            };

            let now = Utc::now().naive_utc();
            let flight_id: i64 = diesel::insert_into(flight::table)
                .values((
                    flight::model_id.eq(model_id),
                    flight::date.eq(date),
                    flight::duration.eq(duration_seconds),
                    flight::created_at.eq(now),
                    flight::updated_at.eq(now),
                ))
                .returning(flight::id)
                .get_result(tx)?;
            Ok(flight_id)
        })
        .map_err(ImportError::Db)?;
    Ok(flight_id)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::imports::ImportStatus;
    use std::sync::atomic::AtomicU32;

    static TEST_COUNTER: AtomicU32 = AtomicU32::new(0);

    struct TestWorkspace {
        dir: PathBuf,
        config: Config,
    }

    impl TestWorkspace {
        fn new(name: &str) -> Self {
            let serial = TEST_COUNTER.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let dir = std::env::temp_dir().join(format!(
                "helilog-service-test-{name}-{}-{serial}",
                std::process::id()
            ));
            fs::create_dir_all(&dir).expect("create test workspace");
            let config = Config::for_data_dir(dir.clone());
            let _conn = db::open(&config.db_path).expect("open migrated db");
            Self { dir, config }
        }
    }

    impl Drop for TestWorkspace {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    fn edgetx_fixture(file: &str) -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("src/import/testdata/edgetx")
            .join(file)
    }

    /// Two EdgeTX imports sharing a model (`Merge Heli`): re-importing the first
    /// import (which created the model) must not delete the shared model or the
    /// second import's flights and telemetry; deleting the first import afterwards
    /// must also preserve the shared model and the second import's flight.
    #[test]
    fn reimport_and_delete_preserve_other_imports_sharing_models() {
        let ws = TestWorkspace::new("shared-models");
        let no_cancel = || Arc::new(AtomicBool::new(false));

        // Import 1 creates `Merge Heli` (shared) and `Oxy5` (exclusive).
        let files1 = [
            edgetx_fixture("Merge Heli-2026-09-05-105941.csv"),
            edgetx_fixture("Oxy5-2026-08-15-142457.csv"),
        ];
        let imp1 = start_edge_tx_import(&ws.config, &files1).expect("start imp1");
        run_edge_tx_pipeline(&ws.config, imp1, &files1, false, no_cancel(), None).expect("run imp1");

        // Import 2 adds another flight for the same `Merge Heli` model.
        let files2 = [edgetx_fixture("Merge Heli-2026-09-05-110124.csv")];
        let imp2 = start_edge_tx_import(&ws.config, &files2).expect("start imp2");
        run_edge_tx_pipeline(&ws.config, imp2, &files2, false, no_cancel(), None).expect("run imp2");

        let mut conn = db::connect(&ws.config.db_path).expect("connect");
        let imp2_flight_before: (i64, i64) = flight::table
            .filter(flight::import_id.eq(imp2))
            .select((flight::id, flight::model_id))
            .first(&mut conn)
            .expect("imp2 flight exists before reimport");
        let imp2_telemetry_before: i64 = crate::db::schema::flight_telemetry_point::table
            .filter(crate::db::schema::flight_telemetry_point::flight_id.eq(imp2_flight_before.0))
            .count()
            .get_result(&mut conn)
            .expect("count imp2 telemetry");
        assert!(imp2_telemetry_before > 0);
        drop(conn);

        // Re-import Import 1: Import 2's flight, telemetry, and shared model must survive.
        reimport(&ws.config, imp1, None, no_cancel(), None).expect("reimport imp1");

        let mut conn = db::connect(&ws.config.db_path).expect("connect after reimport");
        let rec1 = db::imports::find(&mut conn, imp1)
            .expect("find imp1")
            .expect("imp1 exists");
        let rec2 = db::imports::find(&mut conn, imp2)
            .expect("find imp2")
            .expect("imp2 exists");
        assert_eq!(rec1.status, ImportStatus::Complete);
        assert_eq!(rec1.counts.flights, 2);
        assert_eq!(rec1.counts.models, 2);
        assert_eq!(rec2.status, ImportStatus::Complete);
        assert_eq!(rec2.counts.flights, 1, "imp2 flight must not be deleted on imp1 reimport");
        assert_eq!(rec2.counts.models, 0);

        let imp2_flight_after: (i64, i64) = flight::table
            .filter(flight::import_id.eq(imp2))
            .select((flight::id, flight::model_id))
            .first(&mut conn)
            .expect("imp2 flight exists after reimport");
        assert_eq!(imp2_flight_after, imp2_flight_before, "imp2 flight and model_id untouched");

        let imp2_telemetry_after: i64 = crate::db::schema::flight_telemetry_point::table
            .filter(crate::db::schema::flight_telemetry_point::flight_id.eq(imp2_flight_after.0))
            .count()
            .get_result(&mut conn)
            .expect("count imp2 telemetry after");
        assert_eq!(imp2_telemetry_after, imp2_telemetry_before);

        let total_models: i64 = model::table.count().get_result(&mut conn).expect("count models");
        let total_flights: i64 = flight::table.count().get_result(&mut conn).expect("count flights");
        assert_eq!(total_models, 2);
        assert_eq!(total_flights, 3);
        drop(conn);

        // Deleting Import 1 must also keep the shared model and Import 2's flight intact.
        delete_import(&ws.config, imp1).expect("delete imp1");

        let mut conn = db::connect(&ws.config.db_path).expect("connect after delete");
        let rec2 = db::imports::find(&mut conn, imp2)
            .expect("find imp2")
            .expect("imp2 exists");
        assert_eq!(rec2.counts.flights, 1);
        assert_eq!(rec2.counts.models, 1, "shared model ownership transferred to imp2");
        let total_models: i64 = model::table.count().get_result(&mut conn).expect("count models");
        let total_flights: i64 = flight::table.count().get_result(&mut conn).expect("count flights");
        assert_eq!(total_models, 1);
        assert_eq!(total_flights, 1);
    }

    /// Two EdgeTX pipelines running concurrently on overlapping models must both
    /// succeed without SQLite lock errors or duplicate models/flights.
    #[test]
    fn parallel_edgetx_pipelines_serialize_persist_without_duplicates() {
        let ws = TestWorkspace::new("parallel-edgetx");

        let files1 = vec![
            edgetx_fixture("Merge Heli-2026-09-05-105941.csv"),
            edgetx_fixture("Oxy5-2026-08-15-142457.csv"),
        ];
        let files2 = vec![
            edgetx_fixture("Merge Heli-2026-09-05-110124.csv"),
            edgetx_fixture("Logo700-2026-08-29-152349.csv"),
        ];
        let imp1 = start_edge_tx_import(&ws.config, &files1).expect("start imp1");
        let imp2 = start_edge_tx_import(&ws.config, &files2).expect("start imp2");

        let cfg1 = ws.config.clone();
        let cfg2 = ws.config.clone();
        let h1 = std::thread::spawn(move || {
            run_edge_tx_pipeline(&cfg1, imp1, &files1, false, Arc::new(AtomicBool::new(false)), None)
        });
        let h2 = std::thread::spawn(move || {
            run_edge_tx_pipeline(&cfg2, imp2, &files2, false, Arc::new(AtomicBool::new(false)), None)
        });

        h1.join().expect("thread 1").expect("imp1 succeeds");
        h2.join().expect("thread 2").expect("imp2 succeeds");

        let mut conn = db::connect(&ws.config.db_path).expect("connect");
        let rec1 = db::imports::find(&mut conn, imp1).expect("find 1").expect("row 1");
        let rec2 = db::imports::find(&mut conn, imp2).expect("find 2").expect("row 2");
        assert_eq!(rec1.status, ImportStatus::Complete);
        assert_eq!(rec2.status, ImportStatus::Complete);

        // `Merge Heli` is shared across both imports and must only be created once.
        let total_models: i64 = model::table.count().get_result(&mut conn).expect("count models");
        let total_flights: i64 = flight::table.count().get_result(&mut conn).expect("count flights");
        assert_eq!(total_models, 3);
        assert_eq!(total_flights, 4);
    }

    /// Full user cleanup workflow:
    /// 1. Import EdgeTX folder (GOOSKY S2, Oxy5, Logo700, Merge Heli continuation pair).
    /// 2. Rename GOOSKY S2 -> "Goosky S2 Max (Main)" (different normalized key).
    /// 3. Delete Oxy5 and transfer its flights + aliases to Goosky S2 Max.
    /// 4. Delete Logo700 and its flights (default ignore).
    /// 5. Reassign Merge Heli's flight to Goosky S2 Max.
    /// 6. Re-import the entire EdgeTX folder again (plus re-importing just the second
    ///    continuation CSV on its own) -> zero recreated models, zero duplicate flights!
    #[test]
    fn cleanup_survives_edgetx_folder_reimport_and_continuation_reimport() {
        use crate::db::{flights, import_rules, models};

        let ws = TestWorkspace::new("cleanup-survives-reimport");
        let no_cancel = || Arc::new(AtomicBool::new(false));

        let all_files = vec![
            edgetx_fixture("GOOSKY S2-2026-08-18-113158.csv"),
            edgetx_fixture("Oxy5-2026-08-15-142457.csv"),
            edgetx_fixture("Logo700-2026-08-29-152349.csv"),
            edgetx_fixture("Merge Heli-2026-09-05-105941.csv"),
            edgetx_fixture("Merge Heli-2026-09-05-110124.csv"),
        ];

        // 1. Initial folder import: 4 models, 4 flights (Merge Heli pair auto-merged).
        let imp1 = start_edge_tx_import(&ws.config, &all_files).expect("start imp1");
        run_edge_tx_pipeline(&ws.config, imp1, &all_files, false, no_cancel(), None).expect("run imp1");

        let mut conn = db::connect(&ws.config.db_path).expect("connect");
        let all_models = models::find_all(&mut conn).expect("find_all");
        let id_of = |name: &str| {
            all_models
                .iter()
                .find(|m| m.name == name)
                .unwrap_or_else(|| panic!("model {name} missing"))
                .id
        };
        let s2_id = id_of("GOOSKY S2");
        let oxy5_id = id_of("Oxy5");
        let logo700_id = id_of("Logo700");
        let merge_id = id_of("Merge Heli");

        // 2. Rename GOOSKY S2 -> custom display name.
        models::rename(&mut conn, s2_id, "Goosky S2 Max (Main)").expect("rename s2");

        // 3. Delete Oxy5 and transfer flights + alias to Goosky S2 Max.
        models::delete(
            &mut conn,
            oxy5_id,
            models::DeleteModelFlightsAction::TransferTo {
                target_model_id: s2_id,
                transfer_aliases: true,
            },
        )
        .expect("transfer oxy5");

        // 4. Delete Logo700 + its flights (default ignore).
        models::delete(
            &mut conn,
            logo700_id,
            models::DeleteModelFlightsAction::DeleteFlights { ignore_aliases: true },
        )
        .expect("ignore logo700");

        // 5. Reassign Merge Heli's single flight to Goosky S2 Max (leaving Merge Heli alive).
        let merge_flights = flights::find_by_model(&mut conn, merge_id).expect("merge flights");
        assert_eq!(merge_flights.len(), 1);
        flights::reassign_model(&mut conn, merge_flights[0].id, s2_id).expect("reassign flight");

        assert_eq!(models::find_all(&mut conn).unwrap().len(), 2);
        assert_eq!(flights::find_by_model(&mut conn, s2_id).unwrap().len(), 3);
        assert_eq!(flights::find_by_model(&mut conn, merge_id).unwrap().len(), 0);
        drop(conn);

        // 6a. Re-import the exact same EdgeTX folder!
        let imp2 = start_edge_tx_import(&ws.config, &all_files).expect("start imp2");
        run_edge_tx_pipeline(&ws.config, imp2, &all_files, false, no_cancel(), None).expect("run imp2");

        let mut conn = db::connect(&ws.config.db_path).expect("connect after imp2");
        assert_eq!(models::find_all(&mut conn).unwrap().len(), 2, "no models recreated");
        assert_eq!(
            flights::find_by_model(&mut conn, s2_id).unwrap().len(),
            3,
            "all 3 flights remain on Goosky S2 Max with zero duplicates"
        );
        assert_eq!(
            flights::find_by_model(&mut conn, merge_id).unwrap().len(),
            0,
            "reassigned flight not recreated on Merge Heli"
        );
        let rec2 = db::imports::find(&mut conn, imp2).unwrap().unwrap();
        assert_eq!(rec2.counts.flights, 0);
        assert_eq!(rec2.counts.models, 0);
        let warnings2 = crate::import::types::parse_warnings(rec2.warnings.as_deref());
        assert!(warnings2.iter().any(|w| w.contains("ignored model: Logo700")));
        assert!(warnings2.iter().any(|w| w.contains("3 flights already imported")));
        drop(conn);

        // 6b. Even importing ONLY the second continuation CSV alone is caught by its
        // constituent metadata / SHA-256 fingerprint!
        let single_cont = [edgetx_fixture("Merge Heli-2026-09-05-110124.csv")];
        let imp3 = start_edge_tx_import(&ws.config, &single_cont).expect("start imp3");
        run_edge_tx_pipeline(&ws.config, imp3, &single_cont, false, no_cancel(), None)
            .expect("run imp3");
        let mut conn = db::connect(&ws.config.db_path).expect("connect after imp3");
        assert_eq!(flights::find_by_model(&mut conn, s2_id).unwrap().len(), 3);
        assert_eq!(flights::find_by_model(&mut conn, merge_id).unwrap().len(), 0);

        // 7. Un-ignoring Logo700 allows importing it again!
        let logo_rule = import_rules::list_all(&mut conn)
            .unwrap()
            .into_iter()
            .find(|r| r.source_key == "logo700" && r.target_model_id.is_none())
            .expect("logo700 ignore rule exists");
        import_rules::remove_rule(&mut conn, logo_rule.id).expect("un-ignore logo700");
        drop(conn);

        let logo_only = [edgetx_fixture("Logo700-2026-08-29-152349.csv")];
        let imp4 = start_edge_tx_import(&ws.config, &logo_only).expect("start imp4");
        run_edge_tx_pipeline(&ws.config, imp4, &logo_only, false, no_cancel(), None)
            .expect("run imp4");
        let mut conn = db::connect(&ws.config.db_path).expect("connect after imp4");
        assert_eq!(models::find_all(&mut conn).unwrap().len(), 3);
        let rec4 = db::imports::find(&mut conn, imp4).unwrap().unwrap();
        assert_eq!(rec4.counts.flights, 1);
    }

    /// Manually merging two flights preserves both source fingerprints on the
    /// surviving flight so re-importing both CSVs creates zero duplicates.
    #[test]
    fn manual_flight_merge_preserves_fingerprints_on_reimport() {
        use crate::db::{flights, models};

        let ws = TestWorkspace::new("manual-merge-fingerprints");
        let no_cancel = || Arc::new(AtomicBool::new(false));

        // Import the two Merge Heli files in separate imports so they are NOT
        // auto-merged during parsing.
        let f1 = edgetx_fixture("Merge Heli-2026-09-05-105941.csv");
        let f2 = edgetx_fixture("Merge Heli-2026-09-05-110124.csv");
        let imp1 = start_edge_tx_import(&ws.config, std::slice::from_ref(&f1)).expect("imp1");
        run_edge_tx_pipeline(&ws.config, imp1, std::slice::from_ref(&f1), false, no_cancel(), None)
            .expect("run imp1");
        let imp2 = start_edge_tx_import(&ws.config, std::slice::from_ref(&f2)).expect("imp2");
        run_edge_tx_pipeline(&ws.config, imp2, std::slice::from_ref(&f2), false, no_cancel(), None)
            .expect("run imp2");

        let mut conn = db::connect(&ws.config.db_path).expect("connect");
        let model_id = models::find_all(&mut conn).unwrap()[0].id;
        let model_flights = flights::find_by_model(&mut conn, model_id).unwrap();
        assert_eq!(model_flights.len(), 2);
        let ids: Vec<i64> = model_flights.iter().map(|f| f.id).collect();
        flights::merge_flights(&mut conn, &ids).expect("manual merge");
        assert_eq!(flights::find_by_model(&mut conn, model_id).unwrap().len(), 1);
        drop(conn);

        // Re-importing the absorbed second CSV (or both CSVs) creates 0 duplicates.
        let imp3 = start_edge_tx_import(&ws.config, std::slice::from_ref(&f2)).expect("imp3");
        run_edge_tx_pipeline(&ws.config, imp3, std::slice::from_ref(&f2), false, no_cancel(), None)
            .expect("run imp3");
        let mut conn = db::connect(&ws.config.db_path).expect("connect after imp3");
        assert_eq!(flights::find_by_model(&mut conn, model_id).unwrap().len(), 1);
        let rec3 = db::imports::find(&mut conn, imp3).unwrap().unwrap();
        assert_eq!(rec3.counts.flights, 0);
    }

    /// Incremental EdgeTX import archives ONLY new valid flight CSVs locally,
    /// skips already-imported / ignored / short bench logs without duplicating
    /// them on SSD, catches renamed duplicates via SHA-256, and backfills
    /// legacy imports on startup.
    #[test]
    fn incremental_edgetx_skips_copies_handles_size_change_and_backfills_legacy() {
        let ws = TestWorkspace::new("incremental-edgetx");
        let no_cancel = || Arc::new(AtomicBool::new(false));

        let s2 = edgetx_fixture("GOOSKY S2-2026-08-18-113158.csv");
        let oxy5 = edgetx_fixture("Oxy5-2026-08-15-142457.csv");
        let bench = edgetx_fixture("GOOSKY S2-2026-08-14-173130.csv");

        // 1. Initial import with 1 real flight + 1 short bench log.
        let batch1 = vec![s2.clone(), bench.clone()];
        let imp1 = start_edge_tx_import(&ws.config, &batch1).expect("imp1");
        run_edge_tx_pipeline(&ws.config, imp1, &batch1, false, no_cancel(), None)
            .expect("run imp1");

        // Only the valid flight CSV was archived locally (not the skipped bench CSV).
        let dir1 = import_dir(&ws.config, imp1, FORMAT_EDGETX);
        assert!(dir1.join("GOOSKY S2-2026-08-18-113158.csv").exists());
        assert!(!dir1.join("GOOSKY S2-2026-08-14-173130.csv").exists());

        // 2. Pre-flight scan of [s2, oxy5, bench]: s2 is already imported, oxy5 & bench are new.
        let mut conn = db::connect(&ws.config.db_path).expect("connect");
        let plan = classify_edgetx_paths(&mut conn, &[s2.clone(), oxy5.clone(), bench.clone()])
            .expect("classify");
        assert_eq!(plan.already_imported.len(), 1);
        assert_eq!(plan.already_imported[0].0, s2);
        assert_eq!(plan.new_files, vec![bench.clone(), oxy5.clone()]);

        // 3. Second import of [s2, oxy5]: only oxy5 is archived into imp2's directory!
        let batch2 = vec![s2.clone(), oxy5.clone()];
        let imp2 = start_edge_tx_import(&ws.config, &batch2).expect("imp2");
        run_edge_tx_pipeline(&ws.config, imp2, &batch2, false, no_cancel(), None)
            .expect("run imp2");
        let dir2 = import_dir(&ws.config, imp2, FORMAT_EDGETX);
        assert!(!dir2.join("GOOSKY S2-2026-08-18-113158.csv").exists(), "already-imported file must not be re-copied");
        assert!(dir2.join("Oxy5-2026-08-15-142457.csv").exists(), "new flight archived");

        // 4. Renamed copy of s2 (different filename, identical bytes): pre-flight treats as new,
        //    Phase 2 catches via SHA-256, backfills metadata key, and does NOT archive a duplicate.
        let renamed_path = ws.dir.join("GOOSKY S2-2026-08-18-113159.csv");
        fs::copy(&s2, &renamed_path).expect("copy renamed");
        let imp3 = start_edge_tx_import(&ws.config, std::slice::from_ref(&renamed_path)).expect("imp3");
        run_edge_tx_pipeline(&ws.config, imp3, std::slice::from_ref(&renamed_path), false, no_cancel(), None)
            .expect("run imp3");
        let dir3 = import_dir(&ws.config, imp3, FORMAT_EDGETX);
        assert!(!dir3.join("GOOSKY S2-2026-08-18-113159.csv").exists(), "renamed duplicate not archived");
        let plan_after_rename =
            classify_edgetx_paths(&mut conn, std::slice::from_ref(&renamed_path)).expect("classify renamed");
        assert_eq!(plan_after_rename.already_imported.len(), 1, "metadata key backfilled for renamed file");

        // 5. Modified file size invalidates metadata match so the file is treated as new.
        let mut modified_bytes = fs::read(&renamed_path).expect("read renamed");
        modified_bytes.push(b'\n');
        fs::write(&renamed_path, modified_bytes).expect("grow renamed");
        let plan_after_grow =
            classify_edgetx_paths(&mut conn, std::slice::from_ref(&renamed_path)).expect("classify grown");
        assert_eq!(plan_after_grow.new_files.len(), 1, "changed byte size triggers re-check");

        // 6. Startup backfill: strip all `edgetx:file:%` keys to simulate a pre-upgrade DB,
        //    then verify backfill restores them from local `imports/*_edgetx/` once.
        diesel::sql_query("DELETE FROM flight_source WHERE fingerprint LIKE 'edgetx:file:%'")
            .execute(&mut conn)
            .expect("strip file fps");
        assert!(db::imports::has_edgetx_sha_without_file_metadata(&mut conn).unwrap());
        let backfilled = backfill_edgetx_file_metadata(&ws.config, &mut conn).expect("backfill");
        assert_eq!(backfilled, 2, "backfilled both s2 and oxy5");
        assert!(!db::imports::has_edgetx_sha_without_file_metadata(&mut conn).unwrap());
        assert_eq!(backfill_edgetx_file_metadata(&ws.config, &mut conn).expect("idempotent"), 0);

        // 7. Deleting imp2 cascades its flight_source keys so oxy5 becomes new again.
        drop(conn);
        delete_import(&ws.config, imp2).expect("delete imp2");
        let mut conn = db::connect(&ws.config.db_path).expect("reconnect");
        let plan_after_delete = classify_edgetx_paths(&mut conn, &[s2, oxy5.clone()]).expect("classify after delete");
        assert_eq!(plan_after_delete.already_imported.len(), 1);
        assert_eq!(plan_after_delete.new_files, vec![oxy5]);
    }
}
