#![forbid(unsafe_code)]

//! HeliLog desktop — a Rune (GPU-rendered Rust UI) client that owns its local SQLite
//! database: the dashboard reads from `<config dir>/helilog.db` (migrations run at
//! startup) instead of the backend HTTP API, so the app can eventually stand alone.
//! The backend itself stays TypeScript + Docker; `api.rs` (HTTP client) survives only
//! for the Settings connection smoke test until that moves to the db too.

mod api;
mod config;
mod db;
mod format;
mod state;
mod ui;
mod view;

use rune::{App, AppSpec, Tx};

use crate::state::State;

fn main() {
    let config = config::Config::load();

    // Apply pending db migrations once at startup (idempotent). A failure here is
    // non-fatal: the dashboard surfaces its own error when it opens the db.
    if let Err(err) = db::open(&config.db_path) {
        eprintln!("HeliLog: database setup failed: {err}");
    }

    let mut spec = AppSpec::new("HeliLog", (1180.0, 760.0), || unreachable!(), view::view);
    spec.min_size = Some((900.0, 600.0));
    // Wire the latest-wins background request slot: `setup` attaches the waker,
    // `poll` drains finished answers each frame.
    spec.setup = Some(|s: &mut State, waker| s.latest.set_waker(waker));
    spec.poll = Some(|s: &mut State, _, tx: &mut Tx| state::poll(s, tx));

    // Native desktop feel: wheel notches and trackpad gestures scroll immediately and clamp
    // at the viewport ends, instead of Rune's default eased glide and rubber-band momentum.
    App::new(spec)
        .init(move || State::new(config))
        .wheel_glide(false)
        .trackpad_momentum(false)
        .run();
}
