//! Display formatting, mirroring `apps/frontend/src/lib/format.ts` so the native app
//! reads like the web UI.

use chrono::{Local, NaiveDateTime, TimeZone};

/// `formatDuration`: seconds → `"Xm Ys"`.
pub fn duration(seconds: i64) -> String {
    format!("{}m {}s", seconds / 60, seconds % 60)
}

/// `formatTotalDuration`: hour-scale totals → `"Xh YYm"`, falling back to `"Xm Ys"`.
pub fn total_duration(seconds: i64) -> String {
    let hours = seconds / 3600;
    let minutes = (seconds % 3600) / 60;
    if hours > 0 {
        format!("{hours}h {minutes:02}m")
    } else {
        duration(seconds)
    }
}

/// Stat-card "Total Hours": `totalHours.toFixed(2)` + `"h"`.
pub fn hours(value: f64) -> String {
    format!("{value:.2}h")
}

/// Stat-card "Avg Duration": seconds → one-decimal minutes.
pub fn avg_duration_minutes(seconds: f64) -> String {
    format!("{:.1} min", seconds / 60.0)
}

/// Stored UTC naive timestamps (the db layer's `NaiveDateTime` columns) → local
/// `"DD.MM.YYYY, HH:MM:SS"`, matching the web's `de-CH` `toLocaleString`.
pub fn timestamp(value: NaiveDateTime) -> String {
    Local
        .from_utc_datetime(&value)
        .format("%d.%m.%Y, %H:%M:%S")
        .to_string()
}

/// Stored UTC naive timestamps → local `"DD.MM.YYYY"` (matching JS `toLocaleDateString`).
pub fn date(value: NaiveDateTime) -> String {
    Local
        .from_utc_datetime(&value)
        .format("%d.%m.%Y")
        .to_string()
}

/// Optional maintenance interval in hours: `"20 h"`, `"12.5 h"`, or `"—"`.
pub fn maintenance_interval(value: Option<f64>) -> String {
    value.map(|v| format!("{v} h")).unwrap_or_else(em_dash)
}

/// Stored UTC naive timestamps → local `"HH:MM:SS"` for telemetry chart axes and tooltips.
pub fn time_hms(value: NaiveDateTime) -> String {
    Local
        .from_utc_datetime(&value)
        .format("%H:%M:%S")
        .to_string()
}

/// `formatOptional(cellsDetected, v => `${v}S`)`.
pub fn cells(value: Option<i64>) -> String {
    value.map(|v| format!("{v}S")).unwrap_or_else(em_dash)
}

/// `formatOptional(maxCurrent, v => v.toFixed(1) + " A")`.
pub fn current(value: Option<f64>) -> String {
    value.map(|v| format!("{v:.1} A")).unwrap_or_else(em_dash)
}

/// `formatOptional(minVoltage, v => v.toFixed(2) + " V")`.
pub fn voltage(value: Option<f64>) -> String {
    value.map(|v| format!("{v:.2} V")).unwrap_or_else(em_dash)
}

/// `formatOptional(maxRPM, v => v.toLocaleString() + " rpm")` — comma thousands, `"5,918 rpm"`.
pub fn rpm(value: Option<i64>) -> String {
    let Some(value) = value else { return em_dash() };
    format!("{} rpm", grouped_int(value))
}

/// Comma-grouped integer (JS `toLocaleString` for en/US style used by `rpm`).
pub fn grouped_int(value: i64) -> String {
    let digits = value.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let grouped: String = grouped.chars().rev().collect();
    if value < 0 {
        format!("-{grouped}")
    } else {
        grouped
    }
}

/// `formatOptional(maxPower, v => v.toFixed(1) + " W")`.
pub fn power(value: Option<f64>) -> String {
    value.map(|v| format!("{v:.1} W")).unwrap_or_else(em_dash)
}

/// `formatOptional(chargeUsed, v => Math.round(v) + " mAh")`.
pub fn charge(value: Option<f64>) -> String {
    value.map(|v| format!("{} mAh", v.round() as i64)).unwrap_or_else(em_dash)
}

/// The web's `formatOptional` placeholder for missing values.
fn em_dash() -> String {
    "—".to_owned()
}
