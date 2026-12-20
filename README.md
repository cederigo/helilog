# HeliLog - RC Helicopter Flight Logger

HeliLog is a desktop application for logging and tracking RC helicopter flights, batteries, and
telemetry.

## Primary App: `desktop/`

The primary app lives in [`desktop/`](./desktop/) — a GPU-rendered Rust UI built with
[Rune](https://github.com/anomalyco/rune) that owns its own local SQLite database (Diesel +
bundled `libsqlite3`) and local raw import files. There is no HTTP server required.

### Current Desktop Features

- **Dashboard**: Total flights, total hours, average duration, flights this month, top models,
  most-used batteries, and recent flights.
- **Import Flow**:
  - EdgeTX CSV log import (drag-and-drop or native file/folder picker, continuation merging).
  - VBar Cloud (`vstabi.info`) import (credentials used in memory only, never persisted).
  - Manual single-flight entry.
  - Live event-driven import progress, cooperative **Stop**, **Start again** / **Re-import**, and
    two-step **Delete** inside the history table.

### Quick Start (Desktop)

From `desktop/`:

```sh
cargo check --all-targets
cargo test
rune dev
```

For isolated dev runs without touching your real data directory (`~/.config/HeliLog/` or
`%APPDATA%\HeliLog\`), use `HELILOG_DATA_DIR` and `xtask seed`:

```sh
DATA_DIR="$(mktemp -d -t helilog-dev.XXXXXX)"
cargo run --bin xtask -- seed "$DATA_DIR"
HELILOG_DATA_DIR="$DATA_DIR" rune dev
```

See [`desktop/README.md`](./desktop/README.md) for the full runbook (DB isolation, `xtask`,
headless visual inspection loop, packaging, and Rune pin updates).

## Frozen Reference Code (`apps/`, `packages/shared/`)

The original full-stack web app remains in the repo **as frozen reference code** while the
remaining screens (`Flights`, `Models`, `Batteries`, `Settings`, detail views, telemetry charts,
maintenance tracking) are ported to `desktop/`:

```text
desktop/           # Primary app (Rune + Diesel SQLite)
apps/backend/      # Frozen reference (Hono + Prisma + SQLite)
apps/frontend/     # Frozen reference (React + Vite + TypeScript)
packages/shared/   # Frozen reference (shared TS types and Zod schemas)
openspec/          # Spec-driven change proposals and archives
```

To inspect the reference web UI for visual comparison:

```sh
pnpm install
pnpm dev   # runs apps/backend (:3000) and apps/frontend (:5173)
```

## Contributing & Agent Guidance

See [`AGENTS.md`](./AGENTS.md) for repository conventions, verification gates, and data isolation
requirements.

## License

MIT
