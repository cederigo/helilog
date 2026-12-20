# helilog-desktop

A Rune (GPU-rendered Rust UI) desktop frontend for HeliLog, an RC helicopter flight logger.

Phase 1: talks to the existing Hono/SQLite backend over HTTP (`http://localhost:3000` by
default, configurable in `Settings` → persisted to `%APPDATA%\HeliLog\config.toml`).
Phase 2 (optional): the backend gets ported into this binary (sqlx on the existing Prisma
schema/SQLite file), making it a true single executable.

## Develop

```sh
rune dev
```

Edit `src/view.rs` / `src/ui/**/*.rs` for live hot-patching; struct or signature changes
trigger a rebuild and relaunch.

## Visual inspection (agent loop)

Rune renders headlessly, so the UI can be checked without a window or display server.
The one loop is `rune dev` with `--snap-on-patch`:

```sh
rune dev --no-interactive -- --snap-on-patch /tmp/opencode/helilog/desktop.png --realtime &
# edit src/view.rs or src/ui/**/*.rs fn bodies; every patch publishes a fresh
# PNG + JSON tree beside it and prints `rune-hot-pixels {"generation":N,...}`
```

- fn-body edits hot-patch in place (~1 s measured, no rebuild or restart; app state,
  scroll positions and springs are preserved).
- structural edits (new struct/type, signature, import, trait impl, dependency
  changes) trigger an automatic rebuild + relaunch; the relaunched app republishes
  its snapshot, so the loop never stalls.
- `rune dev` sets up the `hot` feature, the `rune-hot` profile and `RUNE_HOT=1`
  itself; outside `rune dev`, `--snap-on-patch` needs `--hot` or `RUNE_HOT=1`
  explicitly.
- app args after `--` are forwarded through `dx serve --args=` (space-joined; an arg
  containing whitespace is refused before dx starts).
- if dx 0.7.10 is not installed, `rune dev` falls back to a watch-and-restart
  `cargo run` loop; capture pixels with a raw one-shot run instead (below).

To drive the running app headlessly, add `--hot-control <file>`: JSON commands written
to the file are acted on and the loop republishes — `{"id":1,"tap":"log-flight"}`,
`{"id":2,"scroll":[800,400,100]}`, `{"id":3,"pause":true}`, `{"id":4,"step":0.05}`,
`{"id":5,"quit":true}`.

### Snapshots are command-driven, not change-driven

The headless loop publishes a PNG + JSON tree only on: the first frame, a
processed `--hot-control` request, or an applied hot patch. Ordinary state or
animation changes — a progress event landing, a background fetch landing, a
history row flipping — publish nothing, so the files on disk go stale while the
app keeps working: **a stale snapshot is not a frozen app.** The app's own chain
(waker → `poll` → render) keeps running; only the camera is stopped. Never
diagnose a working event-driven UI as broken just because nothing republishes.

To sample live state, force a republish by writing a control request with a
fresh `id` — `step` is the cheapest:

```json
{"id":7,"step":0.2}
```

- A repeated `id` is ignored, so bump `id` on every request.
- `step:<seconds>` advances the animation clock and republishes the current
  frame: use it to sample a running import (every ~1–2 s while a pipeline
  runs), to settle a screen transition before screenshotting, and to read
  state that landed while the loop sat idle.
- To check whether the app is really progressing (rather than the camera),
  read the app's stderr in the loop log or query the database directly —
  never the PNG.

For a one-off capture outside the loop, the raw tooling flags work without any script:
`./target/debug/helilog-desktop --snap out.png --realtime --at 2.5` (plus `--size`,
`--scale`, `--theme`, `--tree`, ... as needed; `--realtime --at N` gives background
loads wall-clock time so the shot shows data, not a loading state).

Verified end-to-end 2026-12-20 at pin `17be09df2af4` with dx 0.7.10: first snapshot
on launch, per-patch PNG + tree on fn-body edits (generation 0 → 1 → 2 over an edit
and its revert), PNG shows the rendered app.

## Build / check

```sh
cargo check
cargo test
```

## Package (Windows)

```sh
rune bundle --format portable   # or zip / msix
```

## Rune pin

Pinned to Rune `dev` revision `17be09df2af4`. Update `rune` in `Cargo.toml` and
`.rune-pin.json` together, then run `rune check --pins-only`.
