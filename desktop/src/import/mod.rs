//! The import pipeline: parsers turn raw files into [`types::ParsedImport`],
//! [`persist`] writes it to the local db, and [`service`] orchestrates the row
//! lifecycle (create → run → reimport → delete) behind the import screens.
//!
//! Rust port of `apps/backend/src/import/` — the desktop owns its own SQLite db
//! (see [`crate::db`]), so the pipeline runs here instead of over HTTP. The web's
//! progress semantics (throttled row updates, warnings, idempotent retries) carry
//! over unchanged; see [`progress::ProgressReporter`].

pub mod edgetx;
pub mod fingerprint;
pub mod metrics;
pub mod persist;
pub mod progress;
pub mod service;
pub mod types;
pub mod vbar;

use std::fmt::{self, Display};

use crate::db::DbError;

/// Anything that can go wrong in the import pipeline. The message ends up in
/// `import.error_message` (and the UI's error alert), so it must read as a
/// user-facing sentence.
#[derive(Debug)]
pub enum ImportError {
    /// A database failure (connection, query, transaction).
    Db(DbError),
    /// A filesystem failure (saving raw files, reading a dropped log).
    Io(std::io::Error),
    /// A pipeline-level problem with a clear message (unknown format, missing
    /// input, unimplemented source, …).
    Pipeline(String),
    /// The user stopped the run. Not a failure: the row is already marked
    /// `stopped` (written when the Stop was pressed), so the pipeline just
    /// unwinds at its next checkpoint and [`service::run_pipeline`] swallows it.
    Cancelled,
}

impl Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Db(err) => write!(f, "{err}"),
            Self::Io(err) => write!(f, "{err}"),
            Self::Pipeline(message) => f.write_str(message),
            Self::Cancelled => f.write_str("Import stopped"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<DbError> for ImportError {
    fn from(err: DbError) -> Self {
        Self::Db(err)
    }
}

impl From<diesel::result::Error> for ImportError {
    fn from(err: diesel::result::Error) -> Self {
        Self::Db(err.into())
    }
}

impl From<std::io::Error> for ImportError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}
