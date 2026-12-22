-- Explicit cover-photo flag per model (`1` = selected hero banner photo).
-- When no photo is flagged (e.g. legacy rows or after deleting the cover),
-- queries fall back to the newest photo (`ORDER BY is_cover DESC, created_at DESC, id DESC`).
ALTER TABLE model_photo ADD COLUMN is_cover BOOLEAN NOT NULL DEFAULT 0;
