# AGENTS.md

Single source of truth for coding agents working in this repository.

## Project Overview

HeliLog is a native desktop application built in **Rust + Rune (GPU UI) + Diesel/SQLite**. It owns
its local SQLite database (`<data_dir>/helilog.db`), raw import files (`<data_dir>/imports/`), and
model photos (`<data_dir>/model_photos/`) — there is no HTTP API layer or separate server process.

## Repository Layout

```text
Cargo.toml         # `helilog` crate (lib + `helilog` and `xtask` binaries)
build.rs           # Embeds Windows icon resource (`assets/logo.ico`) into `helilog.exe`
rune.toml          # Rune dev hot-patch configuration
.rune-pin.json     # Pinned Rune git revision (keep in sync with Cargo.toml)
assets/            # Brand logo SVGs, runtime PNG icon, Windows ICO icon
src/
  lib.rs           # Shared library crate (used by `helilog` and `xtask`)
  main.rs          # Binary entry point (loads config, migrates db, sweeps stale imports)
  bin/xtask.rs     # Dev tasks: `schema [--check]`, `seed <data_dir> [--force]`
  config.rs        # Persisted user config (`config.toml`) and `HELILOG_DATA_DIR` resolution
  db/              # Diesel migrations, generated `schema.rs`, domain query modules
  device/          # Removable storage / EdgeTX SD card volume detection & watcher
  format.rs        # Duration, timestamp, date, and model-age display formatting
  import/          # EdgeTX & VBar Cloud parsers, persist layer, `ProgressSink`
  notifications.rs # Top-of-app notification model, store, and banner projection
  state.rs         # App state, routing, typed `Latest<T>` slots, `poll()`, queues
  view.rs          # App shell (sidebar + content pane), Activity home, placeholder screens
  ui/              # Themes, reusable UI primitives, Flights/Detail/Import/Settings screens
.github/workflows/ # CI / Windows standalone `.exe` release build
```

## Required Verification Gates

Run from the repository root:

| Trigger | Required Command |
| --- | --- |
| Any Rust change | `cargo check --all-targets && cargo test` |
| Any change under `src/db/migrations/` | `cargo run --bin xtask -- schema --check` |
| Updating the `rune` git revision | Update `Cargo.toml` and `.rune-pin.json` together, then `rune check --pins-only` |
| Any UI change in `src/view.rs` or `src/ui/**` | Run the isolated Rune visual loop and inspect the rendered PNG before finishing |

## Data Isolation (Mandatory for Agents)

**Never** run `helilog`, `rune dev`, or `xtask seed` against the user's real OS config
directory (`~/.config/HeliLog/` or `%APPDATA%\HeliLog\`). Startup runs migrations and sweeps
`running` imports to `stopped`.

Always set **`HELILOG_DATA_DIR`** to a fresh temp directory:
- All state lives under `<data_dir>/`: `config.toml`, `helilog.db`, `imports/`, and `model_photos/`.
- When `HELILOG_DATA_DIR` is set and non-empty, the real OS config directory is never read or written.
- Use `cargo run --bin xtask -- seed "$DATA_DIR"` for populated fixtures, or an empty directory to
  verify empty states.

## Rune Visual Loop

Full runbook (hot-patch vs. rebuild, `--snap-on-patch`, sibling `.json` tree, `--hot-control`,
command-driven snapshots, `dx` cleanup, fallback one-shot): **[`README.md`](./README.md)**.

Key reminders:
- **Snapshots are command-driven:** the loop only republishes on first frame, a processed
  `--hot-control` request, or an applied hot patch. A stale PNG during background work is normal —
  bump `id` and send `{"id":N,"step":0.2}` to sample live state, and check stderr/DB for liveness.
- **Clean up `dx serve`:** sending `{"id":N,"quit":true}` exits the app binary only; `dx serve`
  stays bound to port `18745` until terminated.
- **Use PNGs for visual verification only:** during iteration (driving flows, checking text,
  state transitions, or bounds), read the sibling `.json` tree (`desktop.json`), `rune-hot-pixels`
  stdout, `cargo test`, or DB/stderr instead of opening the PNG on every step. Inspect the PNG
  only when verifying visual rendering (layout, styling, contrast, clipping, z-order, custom
  charts/graphics) and for final sign-off on affected screens before finishing.

## Coding Standards

- Keep `#![forbid(unsafe_code)]`.
- Keep Diesel types inside `src/db/`; `src/view.rs` and `src/ui/` consume owned view structs only.
- Use bound parameters (`.bind(...)`) in any raw `diesel::sql_query`; never interpolate values.
- Use dedicated typed `Latest<T>` slots per independent background task.
- Keep `src/db/schema.rs` generated — edit migrations under `src/db/migrations/`, then run
  `cargo run --bin xtask -- schema`.
- When keying dynamic sibling lists in Rune, capture stable identity (id/path/name), not loop index.
