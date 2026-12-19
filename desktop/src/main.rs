#![forbid(unsafe_code)]

//! HeliLog desktop — a Rune (GPU-rendered Rust UI) frontend for the HeliLog backend.
//!
//! Phase 1 talks to the existing Hono/SQLite backend over HTTP; the backend itself stays
//! TypeScript + Docker. Phase 2 (optional) ports the backend into this same binary.

pub mod api;
mod config;
mod format;
mod state;
mod ui;
mod view;

use rune::{App, AppSpec, Tx};

use crate::state::State;

fn main() {
    let config = config::Config::load();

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
