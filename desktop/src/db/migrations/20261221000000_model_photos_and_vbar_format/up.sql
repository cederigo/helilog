-- Normalize legacy VBar Cloud import format key to `vbar-cloud`.
UPDATE import SET format = 'vbar-cloud' WHERE format = 'vbar_v2';

-- Model photos stored on disk under `<data_dir>/model_photos/<filename>`.
CREATE TABLE model_photo (
    id INTEGER NOT NULL PRIMARY KEY AUTOINCREMENT,
    model_id BIGINT NOT NULL,
    filename TEXT NOT NULL,
    original_name TEXT NOT NULL,
    created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
    CONSTRAINT model_photo_model_id_fkey FOREIGN KEY (model_id) REFERENCES model (id) ON DELETE CASCADE ON UPDATE CASCADE
);

CREATE INDEX model_photo_model_id_idx ON model_photo (model_id);
