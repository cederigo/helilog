//! Local SQLite database layer — the desktop app owns its own database file
//! (`<config dir>/helilog.db` by default) instead of going through the backend HTTP
//! API, so the app can eventually stand alone.
//!
//! Layout:
//! - `migrations/` — Diesel migration scripts, embedded via [`embed_migrations!`].
//!   `20261219000000_init` carries the complete schema; rows written through Diesel
//!   store datetimes in its native SQLite format (`YYYY-MM-DD HH:MM:SS`), which
//!   compares and orders correctly as raw text.
//! - `schema.rs` — typed table definitions, generated from the schema with
//!   `cargo run --bin xtask -- schema` (see `src/bin/xtask.rs`).
//! - one submodule per domain (`stats`, `flights`, `batteries`, …), each exposing plain
//!   functions that take `&mut SqliteConnection` and return typed view structs with
//!   `chrono::NaiveDateTime` fields. The view layer never sees Diesel types.
//!
//! This is the pattern to replicate for every backend endpoint: port the query and the
//! service-layer arithmetic into a domain submodule, return a small owned struct, and
//! call it from the state layer inside its latest-wins background closure.
//!
//! Connections: one fresh connection per request (WAL mode, so readers never block the
//! writer); migrations run once at startup via [`open`]. No pool needed at this scale.

pub mod batteries;
pub mod flights;
pub mod import_rules;
pub mod imports;
pub mod models;
pub mod schema;
pub mod stats;

#[cfg(test)]
pub mod testutil;

use std::fmt::{self, Display};
use std::path::Path;

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};

/// Embedded migration scripts; see `migrations/`.
pub const MIGRATIONS: EmbeddedMigrations = embed_migrations!("src/db/migrations");

/// A database-layer failure (connection, migration, or query).
#[derive(Debug)]
pub struct DbError(pub String);

impl Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for DbError {}

impl From<diesel::result::Error> for DbError {
    fn from(err: diesel::result::Error) -> Self {
        Self(err.to_string())
    }
}

impl From<diesel::result::ConnectionError> for DbError {
    fn from(err: diesel::result::ConnectionError) -> Self {
        Self(err.to_string())
    }
}

/// Migration harness methods return `diesel::migration::Result`, a boxed error.
impl From<Box<dyn std::error::Error + Send + Sync>> for DbError {
    fn from(err: Box<dyn std::error::Error + Send + Sync>) -> Self {
        Self(err.to_string())
    }
}

/// Open a connection to the database at `path`, setting the connection pragmas.
///
/// Does **not** run migrations — use [`open`] for that (once, at startup).
pub fn connect(path: &Path) -> Result<SqliteConnection, DbError> {
    let path = path
        .to_str()
        .ok_or_else(|| DbError(format!("database path is not valid UTF-8: {}", path.display())))?;
    let mut conn = SqliteConnection::establish(path)?;
    // busy_timeout first: it must also apply to the other pragmas — a
    // `journal_mode` switch that races another connection's lock would
    // otherwise fail immediately under the default 0 ms timeout. WAL:
    // dashboard reads never block a concurrent writer. Foreign keys on so
    // future writes enforce them.
    conn.batch_execute(
        "PRAGMA busy_timeout = 5000; \
         PRAGMA journal_mode = WAL; \
         PRAGMA foreign_keys = ON;",
    )?;
    Ok(conn)
}

/// Open the database and apply any pending migrations. Call once at startup; the
/// per-request [`connect`] handles then need no migration work.
///
/// Creates the parent directory if needed, so a fresh `<config dir>/helilog.db`
/// just works.
pub fn open(path: &Path) -> Result<SqliteConnection, DbError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|err| {
            DbError(format!(
                "cannot create database directory {}: {err}",
                parent.display()
            ))
        })?;
    }
    let mut conn = connect(path)?;
    conn.run_pending_migrations(MIGRATIONS)?;
    import_rules::finalize_pending_migration_rules(&mut conn)?;
    Ok(conn)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::schema::flight;
    use crate::db::testutil::TempDb;

    /// [`open`] is idempotent: migrating an already-migrated db changes nothing.
    #[test]
    fn open_is_idempotent() {
        let db = TempDb::new("idempotent");
        let mut conn = open(db.path()).expect("open migrated db");
        // Still usable and still consistent.
        let count: i64 = flight::table.count().get_result::<i64>(&mut conn).expect("count");
        assert_eq!(count, 0);
    }

    /// [`open`] creates missing parent directories (fresh config dir on first run).
    #[test]
    fn open_creates_missing_parent_dir() {
        let db = TempDb::empty("open-mkdir");
        let nested = db
            .path()
            .parent()
            .expect("temp dir")
            .join("nested")
            .join("helilog.db");
        let mut conn = open(&nested).expect("open creates parents");
        let count: i64 = flight::table.count().get_result::<i64>(&mut conn).expect("count");
        assert_eq!(count, 0);
    }

    /// The `20261221000000_model_photos_and_vbar_format` migration normalizes legacy
    /// `vbar_v2` import rows to `vbar-cloud` and creates the `model_photo` table.
    #[test]
    fn migration_normalizes_legacy_vbar_v2_to_vbar_cloud() {
        use crate::db::schema::import;
        use diesel::connection::SimpleConnection;

        let db = TempDb::empty("migrate-vbar-format");
        let mut conn = connect(db.path()).expect("connect");
        // Apply only the initial schema, insert a legacy `vbar_v2` import row, then run migrations.
        conn.batch_execute(include_str!("migrations/20261219000000_init/up.sql"))
            .expect("apply init ddl");
        diesel::sql_query(
            "CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)",
        )
        .execute(&mut conn)
        .expect("create diesel migrations table");
        diesel::sql_query(
            "INSERT INTO __diesel_schema_migrations (version) VALUES ('20261219000000')",
        )
        .execute(&mut conn)
        .expect("record init migration");
        diesel::sql_query(
            "INSERT INTO import (format, raw_data_path, updated_at, status) VALUES ('vbar_v2', '/tmp/2_vbar_v2', '2026-12-20 00:00:00', 'complete')",
        )
        .execute(&mut conn)
        .expect("insert legacy vbar_v2 row");
        drop(conn);

        let mut migrated = open(db.path()).expect("run pending migrations");
        let fmt: String = import::table
            .select(import::format)
            .first(&mut migrated)
            .expect("read migrated format");
        assert_eq!(fmt, "vbar-cloud");
    }

    /// Migrating an existing database with pre-existing models backfills one
    /// finalized `model_import_rule` alias per model using `normalize_source_key`.
    #[test]
    fn migration_backfills_import_aliases_for_existing_models() {
        use diesel::connection::SimpleConnection;

        let db = TempDb::empty("migrate-import-rules-backfill");
        let mut conn = connect(db.path()).expect("connect");
        conn.batch_execute(include_str!("migrations/20261219000000_init/up.sql"))
            .expect("apply init ddl");
        conn.batch_execute(include_str!(
            "migrations/20261221000000_model_photos_and_vbar_format/up.sql"
        ))
        .expect("apply second migration ddl");
        diesel::sql_query(
            "CREATE TABLE __diesel_schema_migrations (version VARCHAR(50) PRIMARY KEY NOT NULL, run_on TIMESTAMP NOT NULL DEFAULT CURRENT_TIMESTAMP)",
        )
        .execute(&mut conn)
        .expect("create diesel migrations table");
        for ver in ["20261219000000", "20261221000000"] {
            diesel::sql_query("INSERT INTO __diesel_schema_migrations (version) VALUES (?)")
                .bind::<diesel::sql_types::Text, _>(ver)
                .execute(&mut conn)
                .expect("record migration");
        }
        diesel::sql_query(
            "INSERT INTO model (id, name, created_at, updated_at) VALUES (1, 'Logo 700', '2026-12-20 00:00:00', '2026-12-20 00:00:00')",
        )
        .execute(&mut conn)
        .expect("insert model 1");
        diesel::sql_query(
            "INSERT INTO model (id, name, created_at, updated_at) VALUES (2, 'GOOSKY S2', '2026-12-20 00:00:00', '2026-12-20 00:00:00')",
        )
        .execute(&mut conn)
        .expect("insert model 2");
        drop(conn);

        let mut migrated = open(db.path()).expect("run pending migrations + finalize rules");
        let rules = import_rules::list_all(&mut migrated).expect("list rules");
        assert_eq!(rules.len(), 2);
        assert_eq!(rules[0].source_key, "gooskys2");
        assert_eq!(rules[0].target_model_id, Some(2));
        assert_eq!(rules[1].source_key, "logo700");
        assert_eq!(rules[1].target_model_id, Some(1));
    }
}
