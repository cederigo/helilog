//! EdgeTX radio telemetry log import parser — Rust port of
//! `apps/backend/src/import/parsers/edgetx.ts`.
//!
//! EdgeTX writes one CSV per radio session to the SD card. The filename encodes the
//! model name and start time: `<MODEL NAME>-YYYY-MM-DD-HHMMSS.csv`.
//!
//! The header row lists column names; the available columns vary between files and
//! firmware versions, so every column is looked up by name. Data rows are logged
//! roughly once per second with millisecond-precision timestamps.
//!
//! Column → [`ParsedTelemetryPoint`] mapping:
//!   `Hspd(rpm)`         → headspeed
//!   `Curr(A)`           → current
//!   `Vbat(V)` / `RxBt(V)` → voltage (pack voltage; the column name depends on the sensor)
//!   `Capa(mAh)`         → charge_used (cumulative)
//!   `Tesc(°C)`          → temp (ESC temperature)
//!   (no PWM channel)    → pwm is always 0
//!
//! One file yields at most one flight. Flight detection:
//!   1. If the rotor spun (or the ESC drew current) for at least [`MIN_FLIGHT_SECONDS`],
//!      that is a flight and duration = the spinning time. Aggregate metrics (min
//!      voltage, max current/power/rpm, charge used) come from the telemetry.
//!   2. Otherwise, if the session ran for at least [`FALLBACK_MIN_SECONDS`], treat it as
//!      a flight whose ESC telemetry link was down: duration = the full session span,
//!      no telemetry points, no aggregate metrics.
//!   3. Otherwise the file is skipped (brief link tests, short bench sessions).

use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use chrono::{DateTime, NaiveDate, NaiveDateTime, NaiveTime};
use diesel::sqlite::SqliteConnection;

use super::fingerprint::{edgetx_file_fingerprint, edgetx_fingerprint};
use super::metrics::{
    ContinuationNext, ContinuationPrev, count_spin_seconds, is_continuation_flight,
    summarize_telemetry,
};
use super::progress::ProgressReporter;
use super::types::{ParsedFlight, ParsedImport, ParsedModel, ParsedTelemetryPoint, local_naive_to_utc};
use super::ImportError;
use crate::db::{self, DbError};

// Minimum spinning time for an ESC-telemetry flight (seconds).
const MIN_FLIGHT_SECONDS: i64 = 5;
// Minimum session span for a flight with no usable ESC telemetry (seconds).
const FALLBACK_MIN_SECONDS: i64 = 60;

/// The model name encoded in an EdgeTX log filename, or `None` when the filename
/// does not match `<name>-YYYY-MM-DD-HHMMSS.csv` (case-insensitive `.csv`).
///
/// The timestamp suffix is fixed-width, so the split point is unambiguous: the name
/// is everything before the last `-` that starts a `YYYY-MM-DD-HHMMSS` run. (The
/// original regex `^(.+)-\d{4}-\d{2}-\d{2}-\d{6}\.csv$` always splits there too.)
pub fn parse_model_name(filename: &str) -> Option<String> {
    if !lower_ends_with(filename, ".csv") {
        return None;
    }
    let stem = &filename[..filename.len() - 4];
    // name (≥1 char) + `-` + `YYYY-MM-DD-HHMMSS` (17 chars).
    if stem.len() < 19 {
        return None;
    }
    let (name, suffix) = stem.split_at(stem.len() - 18);
    if !suffix.starts_with('-') {
        return None;
    }
    if !is_timestamp(&suffix[1..]) {
        return None;
    }
    let name = name.trim();
    if name.is_empty() {
        None
    } else {
        Some(name.to_owned())
    }
}

fn lower_ends_with(value: &str, suffix: &str) -> bool {
    let value = value.to_ascii_lowercase();
    value.ends_with(suffix)
}

/// `YYYY-MM-DD-HHMMSS` — 17 chars, digits in the right places, dashes between runs.
fn is_timestamp(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 17 {
        return false;
    }
    let digit = |i: usize| bytes[i].is_ascii_digit();
    (0..4).all(&digit)
        && bytes[4] == b'-'
        && (5..7).all(&digit)
        && bytes[7] == b'-'
        && (8..10).all(&digit)
        && bytes[10] == b'-'
        && (11..17).all(digit)
}

/// Parse one EdgeTX CSV's content into a flight, or `None` when the file is not a
/// usable log (bad name, missing Date/Time columns, no rows, or a session too short).
pub fn parse_edgetx_file(filename: &str, content: &str) -> Option<ParsedFlight> {
    let model_name = parse_model_name(filename)?;

    let lines: Vec<&str> = content
        .split(['\r', '\n'])
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    if lines.len() < 2 {
        return None;
    }

    let header: Vec<&str> = lines[0].split(',').map(str::trim).collect();
    let column = |name: &str| header.iter().position(|cell| *cell == name);
    let date_idx = column("Date")?;
    let time_idx = column("Time")?;

    let rpm_idx = column("Hspd(rpm)");
    let current_idx = column("Curr(A)");
    let voltage_idx = column("Vbat(V)").or_else(|| column("RxBt(V)"));
    let charge_idx = column("Capa(mAh)");
    let temp_idx = column("Tesc(°C)");

    // Bucket rows by whole second and average within each bucket (rows are ~1 Hz, but
    // some firmware logs faster). Missing columns read as 0.
    let mut buckets: BTreeMap<i64, Vec<ParsedTelemetryPoint>> = BTreeMap::new();
    for line in &lines[1..] {
        let cells: Vec<&str> = line.split(',').map(str::trim).collect();
        let Some(timestamp) = parse_timestamp(
            cells.get(date_idx).copied().unwrap_or(""),
            cells.get(time_idx).copied().unwrap_or(""),
        ) else {
            continue;
        };
        let cell = |idx: Option<usize>| -> f64 {
            idx.and_then(|i| cells.get(i).copied())
                .and_then(|value| value.parse::<f64>().ok())
                .unwrap_or(0.0)
        };
        let point = ParsedTelemetryPoint {
            timestamp,
            current: cell(current_idx),
            voltage: cell(voltage_idx),
            charge_used: cell(charge_idx),
            headspeed: js_round(cell(rpm_idx)) as i64,
            pwm: 0,
            temp: cell(temp_idx),
        };
        let key = timestamp.and_utc().timestamp_millis().div_euclid(1000) * 1000;
        buckets.entry(key).or_default().push(point);
    }

    // BTreeMap iterates in key order: buckets come out timestamp-ascending.
    let telemetry: Vec<ParsedTelemetryPoint> = buckets
        .into_iter()
        .map(|(key, points)| {
            let count = points.len() as f64;
            let avg = |pick: fn(&ParsedTelemetryPoint) -> f64| -> f64 {
                let sum: f64 = points.iter().map(&pick).sum();
                js_round(sum / count * 10.0) / 10.0
            };
            let rpm_sum: i64 = points.iter().map(|point| point.headspeed).sum();
            ParsedTelemetryPoint {
                timestamp: DateTime::from_timestamp_millis(key)
                    .expect("bucket key comes from a valid timestamp")
                    .naive_utc(),
                current: avg(|point| point.current),
                voltage: avg(|point| point.voltage),
                charge_used: avg(|point| point.charge_used),
                headspeed: js_round(rpm_sum as f64 / count) as i64,
                pwm: 0,
                temp: avg(|point| point.temp),
            }
        })
        .collect();

    if telemetry.is_empty() {
        return None;
    }

    let spin_seconds = count_spin_seconds(&telemetry);
    let span_seconds = (telemetry[telemetry.len() - 1].timestamp - telemetry[0].timestamp)
        .num_seconds();

    let esc_based = spin_seconds >= MIN_FLIGHT_SECONDS;
    if !esc_based && span_seconds < FALLBACK_MIN_SECONDS {
        return None;
    }

    let mut flight = ParsedFlight {
        date: telemetry[0].timestamp,
        duration: if esc_based { spin_seconds } else { span_seconds },
        model_name,
        min_voltage: None,
        max_current: None,
        max_power: None,
        max_rpm: None,
        charge_used: None,
        telemetry: if esc_based { telemetry } else { Vec::new() },
        battery_name: None,
        source_id: None,
        fingerprints: vec![edgetx_fingerprint(content.as_bytes())],
    };

    if esc_based {
        let summary = summarize_telemetry(&flight.telemetry);
        // Summary fields only apply where the source column existed (and the data
        // supports the metric); absent columns keep the flight's field `None`.
        if summary.min_voltage.is_some() {
            flight.min_voltage = summary.min_voltage;
        }
        if current_idx.is_some() {
            flight.max_current = summary.max_current;
            flight.max_power = summary.max_power;
        }
        if rpm_idx.is_some() {
            flight.max_rpm = summary.max_rpm;
        }
        if charge_idx.is_some() {
            flight.charge_used = summary.charge_used;
        }
    }

    Some(flight)
}

/// CSV timestamp → UTC naive. The CSV holds the radio's wall-clock time
/// ("2026-08-29", "15:13:04.440"); the db stores UTC, so convert like the
/// web's local `new Date(\`${date}T${time}\`)` plus Prisma UTC storage would.
fn parse_timestamp(date_str: &str, time_str: &str) -> Option<NaiveDateTime> {
    let date = NaiveDate::parse_from_str(date_str, "%Y-%m-%d").ok()?;
    let time = NaiveTime::parse_from_str(time_str, "%H:%M:%S%.f").ok()?;
    Some(local_naive_to_utc(date.and_time(time)))
}

/// JS `Math.round`: halves round toward +∞ (Rust's `.round()` differs for negatives).
fn js_round(value: f64) -> f64 {
    (value + 0.5).floor()
}

/// Would `next` be a continuation of `prev` — the same battery, flown again after a
/// brief motor-off pause rather than a fresh flight?
fn is_continuation_log(prev: &ParsedFlight, next: &ParsedFlight) -> bool {
    if prev.model_name != next.model_name {
        return false;
    }
    if prev.telemetry.is_empty() || next.telemetry.is_empty() {
        return false;
    }
    is_continuation_flight(
        ContinuationPrev {
            end_ms: prev.telemetry[prev.telemetry.len() - 1]
                .timestamp
                .and_utc()
                .timestamp_millis(),
            charge_used: prev.charge_used,
        },
        ContinuationNext {
            start_ms: next.telemetry[0].timestamp.and_utc().timestamp_millis(),
            charge_used: next.telemetry[0].charge_used,
        },
    )
}

/// Merge two continuation logs into one flight: telemetry concatenated, duration =
/// spinning time over the whole merged set, summary fields re-aggregated (kept only
/// where one of the two had reported the field).
fn merge_two_flights(prev: &ParsedFlight, next: &ParsedFlight) -> ParsedFlight {
    let telemetry: Vec<ParsedTelemetryPoint> = prev
        .telemetry
        .iter()
        .chain(next.telemetry.iter())
        .cloned()
        .collect();
    let summary = summarize_telemetry(&telemetry);
    let mut fingerprints = prev.fingerprints.clone();
    for fp in &next.fingerprints {
        if !fingerprints.contains(fp) {
            fingerprints.push(fp.clone());
        }
    }
    let mut merged = ParsedFlight {
        date: prev.date,
        duration: count_spin_seconds(&telemetry),
        model_name: prev.model_name.clone(),
        min_voltage: None,
        max_current: None,
        max_power: None,
        max_rpm: None,
        charge_used: None,
        telemetry,
        battery_name: prev
            .battery_name
            .clone()
            .or_else(|| next.battery_name.clone()),
        source_id: prev.source_id.clone().or_else(|| next.source_id.clone()),
        fingerprints,
    };
    if (prev.min_voltage.is_some() || next.min_voltage.is_some()) && summary.min_voltage.is_some() {
        merged.min_voltage = summary.min_voltage;
    }
    if prev.max_current.is_some() || next.max_current.is_some() {
        merged.max_current = summary.max_current;
        merged.max_power = summary.max_power;
    }
    if prev.max_rpm.is_some() || next.max_rpm.is_some() {
        merged.max_rpm = summary.max_rpm;
    }
    if prev.charge_used.is_some() || next.charge_used.is_some() {
        merged.charge_used = summary.charge_used;
    }
    merged
}

/// Fold consecutive continuation logs into single flights. Flights are sorted by
/// start time first (stable, matching the JS sort). Returns the merged flights and
/// how many logs were folded away.
pub fn merge_continuation_logs(flights: Vec<ParsedFlight>) -> (Vec<ParsedFlight>, usize) {
    let mut sorted = flights;
    sorted.sort_by_key(|flight| flight.date);
    let mut result: Vec<ParsedFlight> = Vec::new();
    let mut merged_count = 0;
    for flight in sorted {
        // Check the continuation predicate in a statement of its own so the borrow
        // from `result.last()` ends before we mutate `result` below.
        let is_continuation = result
            .last()
            .is_some_and(|prev| is_continuation_log(prev, &flight));
        if is_continuation {
            let prev = result.last().expect("continuation checked above");
            let merged = merge_two_flights(prev, &flight);
            let last = result.len() - 1;
            result[last] = merged;
            merged_count += 1;
        } else {
            result.push(flight);
        }
    }
    (result, merged_count)
}

/// Every `*.csv` file in `dir` (case-insensitive extension), sorted for a
/// deterministic read order.
fn list_csv_files(dir: &Path) -> Result<Vec<String>, ImportError> {
    let mut names: Vec<String> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| {
            name.len() >= 4 && name[name.len() - 4..].eq_ignore_ascii_case(".csv")
        })
        .collect();
    names.sort();
    Ok(names)
}

/// Parse raw EdgeTX CSV bytes into a flight, attaching both the content SHA-256
/// fingerprint (`edgetx:sha256:...`) and file-metadata fingerprint
/// (`edgetx:file:<filename>:<byte_size>`).
pub fn parse_edgetx_bytes(filename: &str, raw_bytes: &[u8]) -> Option<ParsedFlight> {
    let sha_fp = edgetx_fingerprint(raw_bytes);
    let file_fp = edgetx_file_fingerprint(filename, raw_bytes.len() as u64);
    let content = String::from_utf8_lossy(raw_bytes);
    let mut flight = parse_edgetx_file(filename, &content)?;
    flight.fingerprints = vec![sha_fp, file_fp];
    Some(flight)
}

/// Result of a metadata-only pre-flight scan of candidate EdgeTX CSV paths
/// (reads directory entries / `stat` sizes only — zero file bytes read over USB).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EdgeTxScanPlan {
    /// Valid EdgeTX logs not yet recorded in `flight_source` (and not ignored).
    pub new_files: Vec<PathBuf>,
    /// Valid EdgeTX logs matching an existing `edgetx:file:<filename>:<size>` entry,
    /// paired with their owning `flight_id` (so continuation CSVs count as 1 flight).
    pub already_imported: Vec<(PathBuf, i64)>,
    /// Valid EdgeTX logs whose model name matches an active ignore rule.
    pub ignored_models: Vec<(PathBuf, String)>,
    /// `.csv` files that do not match `<model>-YYYY-MM-DD-HHMMSS.csv`.
    pub invalid_names: Vec<PathBuf>,
}

impl EdgeTxScanPlan {
    /// Total number of classified files across all buckets.
    pub fn total_files(&self) -> usize {
        self.new_files.len()
            + self.already_imported.len()
            + self.ignored_models.len()
            + self.invalid_names.len()
    }

    /// Number of distinct flights represented by [`Self::already_imported`]
    /// (two continuation CSVs that merged into one flight count as 1).
    pub fn already_imported_flight_count(&self) -> usize {
        let distinct: HashSet<i64> = self
            .already_imported
            .iter()
            .map(|(_, flight_id)| *flight_id)
            .collect();
        distinct.len()
    }

    /// Candidate paths that will actually be read by the import pipeline.
    pub fn candidate_paths(&self, include_already_imported: bool) -> Vec<PathBuf> {
        let mut out = self.new_files.clone();
        if include_already_imported {
            out.extend(self.already_imported.iter().map(|(p, _)| p.clone()));
        }
        out.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
        out
    }
}

/// Classify candidate EdgeTX CSV paths using filename parsing, active ignore rules,
/// and `flight_source` metadata keys (`edgetx:file:<name>:<size>`) — reading zero
/// file contents from disk / USB.
pub fn classify_edgetx_paths(
    conn: &mut SqliteConnection,
    paths: &[PathBuf],
) -> Result<EdgeTxScanPlan, DbError> {
    let known_file_fps = db::imports::known_edgetx_file_fingerprints(conn)?;
    let ignored_keys = db::import_rules::ignored_source_keys(conn)?;

    let mut plan = EdgeTxScanPlan::default();
    for path in paths {
        let Some(filename) = path.file_name().map(|n| n.to_string_lossy().into_owned()) else {
            plan.invalid_names.push(path.clone());
            continue;
        };
        let Some(model_name) = parse_model_name(&filename) else {
            plan.invalid_names.push(path.clone());
            continue;
        };
        let key = db::import_rules::normalize_source_key(&model_name);
        if !key.is_empty() && ignored_keys.contains(&key) {
            plan.ignored_models.push((path.clone(), model_name));
            continue;
        }
        if let Ok(meta) = fs::metadata(path) {
            let file_fp = edgetx_file_fingerprint(&filename, meta.len());
            if let Some(&flight_id) = known_file_fps.get(&file_fp) {
                plan.already_imported.push((path.clone(), flight_id));
                continue;
            }
        }
        plan.new_files.push(path.clone());
    }

    plan.new_files.sort_by(|a, b| a.file_name().cmp(&b.file_name()));
    plan.already_imported
        .sort_by(|(a, _), (b, _)| a.file_name().cmp(&b.file_name()));
    plan.ignored_models
        .sort_by(|(a, _), (b, _)| a.file_name().cmp(&b.file_name()));
    plan.invalid_names
        .sort_by(|a, b| a.file_name().cmp(&b.file_name()));

    Ok(plan)
}

/// One deduped model entry per flown model (first-seen order); EdgeTX logs carry no
/// battery info, so `batteries` is always empty here.
pub(crate) fn build_import(flights: Vec<ParsedFlight>) -> ParsedImport {
    let mut models: Vec<ParsedModel> = Vec::new();
    for flight in &flights {
        if !models
            .iter()
            .any(|model| model.name == flight.model_name)
        {
            models.push(ParsedModel {
                name: flight.model_name.clone(),
            });
        }
    }
    ParsedImport {
        models,
        flights,
        batteries: Vec::new(),
    }
}

/// Parse every EdgeTX CSV in `dir`, reporting per-file progress and skip/merge
/// warnings through `reporter` (when given), then fold continuation logs together.
/// Mirrors the backend's `edgetxParser.parse`.
pub fn parse_edgetx_dir(
    dir: &Path,
    mut reporter: Option<&mut ProgressReporter>,
) -> Result<ParsedImport, ImportError> {
    let files = list_csv_files(dir)?;
    let mut flights: Vec<ParsedFlight> = Vec::new();
    let mut skipped_files = 0usize;

    for (i, file) in files.iter().enumerate() {
        if let Some(reporter) = reporter.as_deref_mut() {
            reporter.report(
                "parse",
                &format!("Reading {file}"),
                i as i64 + 1,
                files.len() as i64,
            )?;
        }
        // Hash the exact raw file bytes for content-based flight deduplication,
        // attach file-metadata fingerprint, and decode lossy UTF-8 like the
        // backend's `readFileSync(…, 'utf8')`.
        let raw_bytes = fs::read(dir.join(file))?;
        match parse_edgetx_bytes(file, &raw_bytes) {
            Some(flight) => flights.push(flight),
            None => skipped_files += 1,
        }
    }

    if skipped_files > 0 {
        warn_if(
            reporter.as_deref_mut(),
            &format!(
                "{} file{} skipped: not an EdgeTX log or no usable flight",
                skipped_files,
                plural(skipped_files)
            ),
        )?;
    }

    let (merged, merged_count) = merge_continuation_logs(flights);
    if merged_count > 0 {
        warn_if(
            reporter,
            &format!(
                "{} continuation log{} merged into the preceding flight (motor restart on the same battery)",
                merged_count,
                plural(merged_count)
            ),
        )?;
    }
    Ok(build_import(merged))
}

fn warn_if(reporter: Option<&mut ProgressReporter>, message: &str) -> Result<(), ImportError> {
    if let Some(reporter) = reporter {
        reporter.warn(message)?;
    }
    Ok(())
}

fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Local, TimeZone};
    use std::path::PathBuf;

    fn testdata_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("src/import/testdata/edgetx")
    }

    /// Format a stored UTC timestamp as radio-local `YYYY-MM-DDTHH:MM:SS` for
    /// timezone-safe comparisons (the backend test's `localISOString`).
    fn local_iso(value: &NaiveDateTime) -> String {
        Local
            .from_utc_datetime(value)
            .format("%Y-%m-%dT%H:%M:%S")
            .to_string()
    }

    /// testdata/edgetx/ holds five real logs:
    ///   GOOSKY S2-2026-08-18-113158.csv   — a normal flight (Hspd + Capa + Tesc)
    ///   Oxy5-2026-08-15-142457.csv        — a normal flight, high current
    ///   Logo700-2026-08-29-152349.csv     — flew with the ESC telemetry link down:
    ///                                       no Hspd/Curr/Vbat, but a 6+ min session →
    ///                                       imported via the span fallback, no telemetry
    ///   GOOSKY S2-2026-08-14-173130.csv   — a 43 s idle session → skipped (under the span floor)
    ///   GOOSKY F405-2026-08-14-172308.csv — a one-row link test → skipped
    /// plus two synthetic "Merge Heli" logs 90 s apart with a continuous ESC capacity
    /// counter — a motor restart on the same battery, merged into one flight.
    struct ExpectedFlight {
        model_name: &'static str,
        date: &'static str,
        duration: i64,
        min_voltage: Option<f64>,
        max_current: Option<f64>,
        max_power: Option<f64>,
        max_rpm: Option<i64>,
        charge_used: Option<f64>,
        telemetry_length: usize,
    }

    fn expected_flights() -> Vec<ExpectedFlight> {
        vec![
            ExpectedFlight {
                model_name: "Merge Heli",
                date: "2026-09-05T10:59:41",
                duration: 19, // 12 s spinning in the first log + 7 s in the second
                min_voltage: Some(48.6),
                max_current: Some(47.0),
                max_power: Some(2284.2),
                max_rpm: Some(1550),
                charge_used: Some(412.0), // last cumulative reading from the second log
                telemetry_length: 23,     // 14 + 9 samples concatenated
            },
            ExpectedFlight {
                model_name: "GOOSKY S2",
                date: "2026-08-18T11:31:58",
                duration: 205,
                min_voltage: Some(10.2),
                max_current: Some(26.4),
                max_power: Some(269.28),
                max_rpm: Some(5812),
                charge_used: Some(546.0),
                telemetry_length: 206,
            },
            ExpectedFlight {
                model_name: "Logo700",
                date: "2026-08-29T15:23:49",
                duration: 370,
                min_voltage: None,
                max_current: None,
                max_power: None,
                max_rpm: None,
                charge_used: None,
                telemetry_length: 0,
            },
            ExpectedFlight {
                model_name: "Oxy5",
                date: "2026-08-15T14:24:57",
                duration: 335,
                min_voltage: Some(24.4),
                max_current: Some(88.4),
                max_power: Some(2245.36),
                max_rpm: Some(2225),
                charge_used: Some(3617.0),
                telemetry_length: 346,
            },
        ]
    }

    #[test]
    fn model_name_from_filename() {
        assert_eq!(
            parse_model_name("GOOSKY S2-2026-08-18-113158.csv"),
            Some("GOOSKY S2".to_owned())
        );
        assert_eq!(
            parse_model_name("Logo700-2026-07-21-174534.csv"),
            Some("Logo700".to_owned())
        );
        // Case-insensitive .csv, like the original regex's `/i`.
        assert_eq!(
            parse_model_name("Logo700-2026-07-21-174534.CSV"),
            Some("Logo700".to_owned())
        );
    }

    #[test]
    fn model_name_rejects_non_matching_filenames() {
        assert_eq!(parse_model_name("random.csv"), None);
        assert_eq!(parse_model_name("summary.txt"), None);
        // Timestamp-shaped but wrong width / separators.
        assert_eq!(parse_model_name("Logo700-2026-8-29-152349.csv"), None);
        assert_eq!(parse_model_name("Logo700-2026-08-29-15234.csv"), None);
        assert_eq!(parse_model_name("-2026-08-29-152349.csv"), None);
    }

    #[test]
    fn parses_real_flights_and_skips_short_sessions() {
        let result = parse_edgetx_dir(&testdata_dir(), None).expect("parse testdata");

        let mut actual: Vec<(String, i64)> = result
            .flights
            .iter()
            .map(|flight| {
                (
                    format!(
                        "{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}",
                        flight.model_name,
                        local_iso(&flight.date),
                        flight.duration,
                        flight.min_voltage,
                        flight.max_current,
                        flight.max_power,
                        flight.max_rpm,
                        flight.charge_used,
                        flight.telemetry.len(),
                    ),
                    flight.duration,
                )
            })
            .collect();
        actual.sort();

        let mut expected: Vec<(String, i64)> = expected_flights()
            .into_iter()
            .map(|flight| {
                (
                    format!(
                        "{}|{}|{}|{:?}|{:?}|{:?}|{:?}|{:?}|{}",
                        flight.model_name,
                        flight.date,
                        flight.duration,
                        flight.min_voltage,
                        flight.max_current,
                        flight.max_power,
                        flight.max_rpm,
                        flight.charge_used,
                        flight.telemetry_length,
                    ),
                    flight.duration,
                )
            })
            .collect();
        expected.sort();

        assert_eq!(actual, expected);
    }

    #[test]
    fn one_deduped_model_per_flown_model_and_no_batteries() {
        let result = parse_edgetx_dir(&testdata_dir(), None).expect("parse testdata");
        let mut names: Vec<&str> = result.models.iter().map(|model| model.name.as_str()).collect();
        names.sort();
        assert_eq!(names, vec!["GOOSKY S2", "Logo700", "Merge Heli", "Oxy5"]);
        assert!(result.batteries.is_empty());
    }

    #[test]
    fn per_second_telemetry_points() {
        let result = parse_edgetx_dir(&testdata_dir(), None).expect("parse testdata");
        let flight = result
            .flights
            .iter()
            .find(|flight| flight.model_name == "GOOSKY S2")
            .expect("GOOSKY S2 flight");
        let first = &flight.telemetry[0];
        assert_eq!(first.pwm, 0, "EdgeTX has no PWM channel");
        assert!(first.voltage > 0.0);
        let last = flight.telemetry[flight.telemetry.len() - 1].charge_used;
        assert_eq!(flight.charge_used, Some(last));
    }

    #[test]
    fn merges_the_two_continuation_logs() {
        let result = parse_edgetx_dir(&testdata_dir(), None).expect("parse testdata");
        let merge_heli: Vec<&ParsedFlight> = result
            .flights
            .iter()
            .filter(|flight| flight.model_name == "Merge Heli")
            .collect();
        assert_eq!(merge_heli.len(), 1);
    }

    /// `parseEdgetxFile — post-flight log tails` from the backend test.
    fn tail_test_content(extra_rows: &[&str]) -> String {
        let header = "Date,Time,Hspd(rpm),Vbat(V),Curr(A),Capa(mAh)";
        let row = |time: &str, hspd: i64, vbat: f64, curr: f64, capa: f64| {
            format!("2026-08-15,{time},{hspd},{vbat},{curr},{capa}")
        };
        // Five spinning samples so the file parses as an ESC-telemetry flight.
        let flight_rows = [
            row("10:00:00.000", 0, 12.4, 0.3, 0.0),
            row("10:00:01.000", 1800, 11.9, 30.0, 400.0),
            row("10:00:02.000", 1750, 11.6, 28.0, 480.0),
            row("10:00:03.000", 1700, 11.4, 26.0, 540.0),
            row("10:00:04.000", 1720, 11.3, 25.0, 570.0),
            row("10:00:05.000", 1700, 11.2, 25.0, 590.0),
        ];
        let mut lines = vec![header.to_owned()];
        lines.extend(flight_rows);
        lines.extend(extra_rows.iter().map(|row| row.to_string()));
        lines.join("\n")
    }

    #[test]
    fn peak_charge_when_dead_rows_trail() {
        // The pack was unplugged after landing; the radio kept logging dead rows.
        let content = tail_test_content(&[
            "2026-08-15,10:00:06.000,0,0,0,0",
            "2026-08-15,10:00:07.000,0,0,0,0",
        ]);
        let flight = parse_edgetx_file("GOOSKY S2-2026-08-15-100000.csv", &content)
            .expect("parses as a flight");
        assert_eq!(flight.charge_used, Some(590.0));
    }

    #[test]
    fn peak_charge_when_reconnected_pack_resets_it() {
        // The log ends with a fresh pack plugged in: live voltage, counter back at 0.
        let content = tail_test_content(&[
            "2026-08-15,10:00:30.000,0,12.39,0.13,0",
            "2026-08-15,10:00:31.000,0,12.39,0.13,0",
        ]);
        let flight = parse_edgetx_file("GOOSKY S2-2026-08-15-100000.csv", &content)
            .expect("parses as a flight");
        assert_eq!(flight.charge_used, Some(590.0));
    }

    /// Synthetic flights for the merge tests — timestamps built directly (no local-time
    /// conversion involved), so the assertions stay timezone-independent.
    mod merge_tests {
        use super::*;

        fn point(offset_sec: i64, charge: f64) -> ParsedTelemetryPoint {
            let base = NaiveDateTime::parse_from_str("2026-09-05 11:00:00", "%Y-%m-%d %H:%M:%S")
                .expect("valid base");
            ParsedTelemetryPoint {
                timestamp: base + chrono::Duration::seconds(offset_sec),
                current: 40.0,
                voltage: 48.0,
                charge_used: charge,
                headspeed: 1500,
                pwm: 0,
                temp: 40.0,
            }
        }

        fn flight(model_name: &str, points: Vec<ParsedTelemetryPoint>) -> ParsedFlight {
            ParsedFlight {
                date: points[0].timestamp,
                duration: points.len() as i64,
                model_name: model_name.to_owned(),
                min_voltage: None,
                max_current: None,
                max_power: None,
                max_rpm: None,
                charge_used: points[points.len() - 1].charge_used.into(),
                telemetry: points,
                battery_name: None,
                source_id: None,
                fingerprints: Vec::new(),
            }
        }

        #[test]
        fn merges_when_counter_carries_over() {
            let a = flight("Heli", vec![point(0, 100.0), point(1, 150.0), point(2, 200.0)]);
            let b = flight("Heli", vec![point(90, 205.0), point(91, 260.0), point(92, 300.0)]);
            let (flights, merged_count) = merge_continuation_logs(vec![a, b]);
            assert_eq!(merged_count, 1);
            assert_eq!(flights.len(), 1);
            assert_eq!(flights[0].telemetry.len(), 6);
            assert_eq!(flights[0].charge_used, Some(300.0));
        }

        #[test]
        fn no_merge_when_counter_reset() {
            let a = flight("Heli", vec![point(0, 100.0), point(1, 150.0), point(2, 200.0)]);
            let b = flight("Heli", vec![point(90, 0.0), point(91, 40.0), point(92, 90.0)]);
            let (_, merged_count) = merge_continuation_logs(vec![a, b]);
            assert_eq!(merged_count, 0);
        }

        #[test]
        fn no_merge_across_long_gap() {
            let a = flight("Heli", vec![point(0, 100.0), point(1, 150.0), point(2, 200.0)]);
            let b = flight("Heli", vec![point(600, 205.0), point(601, 260.0)]);
            let (_, merged_count) = merge_continuation_logs(vec![a, b]);
            assert_eq!(merged_count, 0);
        }

        #[test]
        fn no_merge_different_models() {
            let a = flight("Heli A", vec![point(0, 100.0), point(1, 150.0), point(2, 200.0)]);
            let b = flight("Heli B", vec![point(90, 205.0), point(91, 260.0)]);
            let (_, merged_count) = merge_continuation_logs(vec![a, b]);
            assert_eq!(merged_count, 0);
        }
    }
}
