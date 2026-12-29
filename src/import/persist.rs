//! Persisting a [`ParsedImport`] into the local db.
//!
//! Strategy:
//! - **Models + batteries first**, in one short transaction: few rows, and a
//!   half-written reference map would corrupt every flight link.
//! - **Flights + telemetry afterwards**, outside a transaction: potentially
//!   thousands of rows, and progress must be reportable per flight. A mid-way
//!   failure leaves partial flights tagged with the import id — cleared on
//!   reimport or when the failed import is deleted.
//!
//! Models resolve exclusively through `model_import_rule` aliases/ignores (so
//! `model.name` is purely a UI display name and renaming never breaks future
//! imports). Newly created models automatically register an initial alias.
//! Flights deduplicate by `flight_source.fingerprint` (EdgeTX raw CSV SHA-256
//! or VBar native `F<id>`), falling back once to `flight.date` for pre-migration
//! rows and backfilling their fingerprint(s).

use std::collections::{BTreeSet, HashMap, HashSet};

use chrono::{NaiveDateTime, Utc};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::fingerprint::is_metadata_fingerprint;
use super::progress::ProgressReporter;
use super::types::{ParsedImport, ParsedTelemetryPoint};
use super::ImportError;
use crate::db::import_rules;
use crate::db::schema::{
    battery, flight, flight_source, flight_telemetry_point, model, model_import_rule,
};
use crate::db::DbError;

/// Canonical model-name normalization lives in [`crate::db::models`].
pub use crate::db::models::normalize_model_name;

/// What [`persist_parsed_import`] wrote — for tests and progress logging.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PersistSummary {
    pub models_created: usize,
    pub batteries_created: usize,
    pub flights_created: usize,
    pub flights_skipped: usize,
    pub flights_ignored: usize,
}

/// Persist `parsed` as part of import `import_id`, reporting per-flight progress
/// through `reporter` (which owns the connection every query runs on).
pub fn persist_parsed_import(
    reporter: &mut ProgressReporter,
    import_id: i64,
    parsed: &ParsedImport,
) -> Result<PersistSummary, ImportError> {
    // Models + batteries first: few rows, kept atomic in a short transaction.
    // Use `BEGIN IMMEDIATE` so SQLite acquires the write lock (honoring
    // `busy_timeout`) before `resolve_models` reads; a deferred transaction
    // that reads first and upgrades to a write fails immediately with
    // `SQLITE_BUSY` if another connection writes in between (e.g. a concurrent
    // pipeline flushing progress or finishing).
    let (model_id_map, ignored_models, battery_id_map, mut summary) = reporter
        .conn()
        .immediate_transaction(|conn| -> Result<_, DbError> {
            let (models_created, model_id_map, ignored_models) =
                resolve_models(conn, import_id, parsed)?;
            let (batteries_created, battery_id_map) = resolve_batteries(conn, import_id, parsed)?;
            Ok((
                model_id_map,
                ignored_models,
                battery_id_map,
                PersistSummary {
                    models_created,
                    batteries_created,
                    ..PersistSummary::default()
                },
            ))
        })
        .map_err(ImportError::Db)?;

    // Flights + telemetry: potentially thousands of rows. Outside a transaction
    // so progress is reportable per flight and a long import never holds the
    // SQLite write lock open.
    let total = parsed.flights.len() as i64;
    reporter.report(
        "persist",
        &format!(
            "Saving {total} flight{}…",
            if total == 1 { "" } else { "s" }
        ),
        0,
        total,
    )?;

    let mut ignored_names_seen: BTreeSet<String> = BTreeSet::new();

    for (i, parsed_flight) in parsed.flights.iter().enumerate() {
        reporter.report(
            "persist",
            &format!("Saving flight {} of {total}…", i + 1),
            i as i64 + 1,
            total,
        )?;

        if ignored_models.contains(&parsed_flight.model_name) {
            summary.flights_ignored += 1;
            ignored_names_seen.insert(parsed_flight.model_name.clone());
            continue;
        }

        let Some(&model_id) = model_id_map.get(&parsed_flight.model_name) else {
            continue;
        };
        let battery_id = parsed_flight
            .battery_name
            .as_deref()
            .and_then(|name| battery_id_map.get(name).copied());

        // Idempotency: match by content/ID fingerprint first (`flight_source`),
        // falling back to `flight.date` (ignoring `model_id`) for pre-migration
        // flights. On match, backfill battery link and any missing fingerprints.
        let existing = find_existing_flight(
            reporter.conn(),
            &parsed_flight.fingerprints,
            parsed_flight.date,
        )?;
        if let Some((existing_id, existing_battery)) = existing {
            if battery_id.is_some() && existing_battery.is_none() {
                diesel::update(flight::table.filter(flight::id.eq(existing_id)))
                    .set(flight::battery_id.eq(battery_id))
                    .execute(reporter.conn())?;
            }
            record_flight_sources(reporter.conn(), existing_id, &parsed_flight.fingerprints)?;
            summary.flights_skipped += 1;
            continue;
        }

        let now = Utc::now().naive_utc();
        let flight_id: i64 = diesel::insert_into(flight::table)
            .values((
                flight::model_id.eq(model_id),
                flight::import_id.eq(Some(import_id)),
                flight::battery_id.eq(battery_id),
                flight::date.eq(parsed_flight.date),
                flight::duration.eq(parsed_flight.duration),
                flight::min_voltage.eq(parsed_flight.min_voltage),
                flight::max_current.eq(parsed_flight.max_current),
                flight::max_power.eq(parsed_flight.max_power),
                flight::max_rpm.eq(parsed_flight.max_rpm),
                flight::charge_used.eq(parsed_flight.charge_used),
                flight::created_at.eq(now),
                flight::updated_at.eq(now),
            ))
            .returning(flight::id)
            .get_result::<i64>(reporter.conn())?;
        record_flight_sources(reporter.conn(), flight_id, &parsed_flight.fingerprints)?;
        summary.flights_created += 1;

        if !parsed_flight.telemetry.is_empty() {
            let points: Vec<TelemetryRow> = parsed_flight
                .telemetry
                .iter()
                .map(|point| telemetry_row(flight_id, point))
                .collect();
            diesel::insert_into(flight_telemetry_point::table)
                .values(&points)
                .execute(reporter.conn())?;
        }
    }

    if summary.flights_ignored > 0 {
        let names: Vec<&str> = ignored_names_seen.iter().map(String::as_str).collect();
        reporter.warn(&format!(
            "{} flight{} skipped from ignored model{}: {}",
            summary.flights_ignored,
            if summary.flights_ignored == 1 { "" } else { "s" },
            if names.len() == 1 { "" } else { "s" },
            names.join(", ")
        ))?;
    }

    if summary.flights_skipped > 0 {
        reporter.warn(&format!(
            "{} flight{} already imported — skipped",
            summary.flights_skipped,
            if summary.flights_skipped == 1 { "" } else { "s" }
        ))?;
    }

    Ok(summary)
}

/// Find an already-imported flight matching any canonical content/ID fingerprint in
/// `flight_source` (ignoring `edgetx:file:...` pre-filter keys), falling back to
/// `flight.date` for pre-migration rows.
fn find_existing_flight(
    conn: &mut SqliteConnection,
    fingerprints: &[String],
    date: NaiveDateTime,
) -> Result<Option<(i64, Option<i64>)>, DbError> {
    let canonical: Vec<&str> = fingerprints
        .iter()
        .map(String::as_str)
        .filter(|fp| !is_metadata_fingerprint(fp))
        .collect();
    if !canonical.is_empty() {
        let by_fp = flight_source::table
            .inner_join(flight::table.on(flight_source::flight_id.eq(flight::id)))
            .filter(flight_source::fingerprint.eq_any(&canonical))
            .select((flight::id, flight::battery_id))
            .first::<(i64, Option<i64>)>(conn)
            .optional()?;
        if by_fp.is_some() {
            return Ok(by_fp);
        }
    }

    let by_date = flight::table
        .filter(flight::date.eq(date))
        .select((flight::id, flight::battery_id))
        .first::<(i64, Option<i64>)>(conn)
        .optional()?;
    Ok(by_date)
}

/// Persist each source fingerprint onto `flight_id`, ignoring any fingerprint
/// already recorded (idempotent backfill for pre-migration and continuation flights).
fn record_flight_sources(
    conn: &mut SqliteConnection,
    flight_id: i64,
    fingerprints: &[String],
) -> Result<(), DbError> {
    for fp in fingerprints {
        if fp.is_empty() {
            continue;
        }
        diesel::insert_or_ignore_into(flight_source::table)
            .values((
                flight_source::flight_id.eq(flight_id),
                flight_source::fingerprint.eq(fp),
            ))
            .execute(conn)?;
    }
    Ok(())
}

/// Resolve-or-create every parsed model exclusively through `model_import_rule`
/// (aliases + ignores), returning `(models_created, parsed_name → model_id, ignored_names)`.
/// Runs inside the models+batteries transaction.
fn resolve_models(
    conn: &mut SqliteConnection,
    import_id: i64,
    parsed: &ParsedImport,
) -> Result<(usize, HashMap<String, i64>, HashSet<String>), DbError> {
    let existing_rules: Vec<(String, Option<i64>)> = model_import_rule::table
        .select((model_import_rule::source_key, model_import_rule::target_model_id))
        .load::<(String, Option<i64>)>(conn)?;
    let mut rule_by_key: HashMap<String, Option<i64>> = existing_rules.into_iter().collect();

    let existing_names: Vec<String> = model::table.select(model::name).load::<String>(conn)?;
    let mut used_display_names: HashSet<String> = existing_names.into_iter().collect();

    let mut model_id_map: HashMap<String, i64> = HashMap::new();
    let mut ignored_models: HashSet<String> = HashSet::new();
    let mut created = 0;

    for parsed_model in &parsed.models {
        let key = import_rules::normalize_source_key(&parsed_model.name);
        if key.is_empty() {
            continue;
        }
        match rule_by_key.get(&key).copied() {
            Some(Some(target_id)) => {
                model_id_map.insert(parsed_model.name.clone(), target_id);
            }
            Some(None) => {
                ignored_models.insert(parsed_model.name.clone());
            }
            None => {
                let display_name = pick_unique_display_name(&parsed_model.name, &used_display_names);
                let now = Utc::now().naive_utc();
                let id: i64 = diesel::insert_into(model::table)
                    .values((
                        model::name.eq(&display_name),
                        model::import_id.eq(Some(import_id)),
                        model::created_at.eq(now),
                        model::updated_at.eq(now),
                    ))
                    .returning(model::id)
                    .get_result::<i64>(conn)?;
                diesel::insert_into(model_import_rule::table)
                    .values((
                        model_import_rule::source_key.eq(&key),
                        model_import_rule::source_name.eq(parsed_model.name.trim()),
                        model_import_rule::target_model_id.eq(Some(id)),
                        model_import_rule::created_at.eq(now),
                        model_import_rule::updated_at.eq(now),
                    ))
                    .execute(conn)?;
                created += 1;
                used_display_names.insert(display_name);
                rule_by_key.insert(key, Some(id));
                model_id_map.insert(parsed_model.name.clone(), id);
            }
        }
    }
    Ok((created, model_id_map, ignored_models))
}

/// Choose a unique display name for a newly imported model when another model
/// happens to have been manually renamed to the same label (`"<name> (2)"`, …).
fn pick_unique_display_name(raw_name: &str, used: &HashSet<String>) -> String {
    let base = raw_name.trim();
    if !used.contains(base) {
        return base.to_owned();
    }
    let mut n = 2usize;
    loop {
        let candidate = format!("{base} ({n})");
        if !used.contains(&candidate) {
            return candidate;
        }
        n += 1;
    }
}

/// Upsert every parsed battery by name (existing packs keep their row — and their
/// original `import_id` — exactly like the backend's `upsert` with an empty
/// `update`), returning the created count and a name → id map.
fn resolve_batteries(
    conn: &mut SqliteConnection,
    import_id: i64,
    parsed: &ParsedImport,
) -> Result<(usize, HashMap<String, i64>), DbError> {
    let mut battery_id_map: HashMap<String, i64> = HashMap::new();
    let mut created = 0;
    for parsed_battery in &parsed.batteries {
        let existing: Option<i64> = battery::table
            .filter(battery::name.eq(&parsed_battery.name))
            .select(battery::id)
            .first::<i64>(conn)
            .optional()?;
        let id = match existing {
            Some(id) => id,
            None => {
                let now = Utc::now().naive_utc();
                let id: i64 = diesel::insert_into(battery::table)
                    .values((
                        battery::name.eq(&parsed_battery.name),
                        battery::capacity.eq(parsed_battery.capacity),
                        battery::cells.eq(parsed_battery.cells.unwrap_or(0)),
                        battery::import_id.eq(Some(import_id)),
                        battery::created_at.eq(now),
                        battery::updated_at.eq(now),
                    ))
                    .returning(battery::id)
                    .get_result::<i64>(conn)?;
                created += 1;
                id
            }
        };
        battery_id_map.insert(parsed_battery.name.clone(), id);
    }
    Ok((created, battery_id_map))
}

/// One `flight_telemetry_point` row, typed for Diesel's multi-row insert. The
/// autoincrement `id` is omitted so SQLite assigns it.
#[derive(Insertable)]
#[diesel(table_name = flight_telemetry_point)]
struct TelemetryRow {
    flight_id: i64,
    timestamp: NaiveDateTime,
    current: f64,
    voltage: f64,
    charge_used: f64,
    headspeed: i64,
    pwm: i64,
    temp: f64,
}

fn telemetry_row(flight_id: i64, point: &ParsedTelemetryPoint) -> TelemetryRow {
    TelemetryRow {
        flight_id,
        timestamp: point.timestamp,
        current: point.current,
        voltage: point.voltage,
        charge_used: point.charge_used,
        headspeed: point.headspeed,
        pwm: point.pwm,
        temp: point.temp,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::imports::{self, ImportStatus};
    use crate::db::testutil::TempDb;
    use crate::db::testutil::{insert_battery, insert_flight, insert_model};
    use crate::import::types::{ParsedBattery, ParsedFlight, ParsedModel};
    use chrono::NaiveDate;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    fn ts(year: i32, month: u32, day: u32, hour: u32, minute: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(year, month, day)
            .expect("valid date")
            .and_hms_opt(hour, minute, 0)
            .expect("valid time")
    }

    fn flight(model_name: &str, date: NaiveDateTime, duration: i64) -> ParsedFlight {
        ParsedFlight {
            date,
            duration,
            model_name: model_name.to_owned(),
            min_voltage: Some(10.5),
            max_current: Some(30.0),
            max_power: Some(315.0),
            max_rpm: Some(1800),
            charge_used: Some(500.0),
            telemetry: Vec::new(),
            battery_name: None,
            source_id: None,
            fingerprints: Vec::new(),
        }
    }

    fn point(ts: NaiveDateTime) -> ParsedTelemetryPoint {
        ParsedTelemetryPoint {
            timestamp: ts,
            current: 10.0,
            voltage: 11.0,
            charge_used: 1.0,
            headspeed: 1000,
            pwm: 0,
            temp: 40.0,
        }
    }

    /// A reporter over a fresh db with one import row created.
    struct Fixture {
        db: TempDb,
        import_id: i64,
    }

    fn fixture(name: &str) -> Fixture {
        let db = TempDb::new(name);
        let conn = &mut db.connect();
        let import_id = imports::create(conn, "edgetx", None).expect("create import");
        Fixture { db, import_id }
    }

    /// Normalized names collapse case, whitespace and punctuation — but the stored
    /// name keeps its first-seen spelling.
    #[test]
    fn normalize_model_name_matches_backend() {
        assert_eq!(normalize_model_name("Logo 700"), "logo700");
        assert_eq!(normalize_model_name("logo-700"), "logo700");
        assert_eq!(normalize_model_name("  LOGO__700!  "), "logo700");
    }

    /// Models resolve by normalized name against existing rows; batteries upsert
    /// by name; flights + telemetry land tagged with the import.
    #[test]
    fn persists_models_batteries_flights_telemetry() {
        let fixture = fixture("persist-basic");
        let conn = &mut fixture.db.connect();
        // An existing model with different spelling/punctuation.
        insert_model(conn, 42, "logo-700");

        let mut parsed = ParsedImport::default();
        parsed.models.push(ParsedModel { name: "Logo 700".to_owned() });
        parsed.batteries.push(ParsedBattery { name: "Pack A".to_owned(), capacity: 5000, cells: Some(6) });
        let mut f = flight("Logo 700", ts(2026, 8, 18, 11, 31), 205);
        f.battery_name = Some("Pack A".to_owned());
        f.telemetry = vec![point(ts(2026, 8, 18, 11, 31)), point(ts(2026, 8, 18, 11, 32))];
        parsed.flights.push(f);

        let mut reporter = ProgressReporter::new(fixture.db.connect(), fixture.import_id, Arc::new(AtomicBool::new(false)));
        let summary = persist_parsed_import(&mut reporter, fixture.import_id, &parsed)
            .expect("persist");

        assert_eq!(summary.models_created, 0, "resolved the existing model");
        assert_eq!(summary.batteries_created, 1);
        assert_eq!(summary.flights_created, 1);
        assert_eq!(summary.flights_skipped, 0);

        // The flight links to the *existing* model id 42, first spelling kept.
        #[derive(QueryableByName)]
        struct FlightRow {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            id: i64,
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            model_id: i64,
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
            battery_id: Option<i64>,
        }
        let flights: Vec<FlightRow> = diesel::sql_query("SELECT id, model_id, battery_id FROM flight")
            .load::<FlightRow>(conn)
            .expect("load flights");
        assert_eq!(flights.len(), 1);
        assert_eq!(flights[0].id, 1);
        assert_eq!(flights[0].model_id, 42);
        assert_eq!(flights[0].battery_id, Some(1));
        #[derive(QueryableByName)]
        struct CountRow {
            #[diesel(sql_type = diesel::sql_types::BigInt)]
            count: i64,
        }
        let tagged: i64 = diesel::sql_query(
            "SELECT COUNT(*) AS count FROM model WHERE import_id = ? AND name = 'logo-700'",
        )
        .bind::<diesel::sql_types::BigInt, _>(fixture.import_id)
        .get_result::<CountRow>(conn)
        .expect("count tagged models")
        .count;
        assert_eq!(tagged, 0, "existing model is not re-tagged");

        let telemetry: i64 = diesel::sql_query("SELECT COUNT(*) AS count FROM flight_telemetry_point")
            .get_result::<CountRow>(conn)
            .expect("count telemetry")
            .count;
        assert_eq!(telemetry, 2);
    }

    /// Re-persisting the same flights skips them (matched by model + start time)
    /// and warns — the retry-idempotency guarantee.
    #[test]
    fn reimport_skips_existing_flights() {
        let fixture = fixture("persist-idempotent");
        let mut parsed = ParsedImport::default();
        parsed.models.push(ParsedModel { name: "Logo 700".to_owned() });
        parsed.flights.push(flight("Logo 700", ts(2026, 8, 18, 11, 31), 205));

        let mut reporter = ProgressReporter::new(fixture.db.connect(), fixture.import_id, Arc::new(AtomicBool::new(false)));
        let first = persist_parsed_import(&mut reporter, fixture.import_id, &parsed).expect("first");
        assert_eq!((first.flights_created, first.flights_skipped), (1, 0));

        let second = persist_parsed_import(&mut reporter, fixture.import_id, &parsed).expect("second");
        assert_eq!((second.flights_created, second.flights_skipped), (0, 1));
        let record = imports::find(&mut fixture.db.connect(), fixture.import_id)
            .expect("find")
            .expect("row exists");
        let warnings = crate::import::types::parse_warnings(record.warnings.as_deref());
        assert_eq!(
            warnings,
            vec!["1 flight already imported — skipped"]
        );
    }

    /// A prior flight without a battery link gets one backfilled on retry.
    #[test]
    fn backfills_battery_on_existing_flight() {
        let fixture = fixture("persist-backfill");
        let conn = &mut fixture.db.connect();
        insert_model(conn, 7, "Logo 700");
        let date = ts(2026, 8, 18, 11, 31);
        insert_flight(conn, 7, 10, date, 205, None, None);
        insert_battery(conn, 3, "Pack A", 5000, 6);

        let mut parsed = ParsedImport::default();
        parsed.models.push(ParsedModel { name: "Logo 700".to_owned() });
        parsed.batteries.push(ParsedBattery { name: "Pack A".to_owned(), capacity: 5000, cells: Some(6) });
        let mut f = flight("Logo 700", date, 205);
        f.battery_name = Some("Pack A".to_owned());
        parsed.flights.push(f);

        let mut reporter = ProgressReporter::new(fixture.db.connect(), fixture.import_id, Arc::new(AtomicBool::new(false)));
        let summary = persist_parsed_import(&mut reporter, fixture.import_id, &parsed).expect("persist");
        assert_eq!(summary.flights_created, 0);
        assert_eq!(summary.flights_skipped, 1);
        assert_eq!(summary.batteries_created, 0, "existing battery is not recreated");

        #[derive(QueryableByName)]
        struct BatteryLinkRow {
            #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::BigInt>)]
            battery_id: Option<i64>,
        }
        let battery_id: Option<i64> = diesel::sql_query("SELECT battery_id FROM flight WHERE id = 10")
            .get_result::<BatteryLinkRow>(conn)
            .expect("load flight")
            .battery_id;
        assert_eq!(battery_id, Some(3), "battery link backfilled");
    }

    /// Progress lands on the import row while persisting.
    #[test]
    fn reports_progress_on_the_row() {
        let fixture = fixture("persist-progress");
        let mut parsed = ParsedImport::default();
        parsed.models.push(ParsedModel { name: "Logo 700".to_owned() });
        for i in 0..3 {
            parsed.flights.push(flight("Logo 700", ts(2026, 8, 18, 11, 31 + i), 60));
        }

        let mut reporter = ProgressReporter::new(fixture.db.connect(), fixture.import_id, Arc::new(AtomicBool::new(false)));
        persist_parsed_import(&mut reporter, fixture.import_id, &parsed).expect("persist");
        reporter.finish().expect("finish");

        let record = imports::find(&mut fixture.db.connect(), fixture.import_id)
            .expect("find")
            .expect("row exists");
        assert_eq!(record.status, ImportStatus::Complete);
        assert_eq!(record.counts.flights, 3);
        assert_eq!(record.counts.models, 1);
    }

    /// Two model spellings that normalize to the same key within a single import
    /// batch must resolve to one created model (not insert duplicates).
    #[test]
    fn dedupes_normalized_models_within_single_import() {
        let fixture = fixture("persist-dedupe-models");
        let mut parsed = ParsedImport::default();
        parsed.models.push(ParsedModel { name: "Logo 700".to_owned() });
        parsed.models.push(ParsedModel { name: "logo-700".to_owned() });
        parsed.flights.push(flight("Logo 700", ts(2026, 8, 18, 11, 31), 120));
        parsed.flights.push(flight("logo-700", ts(2026, 8, 18, 11, 45), 130));

        let mut reporter = ProgressReporter::new(
            fixture.db.connect(),
            fixture.import_id,
            Arc::new(AtomicBool::new(false)),
        );
        let summary = persist_parsed_import(&mut reporter, fixture.import_id, &parsed)
            .expect("persist deduped models");

        assert_eq!(summary.models_created, 1, "same normalized key creates one model");
        assert_eq!(summary.flights_created, 2);
        let record = imports::find(&mut fixture.db.connect(), fixture.import_id)
            .expect("find")
            .expect("row exists");
        assert_eq!(record.counts.models, 1);
        assert_eq!(record.counts.flights, 2);
    }

    /// Renaming a model to an arbitrary display name (even colliding with another
    /// incoming model's raw name) never breaks future imports: aliases resolve
    /// exclusively through `model_import_rule`, and a brand-new incoming model
    /// disambiguates its display name cleanly.
    #[test]
    fn free_display_rename_does_not_affect_future_imports_and_disambiguates_new_models() {
        use crate::db::models;

        let fixture = fixture("persist-free-rename");
        let mut parsed1 = ParsedImport::default();
        parsed1.models.push(ParsedModel { name: "Logo700".to_owned() });
        let mut f1 = flight("Logo700", ts(2026, 8, 18, 11, 31), 205);
        f1.fingerprints = vec!["edgetx:sha256:aaa".to_owned()];
        parsed1.flights.push(f1);

        let mut reporter = ProgressReporter::new(
            fixture.db.connect(),
            fixture.import_id,
            Arc::new(AtomicBool::new(false)),
        );
        persist_parsed_import(&mut reporter, fixture.import_id, &parsed1).expect("first import");

        // User renames "Logo700" to "Oxy5" (an unrelated display name!).
        let conn = &mut fixture.db.connect();
        models::rename(conn, 1, "Oxy5").expect("rename to Oxy5");

        // Next import has:
        // - the same old Logo700 flight (should skip via fingerprint)
        // - a new Logo700 flight (should map via alias to model 1, NOT create a second Logo700)
        // - a brand-new Oxy5 model + flight (should create model 2 as "Oxy5 (2)" without error!)
        let imp2 = imports::create(conn, "edgetx", None).expect("create imp2");
        let mut parsed2 = ParsedImport::default();
        parsed2.models.push(ParsedModel { name: "Logo700".to_owned() });
        parsed2.models.push(ParsedModel { name: "Oxy5".to_owned() });
        let mut f1_dup = flight("Logo700", ts(2026, 8, 18, 11, 31), 205);
        f1_dup.fingerprints = vec!["edgetx:sha256:aaa".to_owned()];
        let mut f2_new = flight("Logo700", ts(2026, 8, 19, 12, 0), 210);
        f2_new.fingerprints = vec!["edgetx:sha256:bbb".to_owned()];
        let mut f3_oxy = flight("Oxy5", ts(2026, 8, 19, 12, 15), 180);
        f3_oxy.fingerprints = vec!["edgetx:sha256:ccc".to_owned()];
        parsed2.flights.extend([f1_dup, f2_new, f3_oxy]);

        let mut reporter2 = ProgressReporter::new(
            fixture.db.connect(),
            imp2,
            Arc::new(AtomicBool::new(false)),
        );
        let summary = persist_parsed_import(&mut reporter2, imp2, &parsed2).expect("second import");
        assert_eq!(summary.models_created, 1, "only new Oxy5 created");
        assert_eq!(summary.flights_created, 2, "new Logo700 + new Oxy5 flights created");
        assert_eq!(summary.flights_skipped, 1, "old Logo700 flight skipped");

        let all_models = models::find_all(conn).expect("all models");
        let names: Vec<&str> = all_models.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, vec!["Oxy5", "Oxy5 (2)"]);
        // Model 1 ("Oxy5") has both Logo700 flights; Model 2 ("Oxy5 (2)") has the Oxy5 flight.
        assert_eq!(crate::db::flights::find_by_model(conn, 1).unwrap().len(), 2);
        assert_eq!(crate::db::flights::find_by_model(conn, 2).unwrap().len(), 1);
    }

    /// Pre-migration flights (no `flight_source` row) that were already moved to
    /// another model still deduplicate via `flight.date` fallback and get their
    /// fingerprint backfilled permanently.
    #[test]
    fn premigration_moved_flight_dedups_by_date_and_backfills_fingerprint() {
        let fixture = fixture("persist-premigration-backfill");
        let conn = &mut fixture.db.connect();
        insert_model(conn, 1, "Heli A");
        insert_model(conn, 2, "Heli B");
        let date = ts(2026, 8, 18, 11, 31);
        // Existing flight already moved to Heli B (model 2), with no flight_source row yet.
        insert_flight(conn, 2, 10, date, 205, None, None);

        let mut parsed = ParsedImport::default();
        parsed.models.push(ParsedModel { name: "Heli A".to_owned() });
        let mut f = flight("Heli A", date, 205);
        f.fingerprints = vec!["edgetx:sha256:deadbeef".to_owned()];
        parsed.flights.push(f);

        let mut reporter = ProgressReporter::new(
            fixture.db.connect(),
            fixture.import_id,
            Arc::new(AtomicBool::new(false)),
        );
        let summary = persist_parsed_import(&mut reporter, fixture.import_id, &parsed).expect("persist");
        assert_eq!(summary.flights_created, 0);
        assert_eq!(summary.flights_skipped, 1);

        // Fingerprint was backfilled onto flight 10!
        let fps: Vec<(i64, String)> = flight_source::table
            .select((flight_source::flight_id, flight_source::fingerprint))
            .load::<(i64, String)>(conn)
            .expect("load flight_source");
        assert_eq!(fps, vec![(10, "edgetx:sha256:deadbeef".to_owned())]);
    }

    /// Ignored models are skipped cleanly with a clear warning on the import row.
    #[test]
    fn ignored_model_skips_model_and_flights_with_warning() {
        use crate::db::models::{self, DeleteModelFlightsAction};

        let fixture = fixture("persist-ignored-model");
        let conn = &mut fixture.db.connect();
        insert_model(conn, 1, "Sim");
        models::delete(conn, 1, DeleteModelFlightsAction::DeleteFlights { ignore_aliases: true })
            .expect("delete with ignore");

        let mut parsed = ParsedImport::default();
        parsed.models.push(ParsedModel { name: "Sim".to_owned() });
        parsed.models.push(ParsedModel { name: "Logo 700".to_owned() });
        parsed.flights.push(flight("Sim", ts(2026, 8, 18, 10, 0), 120));
        parsed.flights.push(flight("Sim", ts(2026, 8, 18, 10, 10), 130));
        parsed.flights.push(flight("Logo 700", ts(2026, 8, 18, 11, 0), 200));

        let mut reporter = ProgressReporter::new(
            fixture.db.connect(),
            fixture.import_id,
            Arc::new(AtomicBool::new(false)),
        );
        let summary = persist_parsed_import(&mut reporter, fixture.import_id, &parsed).expect("persist");
        assert_eq!(summary.models_created, 1);
        assert_eq!(summary.flights_created, 1);
        assert_eq!(summary.flights_ignored, 2);

        let record = imports::find(conn, fixture.import_id).unwrap().unwrap();
        let warnings = crate::import::types::parse_warnings(record.warnings.as_deref());
        assert_eq!(warnings, vec!["2 flights skipped from ignored model: Sim"]);
    }
}
