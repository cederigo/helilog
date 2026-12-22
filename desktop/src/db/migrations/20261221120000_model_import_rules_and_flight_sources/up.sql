-- Model import rules: map normalized incoming source model names (`source_key`)
-- either to an existing `model.id` (alias) or to `NULL` (ignore on future imports).
CREATE TABLE model_import_rule (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    source_key TEXT NOT NULL,
    source_name TEXT NOT NULL,
    target_model_id BIGINT,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    updated_at DATETIME NOT NULL,
    CONSTRAINT model_import_rule_target_model_id_fkey
        FOREIGN KEY (target_model_id) REFERENCES model (id)
        ON DELETE CASCADE ON UPDATE CASCADE
);

CREATE UNIQUE INDEX model_import_rule_source_key_key ON model_import_rule (source_key);
CREATE INDEX model_import_rule_target_model_id_idx ON model_import_rule (target_model_id);

-- Seed pending initial aliases for pre-existing models; `db::open` finalizes each
-- `__pending__:<id>` key once with Rust's `normalize_source_key` right after migrating.
INSERT INTO model_import_rule (source_key, source_name, target_model_id, created_at, updated_at)
SELECT '__pending__:' || id, name, id, created_at, updated_at FROM model;

-- Content/ID-based source identity per imported flight (1-to-many so merged and
-- auto-continuation flights retain every contributing source fingerprint).
-- Examples: "edgetx:sha256:<64-hex>" or "vbar:F12345".
CREATE TABLE flight_source (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    flight_id BIGINT NOT NULL,
    fingerprint TEXT NOT NULL,
    CONSTRAINT flight_source_flight_id_fkey
        FOREIGN KEY (flight_id) REFERENCES flight (id)
        ON DELETE CASCADE ON UPDATE CASCADE
);

CREATE UNIQUE INDEX flight_source_fingerprint_key ON flight_source (fingerprint);
CREATE INDEX flight_source_flight_id_idx ON flight_source (flight_id);
