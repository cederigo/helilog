//! Batteries domain — port of `findAllWithUsage` from
//! `apps/backend/src/battery/battery.prisma.ts`: every pack with its flight-derived
//! usage aggregates (or `None` when it never flew), most-used first.
//!
//! Sort parity note: the backend breaks ties with JS `localeCompare`; SQLite orders
//! text by bytes. For the ASCII battery names this app actually sees the two agree.

use chrono::NaiveDateTime;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::battery;
use super::DbError;

/// A battery pack, mirroring the backend's `Battery`.
// The dashboard consumes only id/name; the remaining fields mirror the backend's
// shape so the db layer stays the drop-in boundary as screens are wired up.
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct Battery {
    pub id: i64,
    pub name: String,
    pub capacity: i64,
    pub cells: i64,
    pub import_id: Option<i64>,
}

/// Flight-derived usage stats, mirroring the backend's `BatteryUsage`.
// The dashboard shows only `flight_count`; the aggregates mirror the backend's
// shape (the db layer is the stable boundary for future screens).
#[allow(dead_code)]
#[derive(Debug, Clone)]
pub struct BatteryUsage {
    pub flight_count: i64,
    /// Total flight duration in seconds.
    pub total_duration: i64,
    /// Total charge used in mAh; `None` when no flown pack recorded any.
    pub total_charge_used: Option<f64>,
    pub first_flight_date: NaiveDateTime,
    pub last_flight_date: NaiveDateTime,
}

/// A battery with its usage attached, mirroring `BatteryWithUsage`.
#[derive(Debug, Clone)]
pub struct BatteryWithUsage {
    pub battery: Battery,
    /// `None` = the pack has never flown.
    pub usage: Option<BatteryUsage>,
}

/// All batteries with usage aggregates, most-used first (name breaks ties).
///
/// Mirrors the backend: packs ordered by name, per-pack group-by aggregates
/// (count, sum duration, sum chargeUsed, min/max date) over flights with a non-null
/// `batteryId`, then the final sort by flight count desc (unflown packs count as 0).
pub fn find_all_with_usage(conn: &mut SqliteConnection) -> Result<Vec<BatteryWithUsage>, DbError> {
    // Group aggregates in one pass; packs with no flights simply get no row here.
    // Raw SQL is untyped, so each field declares the type it deserializes as —
    // these match the columns' `BIGINT`/`DOUBLE`/`DATETIME` declarations.
    #[derive(QueryableByName)]
    struct UsageRow {
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        battery_id: i64,
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        flight_count: i64,
        #[diesel(sql_type = diesel::sql_types::BigInt)]
        total_duration: i64,
        #[diesel(sql_type = diesel::sql_types::Nullable<diesel::sql_types::Double>)]
        total_charge_used: Option<f64>,
        #[diesel(sql_type = diesel::sql_types::Timestamp)]
        first_flight_date: NaiveDateTime,
        #[diesel(sql_type = diesel::sql_types::Timestamp)]
        last_flight_date: NaiveDateTime,
    }

    let usage_rows = diesel::sql_query(
        "SELECT battery_id,
                COUNT(*) AS flight_count,
                SUM(duration) AS total_duration,
                SUM(charge_used) AS total_charge_used,
                MIN(date) AS first_flight_date,
                MAX(date) AS last_flight_date
         FROM flight
         WHERE battery_id IS NOT NULL
         GROUP BY battery_id",
    )
    .load::<UsageRow>(conn)?;

    let usage_by_id: std::collections::HashMap<i64, BatteryUsage> = usage_rows
        .into_iter()
        .map(|row| {
            (
                row.battery_id,
                BatteryUsage {
                    flight_count: row.flight_count,
                    // `duration` is NOT NULL, so each group's SUM is never NULL.
                    total_duration: row.total_duration,
                    total_charge_used: row.total_charge_used,
                    // Diesel parses the stored text with its native SQLite datetime
                    // parser.
                    first_flight_date: row.first_flight_date,
                    last_flight_date: row.last_flight_date,
                },
            )
        })
        .collect();

    let batteries = battery::table
        .order_by(battery::name.asc())
        .select((
            battery::id,
            battery::name,
            battery::capacity,
            battery::cells,
            battery::import_id,
        ))
        .load::<(i64, String, i64, i64, Option<i64>)>(conn)?;

    let mut result: Vec<BatteryWithUsage> = batteries
        .into_iter()
        .map(|(id, name, capacity, cells, import_id)| BatteryWithUsage {
            usage: usage_by_id.get(&id).cloned(),
            battery: Battery {
                id,
                name,
                capacity,
                cells,
                import_id,
            },
        })
        .collect();

    // Most-used first; name ascending breaks ties (stable, matches backend).
    result.sort_by(|a, b| {
        let ca = a.usage.as_ref().map_or(0, |u| u.flight_count);
        let cb = b.usage.as_ref().map_or(0, |u| u.flight_count);
        cb.cmp(&ca).then_with(|| a.battery.name.cmp(&b.battery.name))
    });

    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::{TempDb, insert_battery, insert_flight, insert_model};
    use chrono::{NaiveDate, NaiveTime};

    fn day(n: u32) -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2024, 3, n)
            .expect("valid day")
            .and_time(NaiveTime::MIN)
    }

    /// Usage aggregates + ordering: most-used first, unflown last, name tie-break.
    #[test]
    fn find_all_with_usage_aggregates_and_orders() {
        let db = TempDb::new("batteries");
        let conn = &mut db.connect();
        insert_model(conn, 1, "H1");
        insert_battery(conn, 1, "PackZ", 5000, 2);
        insert_battery(conn, 2, "PackA", 4000, 1);
        insert_battery(conn, 3, "Unflown", 6000, 3);
        insert_flight(conn, 1, 10, day(1), 600, Some(100.5), Some(1));
        insert_flight(conn, 1, 11, day(5), 400, None, Some(1));
        // Two flights on PackA, one of them without chargeUsed.
        insert_flight(conn, 1, 12, day(2), 300, Some(50.0), Some(2));
        insert_flight(conn, 1, 13, day(9), 200, None, Some(2));

        let result = find_all_with_usage(conn).expect("batteries");
        // Order: PackA(2), PackZ(2 — tie → name), Unflown(0).
        assert_eq!(
            result.iter().map(|b| b.battery.id).collect::<Vec<_>>(),
            vec![2, 1, 3]
        );

        let pack_a = result[0].usage.as_ref().expect("usage");
        assert_eq!(pack_a.flight_count, 2);
        assert_eq!(pack_a.total_duration, 500);
        assert_eq!(pack_a.total_charge_used, Some(50.0)); // SUM ignores NULLs
        assert_eq!(pack_a.first_flight_date, day(2));
        assert_eq!(pack_a.last_flight_date, day(9));

        let pack_z = result[1].usage.as_ref().expect("usage");
        assert_eq!(pack_z.flight_count, 2);
        assert_eq!(pack_z.total_charge_used, Some(100.5));

        // Never-flown pack: usage is None, still listed.
        assert!(result[2].usage.is_none());
        assert_eq!(result[2].battery.name, "Unflown");
    }

    /// Empty db: empty list.
    #[test]
    fn find_all_with_usage_empty() {
        let db = TempDb::new("batteries-empty");
        let result = find_all_with_usage(&mut db.connect()).expect("batteries");
        assert!(result.is_empty());
    }
}
