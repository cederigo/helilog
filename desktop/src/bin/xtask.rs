//! Developer tasks for the desktop app (run with `cargo run --bin xtask -- <task>`):
//!
//! - `schema` — regenerate `src/db/schema.rs` from the embedded migrations:
//!   apply them to a scratch db, then run `diesel print-schema`. The migration
//!   DDL is snake_case, so the generated identifiers need no transform.
//!   Requires the Diesel CLI:
//!   `cargo install diesel_cli --no-default-features --features sqlite --locked`.
//! - `schema --check` — fail (exit 1) if `src/db/schema.rs` is out of date.

use std::path::{Path, PathBuf};
use std::process::{Command, exit};

use diesel::connection::SimpleConnection;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;
use diesel_migrations::{EmbeddedMigrations, MigrationHarness, embed_migrations};

/// Same scripts the app embeds (path is relative to the crate root).
const MIGRATIONS: EmbeddedMigrations = embed_migrations!("src/db/migrations");

/// Schema file this tool regenerates, relative to the crate root.
const SCHEMA_PATH: &str = "src/db/schema.rs";

/// Header of `src/db/schema.rs`, above the generated block. Kept here so
/// regeneration and `--check` compare the complete file.
const SCHEMA_HEADER: &str = "//! Typed table definitions, generated from the embedded migrations with\n\
    //! `cargo run --bin xtask -- schema` (scratch db → `diesel print-schema`). The\n\
    //! migration DDL is snake_case, so the generated identifiers need no transform.\n\
    //! Do not edit by hand; `--check` verifies the file matches the migrations.";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("schema") => schema(&args[1..]),
        Some(other) => Err(format!(
            "unknown task `{other}`; expected `schema` (see the source for details)"
        )),
        None => Err("usage: xtask schema [--check]".to_owned()),
    };
    if let Err(err) = result {
        eprintln!("xtask: {err}");
        exit(1);
    }
}

fn schema(args: &[String]) -> Result<(), String> {
    let check = match args {
        [] => false,
        [first] if first == "--check" => true,
        [other, ..] => return Err(format!("unexpected argument `{other}`")),
    };

    let scratch = std::env::temp_dir().join(format!(
        "helilog-xtask-schema-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis())
            .unwrap_or(0)
    ));
    std::fs::create_dir_all(&scratch).map_err(|err| format!("create scratch dir: {err}"))?;
    let scratch_db = scratch.join("schema.db");

    let result = generate_schema(&scratch_db).and_then(|generated| {
        let path = schema_file_path();
        if check {
            let current = std::fs::read_to_string(&path)
                .map_err(|err| format!("read {}: {err}", path.display()))?;
            if current.trim_end() == generated.trim_end() {
                println!("{} is up to date", SCHEMA_PATH);
                return Ok(());
            }
            return Err(format!(
                "{} is out of date — run `cargo run --bin xtask -- schema`",
                SCHEMA_PATH
            ));
        }
        std::fs::write(&path, generated)
            .map_err(|err| format!("write {}: {err}", path.display()))?;
        println!("wrote {}", path.display());
        Ok(())
    });

    let _ = std::fs::remove_dir_all(&scratch);
    result
}

/// Apply the embedded migrations to a scratch db and run `diesel print-schema` on it.
fn generate_schema(scratch_db: &Path) -> Result<String, String> {
    let scratch_path_str = source_path(scratch_db)?;
    let mut conn = open_with_pragmas(&scratch_path_str)?;
    conn.run_pending_migrations(MIGRATIONS)
        .map_err(|err| format!("apply migrations to scratch db: {err}"))?;
    drop(conn);

    let output = Command::new("diesel")
        .args([
            "print-schema",
            "--database-url",
            &scratch_path_str,
            // `INTEGER PRIMARY KEY` columns are rowid aliases; detect them as
            // `BigInt` so the generated pk types match the `BIGINT` columns.
            "--sqlite-integer-primary-key-is-bigint",
        ])
        .output()
        .map_err(|err| {
            format!(
                "run `diesel print-schema` (install the CLI with \
                 `cargo install diesel_cli --no-default-features --features sqlite --locked`): {err}"
            )
        })?;
    if !output.status.success() {
        return Err(format!(
            "`diesel print-schema` failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let body = String::from_utf8(output.stdout)
        .map_err(|err| format!("print-schema output is not UTF-8: {err}"))?;
    Ok(format!("{SCHEMA_HEADER}\n\n{}\n", body.trim_end_matches('\n')))
}

fn schema_file_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(SCHEMA_PATH)
}

/// Open with the same connection pragmas the app uses (kept in sync with `db::connect`).
fn open_with_pragmas(path: &str) -> Result<SqliteConnection, String> {
    let mut conn = SqliteConnection::establish(path)
        .map_err(|err| format!("open {path}: {err}"))?;
    conn.batch_execute(
        "PRAGMA journal_mode = WAL; \
         PRAGMA foreign_keys = ON; \
         PRAGMA busy_timeout = 5000;",
    )
    .map_err(|err| format!("set connection pragmas: {err}"))?;
    Ok(conn)
}

fn source_path(path: &Path) -> Result<String, String> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| format!("path is not valid UTF-8: {}", path.display()))
}
