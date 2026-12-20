//! Stats domain — port of `apps/backend/src/stats/stats.service.ts`
//! (`getOverallStats`) + `stats.prisma.ts`, reading straight from the local db.
//!
//! Rounding mirrors the backend exactly: `totalHours = Math.round(totalSeconds / 3600
//! * 100) / 100`, `averageDuration = Math.round(totalSeconds / totalFlights)` (JS
//! `Math.round` and Rust `f64::round` agree for the non-negative values here).

use std::collections::{BTreeMap, HashMap};

use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, NaiveTime, TimeDelta, TimeZone};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::{flight, model};
use super::DbError;

/// Top-5 most-flown models (the backend slices to 5 before resolving names).
const TOP_MODELS_LIMIT: i64 = 5;

/// Mirrors `GET /api/stats`.
#[derive(Debug, Clone)]
pub struct DashboardStats {
    pub total_flights: i64,
    pub total_hours: f64,
    /// Average flight duration in seconds.
    pub average_duration: f64,
    pub flights_this_month: i64,
    pub top_models: Vec<TopModel>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct TopModel {
    pub id: i64,
    pub name: String,
    pub flight_count: i64,
}

/// Aggregated flight activity for a single local calendar date.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityDay {
    pub date: NaiveDate,
    pub flight_count: i64,
    pub total_duration: i64,
    /// Models flown on this day, sorted by flight count descending then name ascending.
    pub models: Vec<(String, i64)>,
}

/// Daily flying streak summary across all recorded flights (in local calendar days).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DailyStreaks {
    /// Consecutive active local days ending today, or yesterday if no flight is logged yet today.
    pub current_days: i64,
    /// Longest run of consecutive active local days across all history.
    pub best_days: i64,
}

/// All data needed to render the dashboard's GitHub-style flight activity heatmap and
/// top-level streak card.
#[derive(Debug, Clone, Default)]
pub struct ActivitySummary {
    pub days: BTreeMap<NaiveDate, ActivityDay>,
    /// Distinct years containing at least one flight, sorted newest-first.
    pub available_years: Vec<i32>,
    /// Most recent local date with at least one flight (globally).
    pub latest_active_date: Option<NaiveDate>,
    pub streaks: DailyStreaks,
}

impl ActivitySummary {
    /// Most recent local date with at least one flight in `year`.
    pub fn latest_active_date_in_year(&self, year: i32) -> Option<NaiveDate> {
        self.days
            .keys()
            .rev()
            .copied()
            .find(|date| date.year() == year)
    }
}

/// Overall dashboard stats, aggregating the whole `Flight` table (the backend loads
/// every flight summary and reduces in JS; at this scale SQL aggregation is equivalent
/// and keeps the work in the db).
pub fn dashboard_stats(conn: &mut SqliteConnection) -> Result<DashboardStats, DbError> {
    let total_flights: i64 = flight::table.count().get_result::<i64>(conn)?;
    // SUM over an empty table is NULL; the backend's reduce starts at 0. Typed raw
    // SQL keeps the read `i64` (Diesel's `sum` over a `BigInt` column widens to
    // `Numeric`, which would need a conversion the backend never does).
    let total_seconds: i64 =
        diesel::dsl::sql::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>>(
            "SELECT SUM(duration) FROM flight",
        )
        .get_result::<Option<i64>>(conn)?
        .unwrap_or(0);

    let total_hours = ((total_seconds as f64 / 3600.0) * 100.0).round() / 100.0;
    let average_duration = if total_flights > 0 {
        (total_seconds as f64 / total_flights as f64).round()
    } else {
        0.0
    };

    // Backend: `f.date >= startOfMonth` where startOfMonth is *local* midnight on the
    // 1st, compared as instants — so convert to UTC before comparing against the
    // stored (UTC) timestamps.
    let start_of_month = start_of_month_utc();
    let flights_this_month: i64 = flight::table
        .filter(flight::date.ge(start_of_month))
        .count()
        .get_result::<i64>(conn)?;

    // Most flights per model first. The backend breaks ties by row order (arbitrary);
    // `modelId` makes the pick deterministic at equal counts.
    let top: Vec<(i64, i64)> = flight::table
        .group_by(flight::model_id)
        .select((flight::model_id, diesel::dsl::count(flight::id)))
        .order_by((diesel::dsl::count(flight::id).desc(), flight::model_id))
        .limit(TOP_MODELS_LIMIT)
        .load::<(i64, i64)>(conn)?;

    // Resolve names and keep the backend's defensive filter: a top id without a model
    // row is dropped (FKs make this unreachable, but the shape mirrors the service).
    let ids: Vec<i64> = top.iter().map(|(id, _)| *id).collect();
    let named: HashMap<i64, String> = model::table
        .filter(model::id.eq_any(ids))
        .select((model::id, model::name))
        .load::<(i64, String)>(conn)?
        .into_iter()
        .collect();
    let top_models = top
        .iter()
        .filter_map(|(id, flight_count)| {
            named.get(id).map(|name| TopModel {
                id: *id,
                name: name.clone(),
                flight_count: *flight_count,
            })
        })
        .collect();

    Ok(DashboardStats {
        total_flights,
        total_hours,
        average_duration,
        flights_this_month,
        top_models,
    })
}

/// Aggregate daily flight activity, available years, and daily streaks across all flights.
///
/// Bucketing happens in Rust using the local timezone so late-evening flights and DST
/// transitions always land on the pilot's local calendar day.
pub fn flight_activity(conn: &mut SqliteConnection) -> Result<ActivitySummary, DbError> {
    flight_activity_as_of(conn, Local::now().date_naive())
}

fn flight_activity_as_of(
    conn: &mut SqliteConnection,
    today: NaiveDate,
) -> Result<ActivitySummary, DbError> {
    let rows: Vec<(NaiveDateTime, i64, String)> = flight::table
        .inner_join(model::table.on(flight::model_id.eq(model::id)))
        .select((flight::date, flight::duration, model::name))
        .load::<(NaiveDateTime, i64, String)>(conn)?;

    let mut acc: BTreeMap<NaiveDate, (i64, i64, HashMap<String, i64>)> = BTreeMap::new();
    for (utc_dt, duration, model_name) in rows {
        let local_date = Local.from_utc_datetime(&utc_dt).date_naive();
        let entry = acc
            .entry(local_date)
            .or_insert_with(|| (0, 0, HashMap::new()));
        entry.0 += 1;
        entry.1 += duration;
        *entry.2.entry(model_name).or_insert(0) += 1;
    }

    let mut days = BTreeMap::new();
    let mut years = std::collections::BTreeSet::new();
    for (date, (flight_count, total_duration, model_map)) in acc {
        years.insert(date.year());
        let mut models: Vec<(String, i64)> = model_map.into_iter().collect();
        models.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        days.insert(
            date,
            ActivityDay {
                date,
                flight_count,
                total_duration,
                models,
            },
        );
    }

    let available_years: Vec<i32> = years.into_iter().rev().collect();
    let latest_active_date = days.keys().next_back().copied();
    let streaks = compute_daily_streaks(&days, today);

    Ok(ActivitySummary {
        days,
        available_years,
        latest_active_date,
        streaks,
    })
}

fn compute_daily_streaks(days: &BTreeMap<NaiveDate, ActivityDay>, today: NaiveDate) -> DailyStreaks {
    let mut best_days: i64 = 0;
    let mut run: i64 = 0;
    let mut prev: Option<NaiveDate> = None;
    for &date in days.keys() {
        if prev.is_some_and(|p| p + TimeDelta::days(1) == date) {
            run += 1;
        } else {
            run = 1;
        }
        best_days = best_days.max(run);
        prev = Some(date);
    }

    let mut cursor = if days.contains_key(&today) {
        Some(today)
    } else {
        let yesterday = today - TimeDelta::days(1);
        days.contains_key(&yesterday).then_some(yesterday)
    };
    let mut current_days: i64 = 0;
    while let Some(day) = cursor {
        if days.contains_key(&day) {
            current_days += 1;
            cursor = day.pred_opt();
        } else {
            break;
        }
    }

    DailyStreaks { current_days, best_days }
}

/// Local midnight on the 1st of the current month, as a UTC naive timestamp.
///
/// The DST-gap fallback (local midnight not existing on the 1st — rare, no major zone
/// does it) keeps the naive local wall time, which only shifts the month boundary by
/// the UTC offset.
fn start_of_month_utc() -> NaiveDateTime {
    let midnight = Local::now()
        .date_naive()
        .with_day(1)
        .expect("day 1 of a month exists")
        .and_time(NaiveTime::MIN);
    midnight
        .and_local_timezone(Local)
        .earliest()
        .map_or(midnight, |dt| dt.naive_utc())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::{TempDb, insert_model, insert_flight};

    /// Parity fixture: 3 models (A×3, B×2, C×1), durations chosen so `total_hours`
    /// and `average_duration` need rounding, split across this/last month.
    #[test]
    fn dashboard_stats_matches_backend_math() {
        let db = TempDb::new("stats");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Alpha");
        insert_model(conn, 2, "Beta");
        insert_model(conn, 3, "Gamma");

        let this_month = start_of_month_utc() + chrono::TimeDelta::hours(1);
        let last_month = start_of_month_utc() - chrono::TimeDelta::days(1);

        // Alpha: 3 flights — 1000 + 2000 + 3000 s. Beta: 2 flights. Gamma: 1 flight.
        // Total seconds = 1000+2000+3000 + 1500+500 + 700 = 8700.
        // totalHours = 8700/3600 = 2.4166… → 2.42; average = 8700/6 = 1450.
        insert_flight(conn, 1, 1, this_month, 1000, None, None);
        insert_flight(conn, 1, 2, this_month, 2000, None, None);
        insert_flight(conn, 2, 3, this_month, 3000, None, None);
        insert_flight(conn, 2, 4, last_month, 1500, None, None);
        insert_flight(conn, 3, 5, last_month, 500, None, None);
        insert_flight(conn, 1, 6, last_month, 700, None, None);

        let stats = dashboard_stats(conn).expect("stats");
        assert_eq!(stats.total_flights, 6);
        assert_eq!(stats.total_hours, 2.42);
        assert_eq!(stats.average_duration, 1450.0);
        // 3 of the 6 flights are within the current month.
        assert_eq!(stats.flights_this_month, 3);

        assert_eq!(stats.top_models.len(), 3);
        assert_eq!(stats.top_models[0], TopModel { id: 1, name: "Alpha".into(), flight_count: 3 });
        assert_eq!(stats.top_models[1], TopModel { id: 2, name: "Beta".into(), flight_count: 2 });
        assert_eq!(stats.top_models[2], TopModel { id: 3, name: "Gamma".into(), flight_count: 1 });
    }

    /// Top-5 slice: six models, only the five most-flown survive, ordered by count.
    #[test]
    fn top_models_limited_to_five() {
        let db = TempDb::new("stats-top5");
        let conn = &mut db.connect();
        let when = start_of_month_utc();
        for model_id in 1..=6 {
            insert_model(conn, model_id, &format!("M{model_id}"));
        }
        // M6 has the most flights; counts 6,5,4,3,2,1 for M6..M1.
        let mut next_id = 1;
        for (model_id, flights) in [(6, 6), (5, 5), (4, 4), (3, 3), (2, 2), (1, 1)] {
            for _ in 0..flights {
                insert_flight(conn, model_id, next_id, when, 100, None, None);
                next_id += 1;
            }
        }

        let stats = dashboard_stats(conn).expect("stats");
        let ids: Vec<i64> = stats.top_models.iter().map(|m| m.id).collect();
        assert_eq!(ids, vec![6, 5, 4, 3, 2]);
        assert!(stats.top_models.iter().all(|m| m.flight_count >= 2));
    }

    /// Empty db: zeros, no panic, no top models.
    #[test]
    fn empty_db_stats() {
        let db = TempDb::new("stats-empty");
        let stats = dashboard_stats(&mut db.connect()).expect("stats");
        assert_eq!(stats.total_flights, 0);
        assert_eq!(stats.total_hours, 0.0);
        assert_eq!(stats.average_duration, 0.0);
        assert_eq!(stats.flights_this_month, 0);
        assert!(stats.top_models.is_empty());
    }

    fn local_noon_utc(y: i32, m: u32, d: u32) -> NaiveDateTime {
        let dt = NaiveDate::from_ymd_opt(y, m, d)
            .expect("valid date")
            .and_hms_opt(12, 0, 0)
            .expect("noon");
        dt.and_local_timezone(Local)
            .earliest()
            .map_or(dt, |t| t.naive_utc())
    }

    #[test]
    fn flight_activity_buckets_days_years_and_streaks() {
        let db = TempDb::new("stats-activity");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Oxy 3");

        // 2025 historical 4-day best streak: Jul 10..=13
        insert_flight(conn, 1, 1, local_noon_utc(2025, 7, 10), 300, None, None);
        insert_flight(conn, 1, 2, local_noon_utc(2025, 7, 11), 320, None, None);
        insert_flight(conn, 2, 3, local_noon_utc(2025, 7, 12), 200, None, None);
        insert_flight(conn, 1, 4, local_noon_utc(2025, 7, 13), 310, None, None);

        // 2026 active 2-day streak ending yesterday (relative to Dec 20, 2026)
        insert_flight(conn, 1, 5, local_noon_utc(2026, 12, 18), 300, None, None);
        insert_flight(conn, 2, 6, local_noon_utc(2026, 12, 19), 240, None, None);
        insert_flight(conn, 1, 7, local_noon_utc(2026, 12, 19), 360, None, None);
        insert_flight(conn, 1, 8, local_noon_utc(2026, 12, 19), 330, None, None);

        let today = NaiveDate::from_ymd_opt(2026, 12, 20).unwrap();
        let activity = flight_activity_as_of(conn, today).expect("activity");

        assert_eq!(activity.available_years, vec![2026, 2025]);
        assert_eq!(
            activity.latest_active_date,
            NaiveDate::from_ymd_opt(2026, 12, 19)
        );
        assert_eq!(
            activity.latest_active_date_in_year(2025),
            NaiveDate::from_ymd_opt(2025, 7, 13)
        );
        assert_eq!(activity.streaks, DailyStreaks { current_days: 2, best_days: 4 });

        let dec19 = activity
            .days
            .get(&NaiveDate::from_ymd_opt(2026, 12, 19).unwrap())
            .expect("dec 19");
        assert_eq!(dec19.flight_count, 3);
        assert_eq!(dec19.total_duration, 930);
        assert_eq!(
            dec19.models,
            vec![("Logo 700".to_owned(), 2), ("Oxy 3".to_owned(), 1)]
        );

        // Once today moves past Dec 20 (to Dec 21), the streak breaks to 0 while best stays 4.
        let broken =
            flight_activity_as_of(conn, NaiveDate::from_ymd_opt(2026, 12, 21).unwrap())
                .expect("activity broken");
        assert_eq!(broken.streaks, DailyStreaks { current_days: 0, best_days: 4 });
    }

    #[test]
    fn empty_db_activity() {
        let db = TempDb::new("stats-activity-empty");
        let activity = flight_activity(&mut db.connect()).expect("empty activity");
        assert!(activity.days.is_empty());
        assert!(activity.available_years.is_empty());
        assert_eq!(activity.latest_active_date, None);
        assert_eq!(activity.streaks, DailyStreaks { current_days: 0, best_days: 0 });
    }
}
