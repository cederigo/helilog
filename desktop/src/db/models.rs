//! Models domain: the `Model` table and the flight→model reference shape used by
//! list/recent queries (`include: { model: { select: { id, name } } }` on the backend).

use chrono::NaiveDateTime;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::model;
use super::DbError;

/// A flight's model reference (id + name), mirroring the backend's `ModelRef`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub id: i64,
    pub name: String,
}

/// A full model record, mirroring the backend's `Model`.
#[allow(dead_code)] // No screen lists full model records yet (only `ModelRef`).
#[derive(Debug, Clone)]
pub struct Model {
    pub id: i64,
    pub name: String,
    /// Maintenance interval in flight hours; `None` = never set.
    pub maintenance_interval: Option<f64>,
    /// Timestamp of the last maintenance; `None` = never maintained.
    pub last_maintenance: Option<NaiveDateTime>,
    pub import_id: Option<i64>,
}

/// Number of models — the connection smoke test (formerly `GET /api/models`).
#[allow(dead_code)] // Called once a screen needs a models count.
pub fn count(conn: &mut SqliteConnection) -> Result<i64, DbError> {
    Ok(model::table.count().get_result::<i64>(conn)?)
}
