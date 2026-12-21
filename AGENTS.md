# AGENTS.md

Single source of truth for coding agents working in this repository.

## Project Direction

- **`desktop/`** (Rust + Rune GPU UI + Diesel/SQLite) is the **primary HeliLog application**.
  It owns its local SQLite database and raw import files — there is no HTTP API layer.
- **`apps/backend/`**, **`apps/frontend/`**, and **`packages/shared/`** are **frozen reference code**
  for porting missing desktop screens (`Flights`, `Models`, `Batteries`, `Settings`, detail views,
  charts) and matching parity/formatting rules. Do not modify them unless explicitly asked.
- **`openspec/`** contains the repo's spec-driven change workflow (proposal → design → specs →
  tasks). Archived completed changes live in `openspec/changes/archive/`.

## Repository Layout

```text
desktop/           # Primary app: Rune UI + Diesel SQLite + local import pipelines
  src/lib.rs       # Shared library crate (used by helilog and xtask)
  src/main.rs      # Binary entry point (loads config, migrates db, sweeps stale imports)
  src/bin/xtask.rs # Dev tasks: `schema [--check]`, `seed <data_dir> [--force]`
  src/db/          # Diesel migrations, generated schema.rs, domain query modules
  src/import/      # EdgeTX & VBar Cloud parsers, persist layer, ProgressSink
  src/state.rs     # App state, typed Latest<T> slots, poll(), progress queue
  src/view.rs      # Shell + dashboard + placeholder screens
  src/ui/          # Theme, reusable UI primitives, import screens
apps/backend/      # Frozen reference (Hono + Prisma + SQLite)
apps/frontend/     # Frozen reference (React + Vite + TypeScript)
packages/shared/   # Frozen reference (shared TS types / Zod schemas)
```

## Required Verification Gates

Run from `desktop/`:

| Trigger | Required Command |
| --- | --- |
| Any Rust change | `cargo check --all-targets && cargo test` |
| Any change under `src/db/migrations/` | `cargo run --bin xtask -- schema --check` |
| Updating the `rune` git revision | Update `Cargo.toml` and `.rune-pin.json` together, then `rune check --pins-only` |
| Any UI change in `src/view.rs` or `src/ui/**` | Run the isolated Rune visual loop and inspect the rendered PNG before finishing |
| Porting a missing screen | Compare against the matching files in `apps/frontend/src/` and `apps/backend/src/` |

## Data Isolation (Mandatory for Agents)

**Never** run `helilog`, `rune dev`, or `xtask seed` against the user's real OS config
directory (`~/.config/HeliLog/` or `%APPDATA%\HeliLog\`). Startup runs migrations and sweeps
`running` imports to `stopped`.

Always set **`HELILOG_DATA_DIR`** to a fresh temp directory:
- All state lives under `<data_dir>/`: `config.toml`, `helilog.db`, and `imports/`.
- When `HELILOG_DATA_DIR` is set and non-empty, the real OS config directory is never read or written.
- Use `cargo run --bin xtask -- seed "$DATA_DIR"` for populated fixtures, or an empty directory to
  verify empty states.

## Rune Visual Loop

Full runbook (hot-patch vs. rebuild, `--snap-on-patch`, sibling `.json` tree, `--hot-control`,
command-driven snapshots, `dx` cleanup, fallback one-shot): **`desktop/README.md`**.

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

## Coding Standards (Rust / `desktop/`)

- Keep `#![forbid(unsafe_code)]`.
- Keep Diesel types inside `src/db/`; `src/view.rs` and `src/ui/` consume owned view structs only.
- Use bound parameters (`.bind(...)`) in any raw `diesel::sql_query`; never interpolate values.
- Use dedicated typed `Latest<T>` slots per independent background task.
- Keep `src/db/schema.rs` generated — edit migrations under `src/db/migrations/`, then run
  `cargo run --bin xtask -- schema`.
- When keying dynamic sibling lists in Rune, capture stable identity (id/path/name), not loop index.
- Do not commit `.only`/`.skip` if touching reference JS tests.
