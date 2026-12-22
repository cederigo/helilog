//! Import pipeline types — Rust port of `apps/backend/src/import/import.types.ts`.
//!
//! A parser turns raw files (EdgeTX CSVs, …) into a [`ParsedImport`]; the persist
//! layer turns that into db rows. Everything here is plain data — no I/O, no Diesel.

use chrono::{Local, NaiveDateTime, TimeZone};

/// Radio-local wall clock → the db's UTC-naive storage. The CSV timestamps (and the
/// manual form's date field) are the user's wall time; the db layer stores UTC (see
/// [`crate::format::timestamp`] for the local-time rendering back).
///
/// Mirrors the web's local `new Date(\`${date}T${time}\`)` + Prisma UTC storage:
/// single → that instant; ambiguous (fall-back hour) → the earlier one; none
/// (spring-forward gap — a timestamp the radio never showed) → treat as UTC.
pub fn local_naive_to_utc(naive: NaiveDateTime) -> NaiveDateTime {
    Local
        .from_local_datetime(&naive)
        .earliest()
        .map(|local| local.naive_utc())
        .unwrap_or(naive)
}

/// One ~1 Hz telemetry sample of a flight.
#[derive(Debug, Clone, PartialEq)]
pub struct ParsedTelemetryPoint {
    /// UTC naive (the db layer's storage convention; parsers convert from radio-local).
    pub timestamp: NaiveDateTime,
    /// ESC current, A.
    pub current: f64,
    /// Pack voltage, V.
    pub voltage: f64,
    /// mAh consumed, cumulative (the ESC counter's running value).
    pub charge_used: f64,
    /// Rotor speed, rpm.
    pub headspeed: i64,
    /// Throttle %, always 0 for sources without a PWM channel.
    pub pwm: i64,
    /// ESC temperature, °C.
    pub temp: f64,
}

/// One parsed flight: aggregates plus (for ESC-telemetry sources) its telemetry.
///
/// The aggregate fields are `None` when the source column was absent or the data
/// cannot support the metric — the persist layer stores them as nullable columns.
#[derive(Debug, Clone)]
pub struct ParsedFlight {
    /// Flight start (first telemetry sample), UTC naive.
    pub date: NaiveDateTime,
    /// Duration in seconds (spinning time, or the full session span as a fallback).
    pub duration: i64,
    /// Links to [`ParsedModel::name`].
    pub model_name: String,
    pub min_voltage: Option<f64>,
    pub max_current: Option<f64>,
    pub max_power: Option<f64>,
    pub max_rpm: Option<i64>,
    pub charge_used: Option<f64>,
    /// Empty for flights detected without ESC telemetry (fallback span only).
    pub telemetry: Vec<ParsedTelemetryPoint>,
    /// Links to [`ParsedBattery::name`] when the source names a pack.
    pub battery_name: Option<String>,
    /// The source's own flight identifier (VBar Cloud: `"F<flightno>"`), used as
    /// the join key between a battery's flight list and its flights. `None` for
    /// sources without such an id (EdgeTX).
    pub source_id: Option<String>,
    /// Content/ID-based source fingerprints persisted in `flight_source` for
    /// deduplication across re-imports (e.g. `"edgetx:sha256:<hex>"` per CSV file,
    /// or `"vbar:F<flightno>"`). Multiple entries when continuation logs were folded.
    pub fingerprints: Vec<String>,
}

/// A model referenced by the parsed flights (resolved-or-created at persist time).
#[derive(Debug, Clone)]
pub struct ParsedModel {
    pub name: String,
}

/// A battery referenced by the parsed flights (upserted by name at persist time).
#[derive(Debug, Clone)]
pub struct ParsedBattery {
    pub name: String,
    /// Capacity in mAh.
    pub capacity: i64,
    pub cells: Option<i64>,
}

/// A parser's full output: the models, flights and batteries to persist.
#[derive(Debug, Clone, Default)]
pub struct ParsedImport {
    pub models: Vec<ParsedModel>,
    pub flights: Vec<ParsedFlight>,
    pub batteries: Vec<ParsedBattery>,
}

/// Decode the `import.warnings` column (a JSON-encoded `string[]` or null) — the
/// frontend's `parseWarnings` (`apps/frontend/src/components/import/warnings.ts`).
pub fn parse_warnings(raw: Option<&str>) -> Vec<String> {
    let Some(raw) = raw else { return Vec::new() };
    let parsed: serde_json::Value = match serde_json::from_str(raw) {
        Ok(value) => value,
        Err(_) => return Vec::new(),
    };
    parsed
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_warnings_decodes_json_array() {
        let raw = r#"["one warning", "another"]"#;
        assert_eq!(parse_warnings(Some(raw)), vec!["one warning", "another"]);
    }

    #[test]
    fn parse_warnings_handles_null_and_garbage() {
        assert!(parse_warnings(None).is_empty());
        assert!(parse_warnings(Some("")).is_empty());
        assert!(parse_warnings(Some("not json")).is_empty());
        // Non-string items are filtered out, like the frontend's type guard.
        assert_eq!(parse_warnings(Some(r#"["ok", 42]"#)), vec!["ok"]);
    }
}
