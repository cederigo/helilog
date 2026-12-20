//! VBar Cloud import — **not implemented yet** (stub, prepared for later).
//!
//! The web app pulls flights from vstabi.info in
//! `apps/backend/src/import/parsers/vbar_v2*` (session list → flight details →
//! telemetry, with the account login in `options`). The desktop port is deferred;
//! this module only reserves the integration points so the rest of the pipeline
//! (format dispatch in [`super::service`], the history row's `vbar_v2` format key,
//! the source picker) already fits it:
//!
//! TODO(vbar): implement the parser here, mirroring `apps/backend/src/import/parsers/vbar_v2.ts`:
//!   - log in with username/password (form POST, session cookie),
//!   - fetch the flight list + per-flight telemetry pages,
//!   - parse them into [`super::types::ParsedImport`] (models/batteries/flights/
//!     telemetry, with `ParsedBattery` populated — VBar knows the packs),
//!   - report the backend's phases (`login`, `flights`, `batteries`) through
//!     [`super::progress::ProgressReporter`].
//!
//! TODO(vbar): dependencies this needs that the desktop crate lacks today:
//!   - an HTML parsing crate (the pages are server-rendered HTML, not JSON),
//!   - the `cookies` feature on `reqwest` (session handling across requests),
//!   - the credential options plumbed from a `VbarCredentialsForm`-equivalent screen.
//!
//! Until then, [`not_implemented`] is what [`super::service::parse_and_persist`]
//! returns for the `vbar_v2` format, so a stray re-import of an old row fails
//! cleanly with a readable message instead of silently doing nothing.

use super::ImportError;

/// The error a `vbar_v2` import fails with until the parser exists.
pub fn not_implemented() -> ImportError {
    ImportError::Pipeline("VBar Cloud import is not implemented yet".to_owned())
}
