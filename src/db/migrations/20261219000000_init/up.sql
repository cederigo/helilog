-- Complete HeliLog schema, in snake_case so `diesel print-schema` emits Rust
-- identifiers directly — no `#[sql_name]` transforms anywhere (see `src/bin/xtask.rs`).
--
-- Typing strategy (matches diesel_cli's SQLite inference):
-- - non-primary-key integers are `BIGINT` → print-schema emits `BigInt` (i64);
-- - primary keys are `INTEGER PRIMARY KEY AUTOINCREMENT` → detected as `BigInt`
--   via print-schema's `--sqlite-integer-primary-key-is-bigint` flag (SQLite >= 3.37);
-- - floats are `DOUBLE` → print-schema emits `Double` (f64).
--
-- Deliberately omitted vs. the Prisma-managed backend schema: `_prisma_migrations`
-- (Diesel tracks its own versions in `_diesel_schema_migrations`) and
-- `sqlite_sequence` (AUTOINCREMENT recreates it).

CREATE TABLE import (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    format TEXT NOT NULL,
    description TEXT,
    raw_data_path TEXT NOT NULL,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME NOT NULL,
    status TEXT NOT NULL DEFAULT 'running',
    phase TEXT,
    message TEXT,
    processed BIGINT,
    total BIGINT,
    error_message TEXT,
    warnings TEXT,
    finished_at DATETIME
);

CREATE TABLE model (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    maintenance_interval DOUBLE,
    last_maintenance DATETIME,
    import_id BIGINT,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME NOT NULL,
    CONSTRAINT model_import_id_fkey FOREIGN KEY (import_id) REFERENCES import (id) ON DELETE CASCADE ON UPDATE CASCADE
);

CREATE TABLE battery (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    name TEXT NOT NULL,
    capacity BIGINT NOT NULL,
    cells BIGINT NOT NULL,
    import_id BIGINT,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME NOT NULL,
    CONSTRAINT battery_import_id_fkey FOREIGN KEY (import_id) REFERENCES import (id) ON DELETE CASCADE ON UPDATE CASCADE
);

CREATE TABLE flight (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    model_id BIGINT NOT NULL,
    date DATETIME NOT NULL,
    duration BIGINT NOT NULL,
    min_voltage DOUBLE,
    max_current DOUBLE,
    max_power DOUBLE,
    charge_used DOUBLE,
    max_rpm BIGINT,
    import_id BIGINT,
    battery_id BIGINT,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME NOT NULL,
    CONSTRAINT flight_model_id_fkey FOREIGN KEY (model_id) REFERENCES model (id) ON DELETE CASCADE ON UPDATE CASCADE,
    CONSTRAINT flight_import_id_fkey FOREIGN KEY (import_id) REFERENCES import (id) ON DELETE CASCADE ON UPDATE CASCADE,
    CONSTRAINT flight_battery_id_fkey FOREIGN KEY (battery_id) REFERENCES battery (id) ON DELETE SET NULL ON UPDATE CASCADE
);

CREATE TABLE flight_telemetry_point (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    flight_id BIGINT NOT NULL,
    timestamp DATETIME NOT NULL,
    current DOUBLE NOT NULL,
    voltage DOUBLE NOT NULL,
    charge_used DOUBLE NOT NULL,
    headspeed BIGINT NOT NULL,
    pwm BIGINT NOT NULL,
    temp DOUBLE NOT NULL,
    CONSTRAINT flight_telemetry_point_flight_id_fkey FOREIGN KEY (flight_id) REFERENCES flight (id) ON DELETE CASCADE ON UPDATE CASCADE
);

CREATE TABLE maintenance_record (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    model_id BIGINT NOT NULL,
    date DATETIME NOT NULL,
    description TEXT NOT NULL,
    hours_at_maintenance DOUBLE NOT NULL,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME NOT NULL,
    CONSTRAINT maintenance_record_model_id_fkey FOREIGN KEY (model_id) REFERENCES model (id) ON DELETE CASCADE ON UPDATE CASCADE
);

CREATE UNIQUE INDEX model_name_key ON model (name);
CREATE INDEX model_name_idx ON model (name);
CREATE UNIQUE INDEX battery_name_key ON battery (name);
CREATE INDEX flight_telemetry_point_flight_id_idx ON flight_telemetry_point (flight_id);
CREATE INDEX maintenance_record_model_id_idx ON maintenance_record (model_id);
CREATE INDEX maintenance_record_date_idx ON maintenance_record (date);
CREATE INDEX flight_model_id_idx ON flight (model_id);
CREATE INDEX flight_date_idx ON flight (date);
CREATE INDEX flight_battery_id_idx ON flight (battery_id);
