//! Flights domain — `findRecent` ported from `apps/backend/src/flight/flight.prisma.ts`.
//! The dashboard only ever needs the 5 most recent flights with their model ref, so
//! this module is deliberately narrow (the full filtered/paginated list stays backend-
//! side until the desktop grows its own flight list UI).

use chrono::NaiveDateTime;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::{flight, model};
use super::DbError;
use crate::db::models::ModelRef;

/// Number of recent flights the dashboard shows.
const RECENT_LIMIT: i64 = 5;

/// One row of the dashboard's recent-flight list: flight fields + model name.
#[allow(dead_code)] // `id` isn't rendered yet; kept for row identity (backend parity).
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
        .map(
            |(id, date, duration, max_power, max_rpm, charge_used, model_id, model_name)| Flight {
                id,
                date,
                duration,
                max_power,
                max_rpm,
                charge_used,
                model: ModelRef { id: model_id, name: model_name },
            },
        )
        .collect())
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
}
