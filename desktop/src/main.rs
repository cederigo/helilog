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
mod import;
mod state;
mod ui;
mod view;

use rune::{App, AppSpec, Tx};

use crate::state::State;

fn main() {
    let config = config::Config::load();

    // Apply pending db migrations once at startup (idempotent). A failure here is
    // non-fatal: the dashboard surfaces its own error when it opens the db.
    match db::open(&config.db_path) {
        Ok(mut conn) => {
            // Any import still `running` belonged to a process that is now gone —
            // mark it stopped (not failed) so the user can hit **Start again**
            // on it.
            if let Err(err) = db::imports::mark_stale_running_stopped(&mut conn) {
                eprintln!("HeliLog: cannot sweep stale imports: {err}");
            }
        }
        Err(err) => eprintln!("HeliLog: database setup failed: {err}"),
    }

    let mut spec = AppSpec::new("HeliLog", (1180.0, 760.0), || unreachable!(), view::view);
    spec.min_size = Some((900.0, 600.0));
    // Wire the latest-wins background request slots: `setup` attaches the waker to
    // every slot (each one needs its own) and keeps a copy for the import
    // pipelines' progress sink, `poll` drains finished answers each frame.
    spec.setup = Some(|s: &mut State, waker| {
        s.latest.set_waker(waker.clone());
        s.dashboard_latest.set_waker(waker.clone());
        s.import_action.set_waker(waker.clone());
        s.import_pipeline.set_waker(waker.clone());
        s.import_stop.set_waker(waker.clone());
        s.import_delete.set_waker(waker.clone());
        s.import_history_latest.set_waker(waker.clone());
        s.set_waker(waker);
    });
    spec.poll = Some(|s: &mut State, _, tx: &mut Tx| state::poll(s, tx));

    // Native desktop feel: wheel notches and trackpad gestures scroll immediately and clamp
    // at the viewport ends, instead of Rune's default eased glide and rubber-band momentum.
    App::new(spec)
        .init(move || State::new(config))
        .wheel_glide(false)
        .trackpad_momentum(false)
        .run();
}
