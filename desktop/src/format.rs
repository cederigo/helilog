//! Display formatting, mirroring `apps/frontend/src/lib/format.ts` so the native app
//! reads like the web UI.

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone};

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

/// Stored UTC naive timestamps → local `"Aug 2025"` for model hero banner subtitles.
pub fn month_year(value: NaiveDateTime) -> String {
    Local
        .from_utc_datetime(&value)
        .format("%b %Y")
        .to_string()
}

/// Stored UTC naive timestamps → local `"Dec 20, 2026 · 16:42"` for flight hero banners.
pub fn flight_banner_timestamp(value: NaiveDateTime) -> String {
    Local
        .from_utc_datetime(&value)
        .format("%b %d, %Y · %H:%M")
        .to_string()
}

/// Local calendar date for activity tooltips and headings: `"Sun, 20 Dec 2026"`.
pub fn naive_date_long(date: NaiveDate) -> String {
    date.format("%a, %d %b %Y").to_string()
}

/// Daily streak readout: `"1 day"`, `"3 days"`, `"0 days"`.
pub fn streak_days(days: i64) -> String {
    format!("{days} {}", if days == 1 { "day" } else { "days" })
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

/// Human-readable age of a model derived from its first flight date relative to today
/// (in the pilot's local calendar), e.g. `"1 year, 4 months"`, `"3 months, 12 days"`,
/// `"5 days"`, or `"< 1 day"`.
pub fn model_age(first_flight: NaiveDateTime) -> String {
    model_age_as_of(first_flight, Local::now().date_naive())
}

/// Compact aviation-style age for hero banner subtitles, e.g. `"1y 4m"`, `"3m 11d"`,
/// `"14d"`, or `"< 1d"`.
pub fn model_age_short(first_flight: NaiveDateTime) -> String {
    model_age_short_as_of(first_flight, Local::now().date_naive())
}

/// Pure helper for [`model_age_short`] accepting an explicit local `today` date for testing.
pub fn model_age_short_as_of(first_flight: NaiveDateTime, today: NaiveDate) -> String {
    let first_date = Local.from_utc_datetime(&first_flight).date_naive();
    let (years, months, days) = calendar_diff(first_date, today);
    if years >= 1 {
        if months == 0 {
            format!("{years}y")
        } else {
            format!("{years}y {months}m")
        }
    } else if months >= 1 {
        if days == 0 {
            format!("{months}m")
        } else {
            format!("{months}m {days}d")
        }
    } else if days >= 1 {
        format!("{days}d")
    } else {
        "< 1d".to_owned()
    }
}

/// Pure helper for [`model_age`] accepting an explicit local `today` date for testing.
pub fn model_age_as_of(first_flight: NaiveDateTime, today: NaiveDate) -> String {
    let first_date = Local.from_utc_datetime(&first_flight).date_naive();
    let (years, months, days) = calendar_diff(first_date, today);
    let plural = |n: u32, unit: &str| {
        if n == 1 {
            format!("{n} {unit}")
        } else {
            format!("{n} {unit}s")
        }
    };
    if years >= 1 {
        if months == 0 {
            plural(years, "year")
        } else {
            format!("{}, {}", plural(years, "year"), plural(months, "month"))
        }
    } else if months >= 1 {
        if days == 0 {
            plural(months, "month")
        } else {
            format!("{}, {}", plural(months, "month"), plural(days, "day"))
        }
    } else if days >= 1 {
        plural(days, "day")
    } else {
        "< 1 day".to_owned()
    }
}

fn calendar_diff(from: NaiveDate, to: NaiveDate) -> (u32, u32, u32) {
    if to <= from {
        return (0, 0, 0);
    }
    let mut years = to.year() - from.year();
    let mut months = to.month() as i32 - from.month() as i32;
    let mut days = to.day() as i32 - from.day() as i32;
    if days < 0 {
        months -= 1;
        let (prev_y, prev_m) = if to.month() == 1 {
            (to.year() - 1, 12)
        } else {
            (to.year(), to.month() - 1)
        };
        days += days_in_month(prev_y, prev_m) as i32;
    }
    if months < 0 {
        years -= 1;
        months += 12;
    }
    (years.max(0) as u32, months.max(0) as u32, days.max(0) as u32)
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let next = if month == 12 {
        NaiveDate::from_ymd_opt(year + 1, 1, 1)
    } else {
        NaiveDate::from_ymd_opt(year, month + 1, 1)
    };
    next.and_then(|d| d.pred_opt()).map_or(30, |d| d.day())
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::NaiveTime;

    fn local_noon_utc(y: i32, m: u32, d: u32) -> NaiveDateTime {
        let dt = NaiveDate::from_ymd_opt(y, m, d)
            .expect("valid date")
            .and_time(NaiveTime::from_hms_opt(12, 0, 0).expect("noon"));
        dt.and_local_timezone(Local)
            .earliest()
            .map_or(dt, |t| t.naive_utc())
    }

    #[test]
    fn model_age_formats_days_months_and_years() {
        let today = NaiveDate::from_ymd_opt(2026, 12, 21).unwrap();
        assert_eq!(model_age_as_of(local_noon_utc(2026, 12, 21), today), "< 1 day");
        assert_eq!(model_age_as_of(local_noon_utc(2026, 12, 22), today), "< 1 day");
        assert_eq!(model_age_as_of(local_noon_utc(2026, 12, 20), today), "1 day");
        assert_eq!(model_age_as_of(local_noon_utc(2026, 12, 7), today), "14 days");
        assert_eq!(model_age_as_of(local_noon_utc(2026, 11, 21), today), "1 month");
        assert_eq!(
            model_age_as_of(local_noon_utc(2026, 9, 10), today),
            "3 months, 11 days"
        );
        assert_eq!(model_age_as_of(local_noon_utc(2025, 12, 21), today), "1 year");
        assert_eq!(
            model_age_as_of(local_noon_utc(2024, 9, 1), today),
            "2 years, 3 months"
        );
        assert_eq!(model_age_short_as_of(local_noon_utc(2026, 12, 21), today), "< 1d");
        assert_eq!(model_age_short_as_of(local_noon_utc(2026, 12, 7), today), "14d");
        assert_eq!(model_age_short_as_of(local_noon_utc(2026, 9, 10), today), "3m 11d");
        assert_eq!(model_age_short_as_of(local_noon_utc(2024, 9, 1), today), "2y 3m");
    }
}
