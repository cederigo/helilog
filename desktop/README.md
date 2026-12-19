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

Rune renders headlessly, so the UI can be checked without a window or display server:

```sh
./snap.sh                     # cargo build + offscreen PNG, data-ready at t=2.5s
OUT=x.png AT=5 ./snap.sh      # different output / capture time
./snap.sh --tree tree.json    # plus element tree with layout rects and styles
```

`snap.sh` wraps `helilog-desktop --snap --realtime --at N --size 1180x760 --scale 2`.
`--realtime` is what gives the background HTTP fetches wall-clock time, so snapshots
show data instead of the loading state. Any extra Rune tooling flag passes through
(`--theme light`, `--script x.json --strip sheet.png`, `--video out.mp4`, ...).

`rune dev` (guarded hot reload via dx) watches the `rune.toml` patch globs and
rebuilds/relaunches on changes. fn-body edits hot-patch in place in under a
second with no rebuild or restart — the fast iteration loop is:

```sh
rune dev --no-interactive -- --realtime --inspect-socket /tmp/rune-helilog-inspect.sock &
# edit src/view.rs, then capture pixels without restarting:
rune inspect --socket /tmp/rune-helilog-inspect.sock snap out.png   # or the rune-inspect MCP tools
```

dx hot-patches most fn-body edits, but may fall back to rebuild+relaunch for some
edits (~4 s with a warm cache); the inspector socket survives relaunches because
dx re-passes `--args` to the new app process. `--snap-on-patch` (needs
`RUNE_HOT=1` or `--hot`) did not emit per-patch PNGs in testing here, so pixels
come from `snap.sh` or the inspector socket.

Inspect or drive a running app over the inspector socket:

```sh
./target/debug/helilog-desktop --realtime --inspect-socket /tmp/rune-helilog-inspect.sock &
rune inspect --socket /tmp/rune-helilog-inspect.sock snap out.png
rune inspect --socket /tmp/rune-helilog-inspect.sock tree
```

The repo-root `opencode.json` registers `rune inspect mcp` as the `rune-inspect` MCP
server (tools: `rune_snap`, `rune_tree`, `rune_tree_diff`, `rune_input`, `rune_action`,
`rune_wait`, `rune_clock`, `rune_windows`, `rune_a11y_audit`). Keep its socket path in
sync with whatever the running app listens on.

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
