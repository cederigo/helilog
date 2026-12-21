# helilog-desktop

A Rune (GPU-rendered Rust UI) desktop application for HeliLog, an RC helicopter flight logger.

`helilog-desktop` is the **primary HeliLog app**. It owns its local SQLite database via Diesel
(migrations run automatically at startup) and stores raw imported logs locally — there is no HTTP
backend or separate server process.

## Data directory & DB isolation

All persistent state lives under a single `data_dir`:

```text
<data_dir>/
├── config.toml      # optional user overrides (e.g. custom db_path)
├── helilog.db       # SQLite database (plus -wal / -shm sidecars)
└── imports/         # raw files per import: <id>_<format>/
```

Resolution order:
1. **`HELILOG_DATA_DIR`** env var (when set and non-empty). When set, the real OS config directory
   is **never** read or written.
2. OS default: `%APPDATA%\HeliLog` on Windows, `$XDG_CONFIG_HOME/HeliLog` (or
   `~/.config/HeliLog`) elsewhere.

At startup the binary prints the resolved paths to stderr:

```text
HeliLog: data dir = <data_dir> (db = <db_path>)
```

Because startup runs migrations and sweeps stale `running` imports to `stopped`, always pass an
isolated `HELILOG_DATA_DIR` during dev tests and headless agent runs.

## Develop

```sh
# Optional: run against an isolated directory with sample data
DATA_DIR="$(mktemp -d -t helilog-dev.XXXXXX)"
cargo run --bin xtask -- seed "$DATA_DIR"
HELILOG_DATA_DIR="$DATA_DIR" rune dev
```

Edit `src/view.rs` / `src/ui/**/*.rs` for live hot-patching; struct, signature, import, trait, or
dependency changes trigger a rebuild and relaunch.

## Developer tasks (`xtask`)

```sh
cargo run --bin xtask -- schema           # regenerate src/db/schema.rs from migrations
cargo run --bin xtask -- schema --check   # fail (exit 1) if src/db/schema.rs is stale
cargo run --bin xtask -- seed <data_dir>  # populate deterministic fixture data (refuses OS default dir unless --force)
```

`schema` requires the Diesel CLI:
`cargo install diesel_cli --no-default-features --features sqlite --locked`.

## Visual inspection (agentic loop)

Rune renders headlessly, so the UI can be inspected without a window or display server.

### 1. Prepare isolated data and snapshot directories

Use unique per-session directories (never touch `~/.config/HeliLog/`):

```sh
DATA_DIR="$(mktemp -d -t helilog-rune.XXXXXX)"
SNAP_DIR="$(mktemp -d -t helilog-snap.XXXXXX)"

# Optional: seed realistic sample data (skip to verify empty states)
cargo run --bin xtask -- seed "$DATA_DIR"
```

### 2. Start the headless hot-patch loop

From `desktop/`:

```sh
HELILOG_DATA_DIR="$DATA_DIR" \
  rune dev --no-interactive -- \
  --snap-on-patch "$SNAP_DIR/desktop.png" \
  --hot-control "$SNAP_DIR/control.json" \
  --realtime
```

- `rune dev` enables the `hot` feature, the `rune-hot` profile, and `RUNE_HOT=1` automatically.
- App args after `--` are forwarded via `dx serve --args=` (space-joined; **any arg containing
  whitespace is refused before `dx` starts**). Use `HELILOG_DATA_DIR` for data isolation so paths
  with spaces work cleanly across rebuilds.
- To run multiple loops in parallel, pass a distinct `--port <port>` to `dx` (default is `18745`).
- If `dx 0.7.10` is missing, `rune dev` falls back to a watch-and-restart `cargo run` loop; use
  the one-shot capture below instead.

### 3. Wait for readiness

Wait for the initial `rune-hot-pixels` line on stdout before reading any snapshot:

```text
rune-hot-pixels {"generation":0,"pid":...,"state":"...","request":null,"pixels_ns":...,"scrolls":[...],"motion":[]}
```

Files emitted on each publish:
- `$SNAP_DIR/desktop.png` — rendered framebuffer
- `$SNAP_DIR/desktop.json` — sibling UI/a11y tree (same stem, `.json` extension)

### 4. Edit & verify cycle

- **fn-body edits** in `src/view.rs` / `src/ui/**/*.rs` hot-patch in place (~1 s, app state,
  scroll positions, and springs preserved) and emit a new `rune-hot-pixels` generation.
- **structural edits** (new struct/type, signature, import, trait impl, dependency changes)
  trigger an automatic rebuild + relaunch and republish.
- Prefer reading `$SNAP_DIR/desktop.json` (and `rune-hot-pixels` stdout / DB / stderr) during
  intermediate steps to verify state, text, and navigation. Open and inspect `$SNAP_DIR/desktop.png`
  only for visual verification (layout, styling, clipping, contrast, z-order, charts) and final
  sign-off on affected screens — not after every generation.

### 5. Drive screens headlessly (`--hot-control`)

Write a JSON object with a **strictly new `id`** to `$SNAP_DIR/control.json` (repeated `id`s are
ignored):

```json
{"id":1,"tap":"log-flight"}
{"id":2,"scroll":[800,400,100]}
{"id":3,"pause":true}
{"id":4,"step":0.2}
{"id":5,"quit":true}
```

### Snapshots are command-driven, not change-driven

The headless loop publishes PNG + JSON only on:
1. the first frame,
2. a processed `--hot-control` request, or
3. an applied hot patch.

Ordinary state or animation changes (a pushed import progress event, a background DB fetch
landing, a row changing status) publish nothing, so the files on disk go stale while the app keeps
working: **a stale snapshot is not a frozen app.** The app's own chain (waker → `poll` → render)
keeps running; only the camera is stopped.

To sample live state, force a republish with `step` and a fresh `id`:

```json
{"id":7,"step":0.2}
```

Judge liveness of background work from stderr logs or by querying `<data_dir>/helilog.db`
directly — never from an unrefreshed PNG.

### 6. Clean shutdown & cleanup

- Sending `{"id":N,"quit":true}` exits the **app binary only**; `dx serve` remains alive bound
  to port `18745`. Always stop the `rune dev` / `dx serve` process (Ctrl+C, task kill, or PID
  kill) when finished, otherwise the next `rune dev` will fail with `Address already in use`.
- Delete `$DATA_DIR` and `$SNAP_DIR` when done.

### One-shot capture (outside the loop)

```sh
HELILOG_DATA_DIR="$DATA_DIR" \
  cargo run -- --snap "$SNAP_DIR/desktop.png" --realtime --at 2.5 --tree "$SNAP_DIR/desktop.json"
```

`--realtime --at N` gives background SQLite loads wall-clock time so the screenshot shows loaded
data instead of a loading state. `--tree` requires an explicit output file path.

Verified end-to-end 2026-12-20 at pin `17be09df2af4` with `dx 0.7.10` (both seeded dashboard and
Import chooser via `--hot-control`, sibling `.json` tree, `HELILOG_DATA_DIR` isolation, and
`quit: true` leaving `dx serve` running on `18745`).

## Build / check

```sh
cargo check --all-targets
cargo test
cargo run --bin xtask -- schema --check
rune check --pins-only
```

## Package (Windows)

### Standalone `.exe` via GitHub Actions (from WSL2 / Linux)

Trigger the **Windows Standalone EXE** workflow (`.github/workflows/windows-exe.yml`) from the
GitHub **Actions** tab — or via `gh workflow run windows-exe.yml` — or push a `v*` tag. It builds
`x86_64-pc-windows-msvc` natively on `windows-latest` with SQLite statically bundled and uploads
`helilog.exe` as the `helilog-windows-x86_64` artifact.

### Full bundle natively on Windows

```sh
rune bundle --format portable   # or zip / msix
```

## Rune pin

Pinned to Rune `dev` revision `17be09df2af4`. Update `rune` in `Cargo.toml` and `.rune-pin.json`
together, then run `rune check --pins-only`.
