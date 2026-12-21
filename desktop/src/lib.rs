#![forbid(unsafe_code)]

//! HeliLog desktop library — a Rune (GPU-rendered Rust UI) application that owns
//! its local SQLite database (`<data_dir>/helilog.db`, migrations run at startup)
//! and raw import files (`<data_dir>/imports/`).
//!
//! Exposed as a library crate so binaries (`helilog`, `xtask`) share the
//! database layer, connection pragmas, and configuration resolution.

pub mod config;
pub mod db;
pub mod device;
pub mod format;
pub mod import;
pub mod notifications;
pub mod state;
pub mod ui;
pub mod view;
