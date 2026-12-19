//! Display formatting, mirroring `apps/frontend/src/lib/format.ts` so the native app
//! reads like the web UI.

use chrono::{DateTime, Local};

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

/// Backend ISO timestamps (`2025-06-01T12:34:56.000Z`) → local `"DD.MM.YYYY, HH:MM:SS"`,
/// matching the web's `de-CH` `toLocaleString`. Falls back to the raw string if unparseable.
pub fn timestamp(iso: &str) -> String {
    match DateTime::parse_from_rfc3339(iso) {
        Ok(dt) => dt.with_timezone(&Local).format("%d.%m.%Y, %H:%M:%S").to_string(),
        Err(_) => iso.to_owned(),
    }
}

/// `formatOptional(maxRPM, v => v.toLocaleString() + " rpm")` — comma thousands, `"5,918 rpm"`.
pub fn rpm(value: Option<i64>) -> String {
    let Some(value) = value else { return em_dash() };
    let digits = value.unsigned_abs().to_string();
    let mut grouped = String::new();
    for (i, ch) in digits.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            grouped.push(',');
        }
        grouped.push(ch);
    }
    let grouped: Vec<char> = grouped.chars().rev().collect();
    let sign = if value < 0 { "-" } else { "" };
    format!("{sign}{} rpm", grouped.into_iter().collect::<String>())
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
