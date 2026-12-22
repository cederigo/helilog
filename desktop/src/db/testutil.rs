//! Test helpers: throwaway databases and row inserts, shared by the domain tests.
//! Each [`TempDb`] gets its own directory under the system temp dir (removed on drop),
//! so parallel `cargo test` runs never collide.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

use chrono::NaiveDateTime;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::{MIGRATIONS, connect};
use diesel_migrations::MigrationHarness;

/// A database file in a temp dir, removed (with all WAL sidecars) on drop.
pub struct TempDb {
    dir: PathBuf,
    path: PathBuf,
}

static COUNTER: AtomicU32 = AtomicU32::new(0);

impl TempDb {
    /// Fresh db file with **all** migrations applied (the normal test starting point).
    pub fn new(name: &str) -> Self {
        let db = Self::empty(name);
        let mut conn = db.raw_connect();
        conn.run_pending_migrations(MIGRATIONS)
            .expect("apply migrations");
        super::import_rules::finalize_pending_migration_rules(&mut conn)
            .expect("finalize migration rules");
        db
    }

    /// Fresh db file with **no** migrations applied (for migration-level tests).
    pub fn empty(name: &str) -> Self {
        let dir = temp_dir(name);
        let path = dir.join("test.db");
        Self { dir, path }
    }

    /// A connection with the production pragmas (WAL etc.), like the app opens.
    pub fn connect(&self) -> SqliteConnection {
        connect(&self.path).expect("connect to test db")
    }

    /// Raw connection without pragmas — for migration-level tests.
    fn raw_connect(&self) -> SqliteConnection {
        SqliteConnection::establish(self.path_str()).expect("create test db")
    }

    fn path_str(&self) -> &str {
        self.path.to_str().expect("test db path is UTF-8")
    }

    /// Path of the underlying db file.
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDb {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn temp_dir(name: &str) -> PathBuf {
    let serial = COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "helilog-desktop-test-{name}-{}-{serial}",
        std::process::id()
    ));
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

/// Insert a model row (minimal: id + name; timestamps set to `now`) along with
/// its initial import alias rule so import resolution tests see realistic state.
pub fn insert_model(conn: &mut SqliteConnection, id: i64, name: &str) {
    let now = chrono::Utc::now().naive_utc();
    diesel::sql_query(
        "INSERT INTO model (id, name, created_at, updated_at) VALUES (?, ?, ?, ?)",
    )
    .bind::<diesel::sql_types::BigInt, _>(id)
    .bind::<diesel::sql_types::Text, _>(name)
    .bind::<diesel::sql_types::Timestamp, _>(now)
    .bind::<diesel::sql_types::Timestamp, _>(now)
    .execute(conn)
    .expect("insert model");
    super::import_rules::ensure_alias_tx(conn, id, name).expect("insert initial model alias");
}

/// Insert a battery row (minimal: id + name + capacity + cells).
pub fn insert_battery(conn: &mut SqliteConnection, id: i64, name: &str, capacity: i64, cells: i64) {
    let now = chrono::Utc::now().naive_utc();
    diesel::sql_query(
        "INSERT INTO battery (id, name, capacity, cells, created_at, updated_at) \
         VALUES (?, ?, ?, ?, ?, ?)",
    )
    .bind::<diesel::sql_types::BigInt, _>(id)
    .bind::<diesel::sql_types::Text, _>(name)
    .bind::<diesel::sql_types::BigInt, _>(capacity)
    .bind::<diesel::sql_types::BigInt, _>(cells)
    .bind::<diesel::sql_types::Timestamp, _>(now)
    .bind::<diesel::sql_types::Timestamp, _>(now)
    .execute(conn)
    .expect("insert battery");
}

/// Insert a flight with a native (`YYYY-MM-DD HH:MM:SS`) datetime.
pub fn insert_flight(
    conn: &mut SqliteConnection,
    model_id: i64,
    id: i64,
    date: NaiveDateTime,
    duration: i64,
    charge_used: Option<f64>,
    battery_id: Option<i64>,
) {
    let now = chrono::Utc::now().naive_utc();
    diesel::sql_query(
        "INSERT INTO flight (id, model_id, date, duration, charge_used, battery_id, \
         created_at, updated_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind::<diesel::sql_types::BigInt, _>(id)
    .bind::<diesel::sql_types::BigInt, _>(model_id)
    .bind::<diesel::sql_types::Timestamp, _>(date)
    .bind::<diesel::sql_types::BigInt, _>(duration)
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::Double>, _>(charge_used)
    .bind::<diesel::sql_types::Nullable<diesel::sql_types::BigInt>, _>(battery_id)
    .bind::<diesel::sql_types::Timestamp, _>(now)
    .bind::<diesel::sql_types::Timestamp, _>(now)
    .execute(conn)
    .expect("insert flight");
}
