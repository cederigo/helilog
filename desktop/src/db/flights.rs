//! Flights domain — ported from `apps/backend/src/flight/flight.prisma.ts`,
//! `flight.service.ts`, and `flight-edit.service.ts`: recent flights for the
//! dashboard, single-flight detail + telemetry, continuation merge suggestions,
//! and merging flights of the same model.

use std::collections::HashSet;

use chrono::{Local, NaiveDate, NaiveDateTime, NaiveTime, Utc};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::{battery, flight, flight_source, flight_telemetry_point, model};
use super::DbError;
use crate::db::batteries::Battery;
use crate::db::models::{ModelRef, normalize_model_name};
use crate::import::metrics::{
    ContinuationNext, ContinuationPrev, TelemetryMetricsPoint, count_spin_seconds, detect_cells,
    is_continuation_flight, summarize_telemetry,
};

/// Number of recent flights the dashboard shows.
const RECENT_LIMIT: i64 = 5;

/// Default page size for the paginated Flights list (matches `FlightList.tsx`).
pub const DEFAULT_PAGE_SIZE: i64 = 25;

/// Sortable columns in the Flights list (`FlightSortColumn` in `FlightTable.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlightSortColumn {
    #[default]
    Date,
    Duration,
}

/// Sort direction for the Flights list (`FlightSortOrder` in `FlightTable.tsx`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FlightSortOrder {
    Asc,
    #[default]
    Desc,
}

/// Filter, sort, and pagination parameters for [`find_page`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlightListQuery {
    pub search: String,
    pub model_id: Option<i64>,
    pub sort_by: FlightSortColumn,
    pub sort_order: FlightSortOrder,
    pub page: i64,
    pub limit: i64,
}

impl Default for FlightListQuery {
    fn default() -> Self {
        Self {
            search: String::new(),
            model_id: None,
            sort_by: FlightSortColumn::Date,
            sort_order: FlightSortOrder::Desc,
            page: 1,
            limit: DEFAULT_PAGE_SIZE,
        }
    }
}

/// One page of flights plus pagination metadata (mirrors `GET /api/flights`).
#[derive(Debug, Clone)]
pub struct FlightPage {
    pub flights: Vec<Flight>,
    pub total: i64,
    pub page: i64,
    pub limit: i64,
    pub total_pages: i64,
}

/// One row of the dashboard's recent-flight list: flight fields + model name.
#[derive(Debug, Clone)]
pub struct Flight {
    pub id: i64,
    pub date: NaiveDateTime,
    pub duration: i64,
    pub max_power: Option<f64>,
    pub max_rpm: Option<i64>,
    pub charge_used: Option<f64>,
    pub model: ModelRef,
}

/// Full detail view of a single flight, mirroring `FlightService.getById`:
/// flight columns + model + optional battery + resting-voltage `cells_detected`.
#[derive(Debug, Clone)]
pub struct FlightDetail {
    pub id: i64,
    pub model_id: i64,
    pub date: NaiveDateTime,
    pub duration: i64,
    pub min_voltage: Option<f64>,
    pub max_current: Option<f64>,
    pub max_power: Option<f64>,
    pub charge_used: Option<f64>,
    pub max_rpm: Option<i64>,
    pub model: ModelRef,
    pub battery: Option<Battery>,
    pub cells_detected: Option<i64>,
}

/// One persisted telemetry sample for a flight (`flight_telemetry_point`).
#[derive(Debug, Clone, Copy)]
pub struct TelemetryPoint {
    pub timestamp: NaiveDateTime,
    pub current: f64,
    pub voltage: f64,
    pub charge_used: f64,
    pub headspeed: i64,
    pub pwm: i64,
    pub temp: f64,
}

impl TelemetryMetricsPoint for TelemetryPoint {
    fn current(&self) -> f64 { self.current }
    fn voltage(&self) -> f64 { self.voltage }
    fn charge_used(&self) -> f64 { self.charge_used }
    fn headspeed(&self) -> i64 { self.headspeed }
}

/// The 5 most recent flights, newest first, with their model reference.
///
/// Mirrors the backend's `findRecent(5)`: `ORDER BY date DESC LIMIT 5` joined to
/// `Model` for `include: { model: { select: { id, name } } }`.
pub fn find_recent(conn: &mut SqliteConnection) -> Result<Vec<Flight>, DbError> {
    let rows = flight::table
        .inner_join(model::table.on(flight::model_id.eq(model::id)))
        .order_by(flight::date.desc())
        .limit(RECENT_LIMIT)
        .select((
            flight::id,
            flight::date,
            flight::duration,
            flight::max_power,
            flight::max_rpm,
            flight::charge_used,
            model::id,
            model::name,
        ))
        .load::<(i64, NaiveDateTime, i64, Option<f64>, Option<i64>, Option<f64>, i64, String)>(conn)?;

    Ok(rows
        .into_iter()
        .map(map_flight_row)
        .collect())
}

type FlightRowTuple = (
    i64,
    NaiveDateTime,
    i64,
    Option<f64>,
    Option<i64>,
    Option<f64>,
    i64,
    String,
);

fn map_flight_row(
    (id, date, duration, max_power, max_rpm, charge_used, model_id, model_name): FlightRowTuple,
) -> Flight {
    Flight {
        id,
        date,
        duration,
        max_power,
        max_rpm,
        charge_used,
        model: ModelRef { id: model_id, name: model_name },
    }
}

/// All flights whose timestamp falls on the local calendar date `date`, newest first.
pub fn find_by_local_date(conn: &mut SqliteConnection, date: NaiveDate) -> Result<Vec<Flight>, DbError> {
    let start_utc = local_midnight_utc(date);
    let end_utc = date.succ_opt().map(local_midnight_utc);

    let mut query = flight::table
        .inner_join(model::table.on(flight::model_id.eq(model::id)))
        .into_boxed();
    query = query.filter(flight::date.ge(start_utc));
    if let Some(end) = end_utc {
        query = query.filter(flight::date.lt(end));
    }

    let rows = query
        .order_by((flight::date.desc(), flight::id.desc()))
        .select((
            flight::id,
            flight::date,
            flight::duration,
            flight::max_power,
            flight::max_rpm,
            flight::charge_used,
            model::id,
            model::name,
        ))
        .load::<FlightRowTuple>(conn)?;

    Ok(rows.into_iter().map(map_flight_row).collect())
}

fn local_midnight_utc(date: NaiveDate) -> NaiveDateTime {
    let midnight = date.and_time(NaiveTime::MIN);
    midnight
        .and_local_timezone(Local)
        .earliest()
        .map_or(midnight, |dt| dt.naive_utc())
}

/// All flights belonging to a single model, newest first (for the Model Detail screen).
pub fn find_by_model(conn: &mut SqliteConnection, model_id: i64) -> Result<Vec<Flight>, DbError> {
    let rows = flight::table
        .inner_join(model::table.on(flight::model_id.eq(model::id)))
        .filter(flight::model_id.eq(model_id))
        .order_by((flight::date.desc(), flight::id.desc()))
        .select((
            flight::id,
            flight::date,
            flight::duration,
            flight::max_power,
            flight::max_rpm,
            flight::charge_used,
            model::id,
            model::name,
        ))
        .load::<FlightRowTuple>(conn)?;

    Ok(rows.into_iter().map(map_flight_row).collect())
}

/// Paginated, filterable, sortable list of flights (port of `PrismaFlightRepository.findMany`
/// and `FlightService.list`).
pub fn find_page(
    conn: &mut SqliteConnection,
    query: &FlightListQuery,
) -> Result<FlightPage, DbError> {
    let limit = query.limit.max(1);
    let requested_page = query.page.max(1);
    let search_trimmed = query.search.trim();

    // Resolve model-name search against the model table so search works both on
    // raw substring (case-insensitive, matching the backend) and normalized keys
    // (e.g. searching "logo700" finds "Logo 700").
    let search_model_ids: Option<Vec<i64>> = if search_trimmed.is_empty() {
        None
    } else {
        let needle_lower = search_trimmed.to_lowercase();
        let needle_norm = normalize_model_name(search_trimmed);
        let all_models = model::table
            .select((model::id, model::name))
            .load::<(i64, String)>(conn)?;
        let matched: Vec<i64> = all_models
            .into_iter()
            .filter(|(id, name)| {
                if let Some(target_id) = query.model_id
                    && *id != target_id
                {
                    return false;
                }
                name.to_lowercase().contains(&needle_lower)
                    || (!needle_norm.is_empty()
                        && normalize_model_name(name).contains(&needle_norm))
            })
            .map(|(id, _)| id)
            .collect();
        if matched.is_empty() {
            return Ok(FlightPage {
                flights: Vec::new(),
                total: 0,
                page: 1,
                limit,
                total_pages: 0,
            });
        }
        Some(matched)
    };

    let mut count_q = flight::table.into_boxed();
    if let Some(model_id) = query.model_id {
        count_q = count_q.filter(flight::model_id.eq(model_id));
    }
    if let Some(ref matched_ids) = search_model_ids {
        count_q = count_q.filter(flight::model_id.eq_any(matched_ids));
    }
    let total: i64 = count_q.count().get_result::<i64>(conn)?;
    let total_pages = if total == 0 {
        0
    } else {
        (total + limit - 1) / limit
    };
    let page = if total_pages == 0 {
        1
    } else {
        requested_page.min(total_pages)
    };
    let offset = (page - 1) * limit;

    let mut list_q = flight::table
        .inner_join(model::table.on(flight::model_id.eq(model::id)))
        .into_boxed();
    if let Some(model_id) = query.model_id {
        list_q = list_q.filter(flight::model_id.eq(model_id));
    }
    if let Some(ref matched_ids) = search_model_ids {
        list_q = list_q.filter(flight::model_id.eq_any(matched_ids));
    }
    list_q = match (query.sort_by, query.sort_order) {
        (FlightSortColumn::Date, FlightSortOrder::Desc) => {
            list_q.order_by((flight::date.desc(), flight::id.desc()))
        }
        (FlightSortColumn::Date, FlightSortOrder::Asc) => {
            list_q.order_by((flight::date.asc(), flight::id.asc()))
        }
        (FlightSortColumn::Duration, FlightSortOrder::Desc) => {
            list_q.order_by((flight::duration.desc(), flight::date.desc(), flight::id.desc()))
        }
        (FlightSortColumn::Duration, FlightSortOrder::Asc) => {
            list_q.order_by((flight::duration.asc(), flight::date.desc(), flight::id.desc()))
        }
    };

    let rows = list_q
        .limit(limit)
        .offset(offset)
        .select((
            flight::id,
            flight::date,
            flight::duration,
            flight::max_power,
            flight::max_rpm,
            flight::charge_used,
            model::id,
            model::name,
        ))
        .load::<FlightRowTuple>(conn)?;

    Ok(FlightPage {
        flights: rows.into_iter().map(map_flight_row).collect(),
        total,
        page,
        limit,
        total_pages,
    })
}

/// 1-based chronological flight number for `flight_id` among all flights of `model_id`
/// (ordered by `date ASC, id ASC`).
pub fn flight_number_for_model(
    conn: &mut SqliteConnection,
    model_id: i64,
    flight_id: i64,
    flight_date: NaiveDateTime,
) -> Result<i64, DbError> {
    let count = flight::table
        .filter(
            flight::model_id.eq(model_id).and(
                flight::date
                    .lt(flight_date)
                    .or(flight::date.eq(flight_date).and(flight::id.le(flight_id))),
            ),
        )
        .count()
        .get_result::<i64>(conn)?;
    Ok(count.max(1))
}

/// All telemetry points for `flight_id`, ordered chronologically (`timestamp ASC`).
pub fn find_telemetry(
    conn: &mut SqliteConnection,
    flight_id: i64,
) -> Result<Vec<TelemetryPoint>, DbError> {
    let rows = flight_telemetry_point::table
        .filter(flight_telemetry_point::flight_id.eq(flight_id))
        .order_by(flight_telemetry_point::timestamp.asc())
        .select((
            flight_telemetry_point::timestamp,
            flight_telemetry_point::current,
            flight_telemetry_point::voltage,
            flight_telemetry_point::charge_used,
            flight_telemetry_point::headspeed,
            flight_telemetry_point::pwm,
            flight_telemetry_point::temp,
        ))
        .load::<(NaiveDateTime, f64, f64, f64, i64, i64, f64)>(conn)?;

    Ok(rows
        .into_iter()
        .map(
            |(timestamp, current, voltage, charge_used, headspeed, pwm, temp)| TelemetryPoint {
                timestamp,
                current,
                voltage,
                charge_used,
                headspeed,
                pwm,
                temp,
            },
        )
        .collect())
}

/// Load a flight's full detail record (with model, optional battery, and detected
/// cell count) alongside its chronological telemetry points. Returns `Ok(None)` when
/// no flight with `id` exists.
pub fn find_detail(
    conn: &mut SqliteConnection,
    id: i64,
) -> Result<Option<(FlightDetail, Vec<TelemetryPoint>)>, DbError> {
    let row = flight::table
        .filter(flight::id.eq(id))
        .inner_join(model::table.on(flight::model_id.eq(model::id)))
        .left_join(battery::table.on(flight::battery_id.eq(battery::id.nullable())))
        .select((
            flight::id,
            flight::model_id,
            flight::date,
            flight::duration,
            flight::min_voltage,
            flight::max_current,
            flight::max_power,
            flight::charge_used,
            flight::max_rpm,
            model::id,
            model::name,
            battery::id.nullable(),
            battery::name.nullable(),
            battery::capacity.nullable(),
            battery::cells.nullable(),
            battery::import_id.nullable(),
        ))
        .first::<(
            i64,
            i64,
            NaiveDateTime,
            i64,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<i64>,
            i64,
            String,
            Option<i64>,
            Option<String>,
            Option<i64>,
            Option<i64>,
            Option<i64>,
        )>(conn)
        .optional()?;

    let Some((
        flight_id,
        model_id,
        date,
        duration,
        min_voltage,
        max_current,
        max_power,
        charge_used,
        max_rpm,
        m_id,
        m_name,
        b_id,
        b_name,
        b_capacity,
        b_cells,
        b_import_id,
    )) = row
    else {
        return Ok(None);
    };

    let battery = match (b_id, b_name, b_capacity, b_cells) {
        (Some(id), Some(name), Some(capacity), Some(cells)) => Some(Battery {
            id,
            name,
            capacity,
            cells,
            import_id: b_import_id,
        }),
        _ => None,
    };

    let telemetry = find_telemetry(conn, flight_id)?;
    let cells_detected = detect_cells(&telemetry);

    Ok(Some((
        FlightDetail {
            id: flight_id,
            model_id,
            date,
            duration,
            min_voltage,
            max_current,
            max_power,
            charge_used,
            max_rpm,
            model: ModelRef { id: m_id, name: m_name },
            battery,
            cells_detected,
        },
        telemetry,
    )))
}

/// Whether the immediately-preceding same-model flight looks like the first half
/// of `id` (same battery, brief motor-off pause). Port of
/// `FlightEditService.mergeSuggestion` in `apps/backend/src/flight/flight-edit.service.ts`.
pub fn merge_suggestion(conn: &mut SqliteConnection, id: i64) -> Result<Option<i64>, DbError> {
    let current = flight::table
        .filter(flight::id.eq(id))
        .select((flight::id, flight::model_id, flight::date))
        .first::<(i64, i64, NaiveDateTime)>(conn)
        .optional()?;
    let Some((_, model_id, date)) = current else {
        return Err(DbError(format!("Flight {id} not found")));
    };

    let prev = flight::table
        .filter(flight::model_id.eq(model_id))
        .filter(flight::date.lt(date))
        .order_by(flight::date.desc())
        .select((flight::id, flight::charge_used))
        .first::<(i64, Option<f64>)>(conn)
        .optional()?;
    let Some((prev_id, prev_charge_used)) = prev else {
        return Ok(None);
    };

    let prev_last = flight_telemetry_point::table
        .filter(flight_telemetry_point::flight_id.eq(prev_id))
        .order_by(flight_telemetry_point::timestamp.desc())
        .select(flight_telemetry_point::timestamp)
        .first::<NaiveDateTime>(conn)
        .optional()?;
    let next_first = flight_telemetry_point::table
        .filter(flight_telemetry_point::flight_id.eq(id))
        .order_by(flight_telemetry_point::timestamp.asc())
        .select((
            flight_telemetry_point::timestamp,
            flight_telemetry_point::charge_used,
        ))
        .first::<(NaiveDateTime, f64)>(conn)
        .optional()?;

    let (Some(prev_last_ts), Some((next_first_ts, next_first_charge))) = (prev_last, next_first)
    else {
        return Ok(None);
    };

    // Use the previous flight's stored aggregate rather than its raw last sample:
    // a log can end with dead rows or a reconnected pack's reset counter.
    let is_continuation = is_continuation_flight(
        ContinuationPrev {
            end_ms: prev_last_ts.and_utc().timestamp_millis(),
            charge_used: prev_charge_used,
        },
        ContinuationNext {
            start_ms: next_first_ts.and_utc().timestamp_millis(),
            charge_used: next_first_charge,
        },
    );
    Ok(is_continuation.then_some(prev_id))
}

/// Fold two or more flights of the same model into the earliest one, reassigning
/// all telemetry points and recomputing duration + aggregate metrics while keeping
/// absent channels `None`. Returns the surviving flight's id.
///
/// Port of `FlightEditService.merge` in `apps/backend/src/flight/flight-edit.service.ts`.
pub fn merge_flights(conn: &mut SqliteConnection, ids: &[i64]) -> Result<i64, DbError> {
    let mut unique_ids = Vec::new();
    let mut seen = HashSet::new();
    for &id in ids {
        if seen.insert(id) {
            unique_ids.push(id);
        }
    }

    #[derive(Clone)]
    struct MergeRow {
        id: i64,
        model_id: i64,
        date: NaiveDateTime,
        battery_id: Option<i64>,
        min_voltage: Option<f64>,
        max_current: Option<f64>,
        max_power: Option<f64>,
        max_rpm: Option<i64>,
        charge_used: Option<f64>,
    }

    let raw_rows = flight::table
        .filter(flight::id.eq_any(&unique_ids))
        .select((
            flight::id,
            flight::model_id,
            flight::date,
            flight::battery_id,
            flight::min_voltage,
            flight::max_current,
            flight::max_power,
            flight::max_rpm,
            flight::charge_used,
        ))
        .load::<(
            i64,
            i64,
            NaiveDateTime,
            Option<i64>,
            Option<f64>,
            Option<f64>,
            Option<f64>,
            Option<i64>,
            Option<f64>,
        )>(conn)?;

    let mut rows: Vec<MergeRow> = raw_rows
        .into_iter()
        .map(
            |(
                id,
                model_id,
                date,
                battery_id,
                min_voltage,
                max_current,
                max_power,
                max_rpm,
                charge_used,
            )| MergeRow {
                id,
                model_id,
                date,
                battery_id,
                min_voltage,
                max_current,
                max_power,
                max_rpm,
                charge_used,
            },
        )
        .collect();

    if let Some(&missing) = unique_ids.iter().find(|&&id| !rows.iter().any(|r| r.id == id)) {
        return Err(DbError(format!("Flight {missing} not found")));
    }
    if rows.len() < 2 {
        return Err(DbError("Select at least two flights to merge".to_owned()));
    }
    let first_model = rows[0].model_id;
    if rows.iter().any(|r| r.model_id != first_model) {
        return Err(DbError(
            "Flights must belong to the same model to merge".to_owned(),
        ));
    }

    rows.sort_by_key(|r| (r.date, r.id));
    let survivor_id = rows[0].id;
    let loser_ids: Vec<i64> = rows[1..].iter().map(|r| r.id).collect();
    let battery_id = rows.iter().find_map(|r| r.battery_id);

    let had_min_voltage = rows.iter().any(|r| r.min_voltage.is_some());
    let had_max_current = rows.iter().any(|r| r.max_current.is_some());
    let had_max_power = rows.iter().any(|r| r.max_power.is_some());
    let had_max_rpm = rows.iter().any(|r| r.max_rpm.is_some());
    let had_charge_used = rows.iter().any(|r| r.charge_used.is_some());

    conn.immediate_transaction::<_, DbError, _>(|tx| {
        diesel::update(
            flight_telemetry_point::table.filter(flight_telemetry_point::flight_id.eq_any(&loser_ids)),
        )
        .set(flight_telemetry_point::flight_id.eq(survivor_id))
        .execute(tx)?;

        // Preserve every merged flight's source fingerprint(s) on the survivor so
        // re-importing the source logs never recreates the absorbed flight(s).
        diesel::update(flight_source::table.filter(flight_source::flight_id.eq_any(&loser_ids)))
            .set(flight_source::flight_id.eq(survivor_id))
            .execute(tx)?;

        diesel::delete(flight::table.filter(flight::id.eq_any(&loser_ids))).execute(tx)?;

        let points = find_telemetry(tx, survivor_id)?;
        let duration = count_spin_seconds(&points);
        let summary = summarize_telemetry(&points);
        let now = Utc::now().naive_utc();

        diesel::update(flight::table.filter(flight::id.eq(survivor_id)))
            .set((
                flight::battery_id.eq(battery_id),
                flight::duration.eq(duration),
                flight::min_voltage.eq(had_min_voltage.then_some(summary.min_voltage).flatten()),
                flight::max_current.eq(had_max_current.then_some(summary.max_current).flatten()),
                flight::max_power.eq(had_max_power.then_some(summary.max_power).flatten()),
                flight::max_rpm.eq(had_max_rpm.then_some(summary.max_rpm).flatten()),
                flight::charge_used.eq(had_charge_used.then_some(summary.charge_used).flatten()),
                flight::updated_at.eq(now),
            ))
            .execute(tx)?;

        Ok(())
    })?;

    Ok(survivor_id)
}

/// Reassign `flight_id` to `target_model_id`, keeping its telemetry points and
/// aggregate metrics intact. Fails if either the flight or target model does not exist.
pub fn reassign_model(
    conn: &mut SqliteConnection,
    flight_id: i64,
    target_model_id: i64,
) -> Result<(), DbError> {
    conn.immediate_transaction::<(), DbError, _>(|tx| {
        let current_model_id = flight::table
            .filter(flight::id.eq(flight_id))
            .select(flight::model_id)
            .first::<i64>(tx)
            .optional()?;
        let Some(current_model_id) = current_model_id else {
            return Err(DbError(format!("Flight {flight_id} not found")));
        };

        let target_exists = model::table
            .filter(model::id.eq(target_model_id))
            .select(model::id)
            .first::<i64>(tx)
            .optional()?
            .is_some();
        if !target_exists {
            return Err(DbError(format!("Model {target_model_id} not found")));
        }

        if current_model_id == target_model_id {
            return Ok(());
        }

        let now = Utc::now().naive_utc();
        diesel::update(flight::table.filter(flight::id.eq(flight_id)))
            .set((flight::model_id.eq(target_model_id), flight::updated_at.eq(now)))
            .execute(tx)?;
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::{TempDb, insert_flight, insert_model};
    use chrono::{NaiveDate, NaiveTime};

    /// Day-based date helper: `day(n)` = 2024-01-{n} 00:00:00.
    fn day(n: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 1, n)
            .expect("valid day")
            .and_time(NaiveTime::MIN)
    }

    /// `find_recent` returns the 5 newest flights, newest first, with model names.
    #[test]
    fn find_recent_orders_and_limits() {
        let db = TempDb::new("flights");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Alpha");
        insert_model(conn, 2, "Beta");

        // Insert out of date order to prove ORDER BY drives the result.
        insert_flight(conn, 1, 20, day(20), 100, Some(12.5), None);
        insert_flight(conn, 1, 10, day(10), 200, None, None);
        insert_flight(conn, 2, 30, day(22), 300, Some(99.0), None);
        for (id, d) in [(40, 3), (41, 4), (42, 5), (43, 6), (44, 15), (45, 25)] {
            insert_flight(conn, 2, id, day(d), 50, None, None);
        }

        // Flight fields come through: id 20 was inserted with chargeUsed=12.5; set its
        // power/rpm afterwards (the insert helper doesn't take them) to prove the
        // Nullable columns round-trip.
        diesel::sql_query("UPDATE flight SET max_power = ?, max_rpm = ? WHERE id = ?")
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::Double>, _>(Some(1234.5))
            .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(Some(9000))
            .bind::<diesel::sql_types::BigInt, _>(20_i64)
            .execute(conn)
            .expect("update flight");
        let recent = find_recent(conn).expect("recent");
        assert_eq!(recent.len(), 5);
        // Newest first: days 25, 22, 20, 15, 10 → ids 45, 30, 20, 44, 10.
        assert_eq!(
            recent.iter().map(|f| f.id).collect::<Vec<_>>(),
            vec![45, 30, 20, 44, 10]
        );
        // Model refs resolve correctly.
        assert_eq!(recent[0].model, ModelRef { id: 2, name: "Beta".into() });
        assert_eq!(recent[2].model, ModelRef { id: 1, name: "Alpha".into() });
        assert_eq!(recent[0].duration, 50);
        assert_eq!(recent[2].max_power, Some(1234.5));
        assert_eq!(recent[2].max_rpm, Some(9000));
        assert_eq!(recent[2].charge_used, Some(12.5));
    }

    /// Fewer than 5 flights: all returned, still ordered.
    #[test]
    fn find_recent_fewer_than_limit() {
        let db = TempDb::new("flights-few");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Alpha");
        insert_flight(conn, 1, 1, day(1), 100, None, None);
        insert_flight(conn, 1, 2, day(2), 100, None, None);

        let recent = find_recent(conn).expect("recent");
        assert_eq!(recent.iter().map(|f| f.id).collect::<Vec<_>>(), vec![2, 1]);
    }

    /// Empty db: empty list, no panic.
    #[test]
    fn find_recent_empty() {
        let db = TempDb::new("flights-empty");
        let recent = find_recent(&mut db.connect()).expect("recent");
        assert!(recent.is_empty());
    }

    fn insert_point(
        conn: &mut SqliteConnection,
        flight_id: i64,
        ts: NaiveDateTime,
        current: f64,
        voltage: f64,
        charge_used: f64,
        headspeed: i64,
        pwm: i64,
        temp: f64,
    ) {
        diesel::insert_into(flight_telemetry_point::table)
            .values((
                flight_telemetry_point::flight_id.eq(flight_id),
                flight_telemetry_point::timestamp.eq(ts),
                flight_telemetry_point::current.eq(current),
                flight_telemetry_point::voltage.eq(voltage),
                flight_telemetry_point::charge_used.eq(charge_used),
                flight_telemetry_point::headspeed.eq(headspeed),
                flight_telemetry_point::pwm.eq(pwm),
                flight_telemetry_point::temp.eq(temp),
            ))
            .execute(conn)
            .expect("insert telemetry point");
    }

    #[test]
    fn find_detail_loads_model_battery_telemetry_and_cells() {
        use crate::db::testutil::insert_battery;
        use chrono::TimeDelta;

        let db = TempDb::new("flight-detail");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Logo 700");
        insert_battery(conn, 10, "SLS 5000 12S #1", 5000, 12);
        let t0 = day(5);
        insert_flight(conn, 1, 7, t0, 310, Some(3200.0), Some(10));
        diesel::update(flight::table.filter(flight::id.eq(7)))
            .set((
                flight::min_voltage.eq(Some(44.2)),
                flight::max_current.eq(Some(92.4)),
                flight::max_power.eq(Some(4120.5)),
                flight::max_rpm.eq(Some(2200)),
            ))
            .execute(conn)
            .expect("update flight");
        // Insert out of order to verify chronological sort.
        insert_point(conn, 7, t0 + TimeDelta::seconds(2), 45.0, 46.8, 120.0, 2150, 75, 34.0);
        insert_point(conn, 7, t0, 0.5, 49.2, 0.0, 0, 0, 28.0);

        let (detail, points) = find_detail(conn, 7).expect("detail").expect("exists");
        assert_eq!(detail.id, 7);
        assert_eq!(detail.model, ModelRef { id: 1, name: "Logo 700".into() });
        let bat = detail.battery.expect("battery");
        assert_eq!(bat.id, 10);
        assert_eq!(bat.name, "SLS 5000 12S #1");
        assert_eq!(bat.capacity, 5000);
        assert_eq!(bat.cells, 12);
        assert_eq!(detail.cells_detected, Some(12));
        assert_eq!(detail.min_voltage, Some(44.2));
        assert_eq!(detail.max_current, Some(92.4));
        assert_eq!(detail.max_power, Some(4120.5));
        assert_eq!(detail.max_rpm, Some(2200));
        assert_eq!(detail.charge_used, Some(3200.0));
        assert_eq!(points.len(), 2);
        assert_eq!(points[0].timestamp, t0);
        assert_eq!(points[1].timestamp, t0 + TimeDelta::seconds(2));

        assert!(find_detail(conn, 999).expect("missing").is_none());
    }

    #[test]
    fn merge_suggestion_and_merge_flights_fold_continuation_into_earliest() {
        use crate::db::testutil::insert_battery;
        use chrono::TimeDelta;

        let db = TempDb::new("flight-merge");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Merge Heli");
        insert_model(conn, 2, "Other Heli");
        insert_battery(conn, 5, "Pack #1", 5000, 12);

        let t0 = day(10);
        // First half: ends at t0 + 10s, charge 1000 mAh, no battery yet.
        insert_flight(conn, 1, 101, t0, 10, Some(1000.0), None);
        diesel::update(flight::table.filter(flight::id.eq(101)))
            .set((
                flight::min_voltage.eq(Some(47.0)),
                flight::max_current.eq(Some(40.0)),
                flight::max_power.eq(Some(1880.0)),
                flight::max_rpm.eq(None::<i64>), // absent channel stays null if both null
            ))
            .execute(conn)
            .expect("update 101");
        insert_point(conn, 101, t0, 0.5, 49.2, 0.0, 0, 0, 26.0);
        insert_point(conn, 101, t0 + TimeDelta::seconds(5), 40.0, 47.0, 500.0, 2000, 70, 30.0);
        insert_point(conn, 101, t0 + TimeDelta::seconds(10), 20.0, 48.0, 1000.0, 1900, 60, 32.0);

        // Second half: 60s later, counter continues at 995 mAh (within tolerance), has battery.
        let t1 = t0 + TimeDelta::seconds(70);
        insert_flight(conn, 1, 102, t1, 5, Some(1800.0), Some(5));
        diesel::update(flight::table.filter(flight::id.eq(102)))
            .set((
                flight::min_voltage.eq(Some(45.0)),
                flight::max_current.eq(Some(60.0)),
                flight::max_power.eq(Some(2700.0)),
                flight::max_rpm.eq(None::<i64>),
            ))
            .execute(conn)
            .expect("update 102");
        insert_point(conn, 102, t1, 30.0, 46.5, 995.0, 2100, 72, 34.0);
        insert_point(conn, 102, t1 + TimeDelta::seconds(5), 60.0, 45.0, 1800.0, 2200, 85, 38.0);

        // Third flight on same model: 20 min later, counter reset to 0 → not a continuation.
        let t2 = t1 + TimeDelta::minutes(20);
        insert_flight(conn, 1, 103, t2, 10, Some(500.0), None);
        insert_point(conn, 103, t2, 10.0, 49.2, 0.0, 2000, 60, 28.0);

        // Flight on another model for validation check.
        insert_flight(conn, 2, 201, t0, 10, None, None);

        assert_eq!(merge_suggestion(conn, 101).expect("sugg 101"), None);
        assert_eq!(merge_suggestion(conn, 102).expect("sugg 102"), Some(101));
        assert_eq!(merge_suggestion(conn, 103).expect("sugg 103"), None);

        // Rejects fewer than 2 or cross-model merges.
        assert!(merge_flights(conn, &[101]).is_err());
        assert!(merge_flights(conn, &[101, 201]).is_err());

        // Merge 102 into 101 (pass out of order to verify earliest wins).
        let survivor = merge_flights(conn, &[102, 101]).expect("merge");
        assert_eq!(survivor, 101);
        assert!(find_detail(conn, 102).expect("loser gone").is_none());

        let (merged, pts) = find_detail(conn, 101).expect("survivor").expect("exists");
        assert_eq!(pts.len(), 5);
        assert_eq!(merged.duration, 4); // 4 spinning samples out of 5
        assert_eq!(merged.battery.expect("inherited battery").id, 5);
        assert_eq!(merged.min_voltage, Some(45.0));
        assert_eq!(merged.max_current, Some(60.0));
        assert_eq!(merged.max_power, Some(2700.0));
        assert_eq!(merged.charge_used, Some(1800.0));
        assert_eq!(merged.max_rpm, None); // stayed null since neither parent had it
    }

    #[test]
    fn find_page_filters_sorts_and_paginates_and_find_by_model_scopes() {
        let db = TempDb::new("flights-page");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Oxy 3");

        insert_flight(conn, 1, 10, day(1), 180, None, None);
        insert_flight(conn, 2, 11, day(2), 300, None, None);
        insert_flight(conn, 1, 12, day(3), 120, None, None);
        insert_flight(conn, 1, 13, day(4), 240, None, None);
        insert_flight(conn, 2, 14, day(5), 90, None, None);

        // Default page: date DESC, page size 2 -> ids [14, 13] on page 1, total 5, 3 pages.
        let p1 = find_page(
            conn,
            &FlightListQuery { limit: 2, page: 1, ..Default::default() },
        )
        .expect("page 1");
        assert_eq!(p1.total, 5);
        assert_eq!(p1.total_pages, 3);
        assert_eq!(p1.page, 1);
        assert_eq!(p1.flights.iter().map(|f| f.id).collect::<Vec<_>>(), vec![14, 13]);

        // Out-of-range page clamps to last page.
        let p_last = find_page(
            conn,
            &FlightListQuery { limit: 2, page: 99, ..Default::default() },
        )
        .expect("clamped page");
        assert_eq!(p_last.page, 3);
        assert_eq!(p_last.flights.iter().map(|f| f.id).collect::<Vec<_>>(), vec![10]);

        // Sort by duration ASC -> 90 (14), 120 (12), 180 (10), 240 (13), 300 (11).
        let by_dur = find_page(
            conn,
            &FlightListQuery {
                sort_by: FlightSortColumn::Duration,
                sort_order: FlightSortOrder::Asc,
                limit: 10,
                ..Default::default()
            },
        )
        .expect("sort duration");
        assert_eq!(
            by_dur.flights.iter().map(|f| f.id).collect::<Vec<_>>(),
            vec![14, 12, 10, 13, 11]
        );

        // Search matches normalized name ("logo700" -> "Logo 700") and case-insensitive substring.
        let searched = find_page(
            conn,
            &FlightListQuery { search: "logo700".into(), ..Default::default() },
        )
        .expect("search normalized");
        assert_eq!(searched.total, 3);
        assert_eq!(searched.flights.iter().map(|f| f.id).collect::<Vec<_>>(), vec![13, 12, 10]);

        // Model filter + non-matching search yields empty page cleanly.
        let none = find_page(
            conn,
            &FlightListQuery {
                search: "logo".into(),
                model_id: Some(2),
                ..Default::default()
            },
        )
        .expect("filter mismatch");
        assert_eq!(none.total, 0);
        assert!(none.flights.is_empty());

        // `find_by_model` returns only that model's flights, newest first.
        let oxy_flights = find_by_model(conn, 2).expect("oxy flights");
        assert_eq!(oxy_flights.iter().map(|f| f.id).collect::<Vec<_>>(), vec![14, 11]);
    }

    #[test]
    fn find_by_local_date_scopes_to_single_local_day() {
        let db = TempDb::new("flights-local-date");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Logo 700");

        let target = NaiveDate::from_ymd_opt(2026, 6, 14).unwrap();
        let prev = NaiveDate::from_ymd_opt(2026, 6, 13).unwrap();
        let next = NaiveDate::from_ymd_opt(2026, 6, 15).unwrap();

        let start_utc = local_midnight_utc(target);
        let end_utc = local_midnight_utc(next);

        // Just before midnight (previous day) -> excluded.
        insert_flight(conn, 1, 1, start_utc - chrono::TimeDelta::seconds(1), 200, None, None);
        // Exact start of target day -> included.
        insert_flight(conn, 1, 2, start_utc, 210, None, None);
        // Mid-day on target day -> included.
        insert_flight(conn, 1, 3, start_utc + chrono::TimeDelta::hours(10), 220, None, None);
        // Exact midnight of next day -> excluded.
        insert_flight(conn, 1, 4, end_utc, 230, None, None);

        let found = find_by_local_date(conn, target).expect("target day");
        assert_eq!(found.iter().map(|f| f.id).collect::<Vec<_>>(), vec![3, 2]);

        let prev_found = find_by_local_date(conn, prev).expect("prev day");
        assert_eq!(prev_found.iter().map(|f| f.id).collect::<Vec<_>>(), vec![1]);

        let empty = find_by_local_date(conn, NaiveDate::from_ymd_opt(2026, 6, 10).unwrap())
            .expect("empty day");
        assert!(empty.is_empty());
    }

    #[test]
    fn reassign_model_moves_flight_and_keeps_telemetry() {
        let db = TempDb::new("flights-reassign-model");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Oxy 3");
        insert_flight(conn, 1, 10, day(5), 300, Some(2200.0), None);
        insert_point(conn, 10, day(5), 25.0, 48.0, 100.0, 2100, 75, 40.0);

        reassign_model(conn, 10, 2).expect("reassign to model 2");

        let (detail, telemetry) = find_detail(conn, 10).expect("detail").expect("exists");
        assert_eq!(detail.model_id, 2);
        assert_eq!(detail.model, ModelRef { id: 2, name: "Oxy 3".into() });
        assert_eq!(telemetry.len(), 1);
        assert!(find_by_model(conn, 1).expect("old model").is_empty());
        assert_eq!(find_by_model(conn, 2).expect("new model").len(), 1);

        // No-op reassign to the same model succeeds.
        reassign_model(conn, 10, 2).expect("same model no-op");

        // Missing flight or target model returns an error.
        assert!(reassign_model(conn, 999, 2).is_err());
        assert!(reassign_model(conn, 10, 999).is_err());
    }

    #[test]
    fn flight_number_for_model_counts_chronologically_per_model() {
        let db = TempDb::new("flights-ordinal");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Oxy 3");

        insert_flight(conn, 1, 10, day(1), 300, None, None);
        insert_flight(conn, 2, 11, day(2), 250, None, None);
        insert_flight(conn, 1, 12, day(3), 310, None, None);
        insert_flight(conn, 1, 13, day(3), 320, None, None);
        insert_flight(conn, 1, 14, day(5), 330, None, None);

        assert_eq!(flight_number_for_model(conn, 1, 10, day(1)).unwrap(), 1);
        assert_eq!(flight_number_for_model(conn, 2, 11, day(2)).unwrap(), 1);
        assert_eq!(flight_number_for_model(conn, 1, 12, day(3)).unwrap(), 2);
        assert_eq!(flight_number_for_model(conn, 1, 13, day(3)).unwrap(), 3);
        assert_eq!(flight_number_for_model(conn, 1, 14, day(5)).unwrap(), 4);
    }
}
