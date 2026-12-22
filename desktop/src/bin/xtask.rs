//! Developer tasks for the desktop app (run with `cargo run --bin xtask -- <task>`):
//!
//! - `schema` — regenerate `src/db/schema.rs` from the embedded migrations:
//!   apply them to a scratch db, then run `diesel print-schema`. The migration
//!   DDL is snake_case, so the generated identifiers need no transform.
//!   Requires the Diesel CLI:
//!   `cargo install diesel_cli --no-default-features --features sqlite --locked`.
//! - `schema --check` — fail (exit 1) if `src/db/schema.rs` is out of date.
//! - `seed <data_dir> [--force]` — create/migrate `<data_dir>/helilog.db` and
//!   insert a deterministic sample dataset (models, batteries, flights, and
//!   complete/error/stopped import rows) for isolated visual verification.
//!   Refuses the default OS config directory unless `--force` is passed.

use std::path::{Path, PathBuf};
use std::process::{Command, exit};

use chrono::{TimeDelta, Utc};
use diesel::prelude::*;
use helilog_desktop::config::{Config, default_data_dir};
use helilog_desktop::db::{
    self,
    import_rules,
    imports::ImportStatus,
    schema::{battery, flight, flight_telemetry_point, import, model, model_import_rule, model_photo},
};

/// Schema file this tool regenerates, relative to the crate root.
const SCHEMA_PATH: &str = "src/db/schema.rs";

/// Header of `src/db/schema.rs`, above the generated block. Kept here so
/// regeneration and `--check` compare the complete file.
const SCHEMA_HEADER: &str = "//! Typed table definitions, generated from the embedded migrations with\n\
    //! `cargo run --bin xtask -- schema` (scratch db → `diesel print-schema`). The\n\
    //! migration DDL is snake_case, so the generated identifiers need no transform.\n\
    //! Do not edit by hand; `--check` verifies the file matches the migrations.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("schema") => schema(&args[1..]),
        Some("seed") => seed(&args[1..]),
        Some(other) => Err(format!(
            "unknown task `{other}`; expected `schema` or `seed` (see the source for details)"
        )),
        None => Err("usage: xtask <schema [--check] | seed <data_dir> [--force]>".to_owned()),
    };
    if let Err(err) = result {
        eprintln!("xtask: {err}");
        exit(1);
    }
}

fn schema(args: &[String]) -> Result<(), String> {
    let check = match args {
        [] => false,
        [first] if first == "--check" => true,
        [other, ..] => return Err(format!("unexpected argument `{other}`")),
    };

    let scratch = std::env::temp_dir().join(format!(
        "helilog-xtask-schema-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&scratch).map_err(|err| format!("create scratch dir: {err}"))?;
    let scratch_db = scratch.join("schema.db");

    let result = generate_schema(&scratch_db).and_then(|generated| {
        let path = schema_file_path();
        if check {
            let current = std::fs::read_to_string(&path)
                .map_err(|err| format!("read {}: {err}", path.display()))?;
            if current.trim_end() == generated.trim_end() {
                println!("{} is up to date", SCHEMA_PATH);
                return Ok(());
            }
            return Err(format!(
                "{} is out of date — run `cargo run --bin xtask -- schema`",
                SCHEMA_PATH
            ));
        }
        std::fs::write(&path, generated)
            .map_err(|err| format!("write {}: {err}", path.display()))?;
        println!("wrote {}", path.display());
        Ok(())
    });

    let _ = std::fs::remove_dir_all(&scratch);
    result
}

/// Apply the embedded migrations to a scratch db (via the app's own `db::open`)
/// and run `diesel print-schema` on it.
fn generate_schema(scratch_db: &Path) -> Result<String, String> {
    let scratch_path_str = source_path(scratch_db)?;
    let conn = db::open(scratch_db).map_err(|err| format!("open scratch db: {err}"))?;
    drop(conn);

    let output = Command::new("diesel")
        .args([
            "print-schema",
            "--database-url",
            &scratch_path_str,
            // `INTEGER PRIMARY KEY` columns are rowid aliases; detect them as
            // `BigInt` so the generated pk types match the `BIGINT` columns.
            "--sqlite-integer-primary-key-is-bigint",
        ])
        .output()
        .map_err(|err| {
            format!(
                "run `diesel print-schema` (install the CLI with \
                 `cargo install diesel_cli --no-default-features --features sqlite --locked`): {err}"
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "`diesel print-schema` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let body = String::from_utf8(output.stdout)
        .map_err(|err| format!("print-schema output is not UTF-8: {err}"))?;
    Ok(format!("{SCHEMA_HEADER}\n\n{}\n", body.trim_end_matches('\n')))
}

fn seed(args: &[String]) -> Result<(), String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut force = false;
    for arg in args {
        if arg == "--force" {
            force = true;
        } else if arg.starts_with('-') {
            return Err(format!("unexpected flag `{arg}`"));
        } else if data_dir.is_none() {
            data_dir = Some(PathBuf::from(arg));
        } else {
            return Err(format!("unexpected extra argument `{arg}`"));
        }
    }
    let data_dir = data_dir.ok_or_else(|| "usage: xtask seed <data_dir> [--force]".to_owned())?;

    let default_dir = default_data_dir();
    if !force && paths_refer_to_same_dir(&data_dir, &default_dir) {
        return Err(format!(
            "refusing to seed the default user data dir ({}); pass an isolated dir or --force",
            default_dir.display()
        ));
    }

    let config = Config::for_data_dir(data_dir.clone());
    std::fs::create_dir_all(config.imports_dir())
        .map_err(|err| format!("create imports dir: {err}"))?;
    std::fs::create_dir_all(config.model_photos_dir())
        .map_err(|err| format!("create model photos dir: {err}"))?;
    let mut conn = db::open(&config.db_path).map_err(|err| format!("open db: {err}"))?;

    let existing_flights: i64 = flight::table
        .count()
        .get_result(&mut conn)
        .map_err(|err| format!("count existing flights: {err}"))?;
    if existing_flights > 0 && !force {
        return Err(format!(
            "{} already contains {existing_flights} flight(s); pass a fresh dir or --force",
            config.db_path.display()
        ));
    }

    seed_fixture(&mut conn, &config.imports_dir(), &config.model_photos_dir())
        .map_err(|err| format!("insert fixture rows: {err}"))?;
    println!("seeded {}", config.db_path.display());
    Ok(())
}

fn seed_fixture(
    conn: &mut SqliteConnection,
    imports_dir: &Path,
    photos_dir: &Path,
) -> Result<(), diesel::result::Error> {
    let now = Utc::now().naive_utc();
    let complete_dir = imports_dir.join("1_edgetx").to_string_lossy().into_owned();
    let error_dir = imports_dir.join("2_vbar-cloud").to_string_lossy().into_owned();
    let stopped_dir = imports_dir.join("3_vbar-cloud").to_string_lossy().into_owned();

    conn.transaction(|conn| {
        let complete_id: i64 = diesel::insert_into(import::table)
            .values((
                import::format.eq("edgetx"),
                import::description.eq(Some("SD card backup")),
                import::raw_data_path.eq(&complete_dir),
                import::created_at.eq(now - TimeDelta::days(3)),
                import::updated_at.eq(now - TimeDelta::days(3)),
                import::status.eq(ImportStatus::Complete.as_str()),
                import::warnings.eq(Some(r#"["1 short bench log skipped"]"#)),
                import::finished_at.eq(Some(now - TimeDelta::days(3))),
            ))
            .returning(import::id)
            .get_result(conn)?;

        let _error_id: i64 = diesel::insert_into(import::table)
            .values((
                import::format.eq("vbar-cloud"),
                import::description.eq(Some("VBar Cloud sync")),
                import::raw_data_path.eq(&error_dir),
                import::created_at.eq(now - TimeDelta::hours(12)),
                import::updated_at.eq(now - TimeDelta::hours(12)),
                import::status.eq(ImportStatus::Error.as_str()),
                import::error_message.eq(Some("Login failed: invalid credentials")),
                import::finished_at.eq(Some(now - TimeDelta::hours(12))),
            ))
            .returning(import::id)
            .get_result(conn)?;

        let _stopped_id: i64 = diesel::insert_into(import::table)
            .values((
                import::format.eq("vbar-cloud"),
                import::description.eq(None::<&str>),
                import::raw_data_path.eq(&stopped_dir),
                import::created_at.eq(now - TimeDelta::hours(2)),
                import::updated_at.eq(now - TimeDelta::hours(2)),
                import::status.eq(ImportStatus::Stopped.as_str()),
                import::message.eq(Some("Downloading flight 250 of 569…")),
                import::processed.eq(Some(250)),
                import::total.eq(Some(569)),
                import::warnings.eq(Some(r#"["1 short bench log skipped","2 rows missing voltage"]"#)),
                import::finished_at.eq(Some(now - TimeDelta::hours(2))),
            ))
            .returning(import::id)
            .get_result(conn)?;

        let logo700: i64 = diesel::insert_into(model::table)
            .values((
                model::name.eq("Logo 700"),
                model::maintenance_interval.eq(Some(20.0)),
                model::import_id.eq(Some(complete_id)),
                model::created_at.eq(now),
                model::updated_at.eq(now),
            ))
            .returning(model::id)
            .get_result(conn)?;

        let logo550: i64 = diesel::insert_into(model::table)
            .values((
                model::name.eq("Logo 550SX"),
                model::maintenance_interval.eq(Some(15.0)),
                model::import_id.eq(Some(complete_id)),
                model::created_at.eq(now),
                model::updated_at.eq(now),
            ))
            .returning(model::id)
            .get_result(conn)?;

        let oxy3: i64 = diesel::insert_into(model::table)
            .values((
                model::name.eq("Oxy 3"),
                model::maintenance_interval.eq(None::<f64>),
                model::import_id.eq(Some(complete_id)),
                model::created_at.eq(now),
                model::updated_at.eq(now),
            ))
            .returning(model::id)
            .get_result(conn)?;

        let goblin_raw: i64 = diesel::insert_into(model::table)
            .values((
                model::name.eq("Goblin Raw 700"),
                model::maintenance_interval.eq(Some(25.0)),
                model::import_id.eq(Some(complete_id)),
                model::created_at.eq(now),
                model::updated_at.eq(now),
            ))
            .returning(model::id)
            .get_result(conn)?;

        let goosky_s2: i64 = diesel::insert_into(model::table)
            .values((
                model::name.eq("Goosky S2"),
                model::maintenance_interval.eq(None::<f64>),
                model::import_id.eq(Some(complete_id)),
                model::created_at.eq(now),
                model::updated_at.eq(now),
            ))
            .returning(model::id)
            .get_result(conn)?;

        // Seed initial import aliases for each model, plus an extra alias on Logo 700
        // and one ignored model rule so both Model Detail and the Import Rules card
        // can be inspected immediately on seeded data.
        let seeded_rules: &[(&str, Option<i64>)] = &[
            ("Logo 700", Some(logo700)),
            ("L700_TX16S", Some(logo700)),
            ("Logo 550SX", Some(logo550)),
            ("Oxy 3", Some(oxy3)),
            ("Goblin Raw 700", Some(goblin_raw)),
            ("Goosky S2", Some(goosky_s2)),
            ("Bench Test", None),
        ];
        for &(source_name, target_model_id) in seeded_rules {
            let source_key = import_rules::normalize_source_key(source_name);
            diesel::insert_into(model_import_rule::table)
                .values((
                    model_import_rule::source_key.eq(source_key),
                    model_import_rule::source_name.eq(source_name),
                    model_import_rule::target_model_id.eq(target_model_id),
                    model_import_rule::created_at.eq(now),
                    model_import_rule::updated_at.eq(now),
                ))
                .execute(conn)?;
        }

        // Seed sample model photos on Logo 700 so the Model Detail hero banner,
        // photo gallery, cover picker, and Flight Detail banner can be visually inspected.
        let sample_photos = [
            ("seed_logo700_canopy.bmp", "Logo700_field.bmp", [0xc4u8, 0xfa, 0x00], [0x14, 0x18, 0x1f], true),
            ("seed_logo700_bench.bmp", "Logo700_bench.bmp", [0x29u8, 0xa8, 0xe0], [0x12, 0x14, 0x1a], false),
            ("seed_logo700_dusk.bmp", "Logo700_dusk.bmp", [0xe8u8, 0x00, 0x3a], [0x16, 0x13, 0x1e], false),
        ];
        for (filename, original_name, accent, base, is_cover) in sample_photos {
            let bmp = make_sample_bmp(320, 200, accent, base);
            let _ = std::fs::write(photos_dir.join(filename), bmp);
            diesel::insert_into(model_photo::table)
                .values((
                    model_photo::model_id.eq(logo700),
                    model_photo::filename.eq(filename),
                    model_photo::original_name.eq(original_name),
                    model_photo::created_at.eq(now),
                    model_photo::is_cover.eq(is_cover),
                ))
                .execute(conn)?;
        }

        let pack_a: i64 = diesel::insert_into(battery::table)
            .values((
                battery::name.eq("SLS 5000 12S #1"),
                battery::capacity.eq(5000),
                battery::cells.eq(12),
                battery::import_id.eq(Some(complete_id)),
                battery::created_at.eq(now),
                battery::updated_at.eq(now),
            ))
            .returning(battery::id)
            .get_result(conn)?;

        let pack_b: i64 = diesel::insert_into(battery::table)
            .values((
                battery::name.eq("Tattu 4000 6S #2"),
                battery::capacity.eq(4000),
                battery::cells.eq(6),
                battery::import_id.eq(Some(complete_id)),
                battery::created_at.eq(now),
                battery::updated_at.eq(now),
            ))
            .returning(battery::id)
            .get_result(conn)?;

        let pack_c: i64 = diesel::insert_into(battery::table)
            .values((
                battery::name.eq("Gens Ace 1800 4S #1"),
                battery::capacity.eq(1800),
                battery::cells.eq(4),
                battery::import_id.eq(Some(complete_id)),
                battery::created_at.eq(now),
                battery::updated_at.eq(now),
            ))
            .returning(battery::id)
            .get_result(conn)?;

        // Two most recent Logo 700 flights are a continuation pair (same pack, 75 s
        // motor-off pause, carried-over charge counter) so Flight Detail's "Merge with
        // previous" flow is immediately exercisable on seeded data.
        let base_recent = now - TimeDelta::hours(2);
        let flights: [(
            i64,
            Option<i64>,
            chrono::NaiveDateTime,
            i64,
            Option<i64>,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<(i64, f64)>, // (cells, charge_offset) for synthetic telemetry
        ); 8] = [
            (logo700, Some(pack_a), base_recent + TimeDelta::seconds(255), 145, Some(2200), Some(3840.5), Some(84.2), Some(44.35), Some(3420.0), Some((12, 1850.0))),
            (logo700, Some(pack_a), base_recent, 180, Some(2180), Some(3610.0), Some(78.5), Some(45.10), Some(1850.0), Some((12, 0.0))),
            (logo550, Some(pack_b), now - TimeDelta::hours(26), 360, Some(2450), Some(2120.4), Some(96.4), Some(21.85), Some(2850.0), Some((6, 0.0))),
            (logo700, Some(pack_a), now - TimeDelta::hours(52), 325, Some(2210), Some(4015.2), Some(88.6), Some(44.10), Some(3560.0), Some((12, 0.0))),
            (oxy3, Some(pack_c), now - TimeDelta::hours(78), 240, Some(3400), Some(890.0), Some(58.0), Some(14.90), Some(1180.0), Some((4, 0.0))),
            (logo550, Some(pack_b), now - TimeDelta::hours(120), 345, Some(2410), Some(1980.0), Some(89.2), Some(22.05), Some(2710.0), None),
            (logo700, Some(pack_a), now - TimeDelta::hours(240), 300, Some(2190), Some(3720.0), Some(82.0), Some(44.50), Some(3300.0), None),
            (oxy3, None, now - TimeDelta::hours(800), 215, None, None, None, None, None, None),
        ];

        for (
            model_id,
            battery_id,
            flown_at,
            duration,
            max_rpm,
            max_power,
            max_current,
            min_voltage,
            charge_used,
            telemetry_cfg,
        ) in flights
        {
            let flight_id: i64 = diesel::insert_into(flight::table)
                .values((
                    flight::model_id.eq(model_id),
                    flight::battery_id.eq(battery_id),
                    flight::import_id.eq(Some(complete_id)),
                    flight::date.eq(flown_at),
                    flight::duration.eq(duration),
                    flight::max_rpm.eq(max_rpm),
                    flight::max_power.eq(max_power),
                    flight::max_current.eq(max_current),
                    flight::min_voltage.eq(min_voltage),
                    flight::charge_used.eq(charge_used),
                    flight::created_at.eq(flown_at),
                    flight::updated_at.eq(flown_at),
                ))
                .returning(flight::id)
                .get_result(conn)?;

            if let Some((cells, charge_offset)) = telemetry_cfg {
                let target_rpm = max_rpm.unwrap_or(2100) as f64;
                let peak_current = max_current.unwrap_or(80.0);
                let total_charge = charge_used.unwrap_or(2000.0) - charge_offset;
                seed_telemetry_points(
                    conn,
                    flight_id,
                    flown_at,
                    duration,
                    cells,
                    target_rpm,
                    peak_current,
                    charge_offset,
                    total_charge.max(100.0),
                )?;
            }
        }

        // Additional deterministic historical sessions spread across the current and prior
        // year (including a 6-day summer best streak and varied daily flight counts 1..=7)
        // so the dashboard's Flight Activity heatmap, year pills, and daily streak card
        // render richly in isolated visual runs without adding heavy telemetry rows.
        let activity_sessions: &[(i64, usize)] = &[
            (18, 2), (24, 4), (31, 1), (42, 3), (50, 5), (63, 2), (77, 6), (91, 3),
            (110, 4), (124, 2), (140, 7), (141, 4), (142, 3), (143, 5), (144, 2), (145, 4),
            (168, 3), (185, 5), (203, 2), (220, 6), (245, 1), (270, 4), (295, 2), (320, 3),
            (380, 4), (410, 2), (455, 5), (490, 3), (530, 6), (575, 2),
        ];
        let fleet = [
            (logo700, Some(pack_a), 330i64, 2200i64, 3920.0f64, 3380.0f64),
            (logo550, Some(pack_b), 355i64, 2420i64, 2140.0f64, 2810.0f64),
            (oxy3, Some(pack_c), 245i64, 3380i64, 880.0f64, 1140.0f64),
            (goblin_raw, Some(pack_a), 315i64, 2150i64, 4180.0f64, 3620.0f64),
            (goosky_s2, Some(pack_c), 210i64, 4200i64, 310.0f64, 520.0f64),
        ];
        for (idx, &(days_ago, count)) in activity_sessions.iter().enumerate() {
            let day_base = now - TimeDelta::days(days_ago);
            for slot in 0..count {
                let (model_id, battery_id, duration, max_rpm, max_power, charge_used) =
                    fleet[(idx + slot) % fleet.len()];
                let flown_at = day_base - TimeDelta::minutes((slot as i64) * 18);
                diesel::insert_into(flight::table)
                    .values((
                        flight::model_id.eq(model_id),
                        flight::battery_id.eq(battery_id),
                        flight::import_id.eq(Some(complete_id)),
                        flight::date.eq(flown_at),
                        flight::duration.eq(duration + ((slot as i64) * 7)),
                        flight::max_rpm.eq(Some(max_rpm)),
                        flight::max_power.eq(Some(max_power)),
                        flight::charge_used.eq(Some(charge_used)),
                        flight::created_at.eq(flown_at),
                        flight::updated_at.eq(flown_at),
                    ))
                    .execute(conn)?;
            }
        }
        Ok(())
    })
}

/// Insert realistic 1 Hz helicopter telemetry curves (spool-up, 3D load pulses,
/// voltage sag, temperature rise, cumulative charge, and spool-down) for seeded flights.
#[allow(clippy::too_many_arguments)]
fn seed_telemetry_points(
    conn: &mut SqliteConnection,
    flight_id: i64,
    start: chrono::NaiveDateTime,
    duration_secs: i64,
    cells: i64,
    target_rpm: f64,
    peak_current: f64,
    charge_offset: f64,
    charge_delta: f64,
) -> Result<(), diesel::result::Error> {
    let rest_v = cells as f64 * 4.15;
    let end_v = cells as f64 * 3.75;
    let steps = duration_secs.max(10);
    let mut rows = Vec::with_capacity(steps as usize + 1);

    for s in 0..=steps {
        let f = s as f64 / steps as f64;
        // Smooth spool-up (first 6%) and spool-down (last 6%).
        let envelope = if f < 0.06 {
            (f / 0.06).clamp(0.0, 1.0)
        } else if f > 0.94 {
            ((1.0 - f) / 0.06).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let maneuver = (s as f64 * 0.23).sin() * 0.35 + (s as f64 * 0.61).cos() * 0.20;
        let load = (0.42 + maneuver).clamp(0.08, 1.0) * envelope;
        let current = if s == 0 { 0.4 } else { 1.2 + load * (peak_current - 1.2) };
        let sag = (current / peak_current.max(1.0)) * (cells as f64 * 0.22);
        let voltage = (rest_v - (rest_v - end_v) * f - sag).max(cells as f64 * 3.3);
        let headspeed = if s == 0 {
            0
        } else {
            (target_rpm * envelope * (0.96 + 0.04 * (s as f64 * 0.17).cos())).round() as i64
        };
        let pwm = (envelope * (68.0 + 18.0 * load)).round().clamp(0.0, 100.0) as i64;
        let temp = 28.0 + 24.0 * f + 2.5 * load;
        let charge_used = charge_offset + charge_delta * f;

        rows.push((
            flight_telemetry_point::flight_id.eq(flight_id),
            flight_telemetry_point::timestamp.eq(start + TimeDelta::seconds(s)),
            flight_telemetry_point::current.eq((current * 10.0).round() / 10.0),
            flight_telemetry_point::voltage.eq((voltage * 100.0).round() / 100.0),
            flight_telemetry_point::charge_used.eq(charge_used.round()),
            flight_telemetry_point::headspeed.eq(headspeed),
            flight_telemetry_point::pwm.eq(pwm),
            flight_telemetry_point::temp.eq((temp * 10.0).round() / 10.0),
        ));
    }

    diesel::insert_into(flight_telemetry_point::table)
        .values(&rows)
        .execute(conn)?;
    Ok(())
}

fn paths_refer_to_same_dir(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(ca), Ok(cb)) => ca == cb,
        _ => a == b,
    }
}

fn schema_file_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(SCHEMA_PATH)
}

fn source_path(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("path is not valid UTF-8: {}", path.display()))
}

/// Generate a minimal valid 24-bit uncompressed BMP image with a crisp geometric
/// gradient so seeded model photos render cleanly in Rune without external assets.
fn make_sample_bmp(width: u32, height: u32, accent_rgb: [u8; 3], base_rgb: [u8; 3]) -> Vec<u8> {
    let row_stride = (width * 3).div_ceil(4) * 4;
    let pixel_bytes = row_stride * height;
    let file_size = 54 + pixel_bytes;
    let mut buf = Vec::with_capacity(file_size as usize);

    // BITMAPFILEHEADER (14 bytes)
    buf.extend_from_slice(b"BM");
    buf.extend_from_slice(&file_size.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&54u32.to_le_bytes());

    // BITMAPINFOHEADER (40 bytes)
    buf.extend_from_slice(&40u32.to_le_bytes());
    buf.extend_from_slice(&(width as i32).to_le_bytes());
    buf.extend_from_slice(&(height as i32).to_le_bytes());
    buf.extend_from_slice(&1u16.to_le_bytes());
    buf.extend_from_slice(&24u16.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&pixel_bytes.to_le_bytes());
    buf.extend_from_slice(&2835i32.to_le_bytes());
    buf.extend_from_slice(&2835i32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());
    buf.extend_from_slice(&0u32.to_le_bytes());

    let pad = (row_stride - width * 3) as usize;
    for y in 0..height {
        let fy = y as f32 / height.max(1) as f32;
        for x in 0..width {
            let fx = x as f32 / width.max(1) as f32;
            let stripe = ((fx * 0.65 + fy * 0.35 - 0.5).abs() < 0.08) as u8;
            let t = if stripe == 1 { 0.85 } else { (fx * 0.35 + fy * 0.25).clamp(0.0, 0.45) };
            let r = (base_rgb[0] as f32 * (1.0 - t) + accent_rgb[0] as f32 * t) as u8;
            let g = (base_rgb[1] as f32 * (1.0 - t) + accent_rgb[1] as f32 * t) as u8;
            let b = (base_rgb[2] as f32 * (1.0 - t) + accent_rgb[2] as f32 * t) as u8;
            // BMP stores BGR bottom-up.
            buf.extend_from_slice(&[b, g, r]);
        }
        buf.extend(std::iter::repeat_n(0u8, pad));
    }
    buf
}
