//! Models domain: the `Model` table, canonical model-name normalization, model
//! listing/lookup, and renaming with normalized-name collision checks — ported
//! from `apps/backend/src/model/{model.name.ts,model.prisma.ts,model.service.ts}`.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use chrono::{NaiveDateTime, Utc};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::{flight, model, model_import_rule, model_photo};
use super::DbError;

/// Maximum photo file size accepted when uploading a model photo (25 MiB).
const MAX_PHOTO_BYTES: u64 = 25 * 1024 * 1024;

/// Supported image file extensions for model photos (matching Rune's `ImageCache` decoders).
pub const PHOTO_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp"];

static PHOTO_FILENAME_SEQ: AtomicU64 = AtomicU64::new(0);

/// Canonical key for comparing model names — mirrors the backend's
/// `normalizeModelName` (`apps/backend/src/model/model.name.ts`): lowercased,
/// everything that is not `a-z0-9` stripped. Names that differ only by case,
/// whitespace, or punctuation collapse to the same key (e.g. `"Logo 700"`,
/// `"Logo-700"`, and `"logo700"` all normalize to `"logo700"`).
pub fn normalize_model_name(name: &str) -> String {
    name.to_lowercase()
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

/// A flight's model reference (id + name), mirroring the backend's `ModelRef`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelRef {
    pub id: i64,
    pub name: String,
}

/// A full model record, mirroring the backend's `Model`.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: i64,
    pub name: String,
    /// Maintenance interval in flight hours; `None` = never set.
    pub maintenance_interval: Option<f64>,
    /// Timestamp of the last maintenance; `None` = never maintained.
    pub last_maintenance: Option<NaiveDateTime>,
    pub import_id: Option<i64>,
}

/// One uploaded photo attached to a model (`model_photo` table).
/// The actual image file lives at `<data_dir>/model_photos/<filename>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelPhoto {
    pub id: i64,
    pub model_id: i64,
    pub filename: String,
    pub original_name: String,
    pub created_at: NaiveDateTime,
    pub is_cover: bool,
}

/// How to handle existing flights (and import aliases) when deleting a model.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeleteModelFlightsAction {
    /// Delete the model and cascade-delete all of its flights (and telemetry).
    /// When `ignore_aliases` is true, converts the model's import aliases into
    /// ignore rules (`target_model_id = NULL`) so future imports skip them.
    DeleteFlights { ignore_aliases: bool },
    /// Reassign all of the model's flights to `target_model_id` before deleting the model.
    /// When `transfer_aliases` is true, also moves the model's import aliases to
    /// `target_model_id`.
    TransferTo {
        target_model_id: i64,
        transfer_aliases: bool,
    },
}

/// Number of models — the connection smoke test (formerly `GET /api/models`).
#[allow(dead_code)] // Retained as a simple DB smoke helper.
pub fn count(conn: &mut SqliteConnection) -> Result<i64, DbError> {
    Ok(model::table.count().get_result::<i64>(conn)?)
}

/// All models ordered alphabetically by name (formerly `GET /api/models`), used
/// for the Flights filter picker.
pub fn find_all(conn: &mut SqliteConnection) -> Result<Vec<ModelRef>, DbError> {
    let rows = model::table
        .order_by(model::name.asc())
        .select((model::id, model::name))
        .load::<(i64, String)>(conn)?;
    Ok(rows
        .into_iter()
        .map(|(id, name)| ModelRef { id, name })
        .collect())
}

/// Load a single model by id (formerly `GET /api/models/:id`). Returns `Ok(None)`
/// when no model with `id` exists.
pub fn find_by_id(conn: &mut SqliteConnection, id: i64) -> Result<Option<Model>, DbError> {
    let row = model::table
        .filter(model::id.eq(id))
        .select((
            model::id,
            model::name,
            model::maintenance_interval,
            model::last_maintenance,
            model::import_id,
        ))
        .first::<(i64, String, Option<f64>, Option<NaiveDateTime>, Option<i64>)>(conn)
        .optional()?;

    Ok(row.map(
        |(id, name, maintenance_interval, last_maintenance, import_id)| Model {
            id,
            name,
            maintenance_interval,
            last_maintenance,
            import_id,
        },
    ))
}

/// Rename model `id` to `new_name`.
///
/// `model.name` is purely a UI display name (import matching uses
/// `model_import_rule` aliases), so renaming never affects future imports:
/// - trims whitespace and rejects empty names;
/// - enforces exact trimmed uniqueness across models (matching `model_name_key`).
pub fn rename(conn: &mut SqliteConnection, id: i64, new_name: &str) -> Result<Model, DbError> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(DbError("Model name cannot be empty".to_owned()));
    }

    conn.immediate_transaction::<Model, DbError, _>(|tx| {
        let Some(current) = find_by_id(tx, id)? else {
            return Err(DbError(format!("Model {id} not found")));
        };

        if current.name == trimmed {
            return Ok(current);
        }

        let conflict = model::table
            .filter(model::id.ne(id).and(model::name.eq(trimmed)))
            .select(model::name)
            .first::<String>(tx)
            .optional()?;
        if let Some(conflict_name) = conflict {
            return Err(DbError(format!("Model \"{conflict_name}\" already exists")));
        }

        let now = Utc::now().naive_utc();
        diesel::update(model::table.filter(model::id.eq(id)))
            .set((model::name.eq(trimmed), model::updated_at.eq(now)))
            .execute(tx)?;

        find_by_id(tx, id)?
            .ok_or_else(|| DbError(format!("Model {id} not found after rename")))
    })
}

/// Delete model `id`, either deleting its flights or transferring them to another model first,
/// and optionally transferring or ignoring its import aliases.
///
/// Returns the `filename`s of any `model_photo` rows removed with the model so the
/// caller can clean up the corresponding files under `<data_dir>/model_photos/`.
pub fn delete(
    conn: &mut SqliteConnection,
    id: i64,
    action: DeleteModelFlightsAction,
) -> Result<Vec<String>, DbError> {
    conn.immediate_transaction::<Vec<String>, DbError, _>(|tx| {
        if find_by_id(tx, id)?.is_none() {
            return Err(DbError(format!("Model {id} not found")));
        }

        let photo_files: Vec<String> = model_photo::table
            .filter(model_photo::model_id.eq(id))
            .select(model_photo::filename)
            .load::<String>(tx)?;

        let now = Utc::now().naive_utc();
        match action {
            DeleteModelFlightsAction::TransferTo {
                target_model_id,
                transfer_aliases,
            } => {
                if target_model_id == id {
                    return Err(DbError(
                        "Cannot transfer flights to the model being deleted".to_owned(),
                    ));
                }
                if find_by_id(tx, target_model_id)?.is_none() {
                    return Err(DbError(format!("Target model {target_model_id} not found")));
                }
                diesel::update(flight::table.filter(flight::model_id.eq(id)))
                    .set((flight::model_id.eq(target_model_id), flight::updated_at.eq(now)))
                    .execute(tx)?;
                if transfer_aliases {
                    diesel::update(
                        model_import_rule::table
                            .filter(model_import_rule::target_model_id.eq(Some(id))),
                    )
                    .set((
                        model_import_rule::target_model_id.eq(Some(target_model_id)),
                        model_import_rule::updated_at.eq(now),
                    ))
                    .execute(tx)?;
                }
            }
            DeleteModelFlightsAction::DeleteFlights { ignore_aliases } => {
                if ignore_aliases {
                    diesel::update(
                        model_import_rule::table
                            .filter(model_import_rule::target_model_id.eq(Some(id))),
                    )
                    .set((
                        model_import_rule::target_model_id.eq(None::<i64>),
                        model_import_rule::updated_at.eq(now),
                    ))
                    .execute(tx)?;
                }
            }
        }

        // `PRAGMA foreign_keys = ON` cascades remaining flights (+ telemetry),
        // maintenance records, `model_photo` rows, and any aliases still pointing at `id`.
        diesel::delete(model::table.filter(model::id.eq(id))).execute(tx)?;
        Ok(photo_files)
    })
}

/// All photos attached to `model_id`, cover photo first, then newest first.
pub fn find_photos(conn: &mut SqliteConnection, model_id: i64) -> Result<Vec<ModelPhoto>, DbError> {
    let rows = model_photo::table
        .filter(model_photo::model_id.eq(model_id))
        .order_by((
            model_photo::is_cover.desc(),
            model_photo::created_at.desc(),
            model_photo::id.desc(),
        ))
        .select((
            model_photo::id,
            model_photo::model_id,
            model_photo::filename,
            model_photo::original_name,
            model_photo::created_at,
            model_photo::is_cover,
        ))
        .load::<(i64, i64, String, String, NaiveDateTime, bool)>(conn)?;

    Ok(rows
        .into_iter()
        .map(|(id, model_id, filename, original_name, created_at, is_cover)| ModelPhoto {
            id,
            model_id,
            filename,
            original_name,
            created_at,
            is_cover,
        })
        .collect())
}

/// The active cover photo for `model_id` (explicitly marked `is_cover`, or newest photo).
pub fn find_cover_photo(
    conn: &mut SqliteConnection,
    model_id: i64,
) -> Result<Option<ModelPhoto>, DbError> {
    let row = model_photo::table
        .filter(model_photo::model_id.eq(model_id))
        .order_by((
            model_photo::is_cover.desc(),
            model_photo::created_at.desc(),
            model_photo::id.desc(),
        ))
        .select((
            model_photo::id,
            model_photo::model_id,
            model_photo::filename,
            model_photo::original_name,
            model_photo::created_at,
            model_photo::is_cover,
        ))
        .first::<(i64, i64, String, String, NaiveDateTime, bool)>(conn)
        .optional()?;

    Ok(row.map(|(id, model_id, filename, original_name, created_at, is_cover)| ModelPhoto {
        id,
        model_id,
        filename,
        original_name,
        created_at,
        is_cover,
    }))
}

/// Mark `photo_id` as the explicit cover photo for `model_id` (clearing any previous cover).
pub fn set_cover_photo(
    conn: &mut SqliteConnection,
    model_id: i64,
    photo_id: i64,
) -> Result<(), DbError> {
    conn.immediate_transaction::<(), DbError, _>(|tx| {
        let owner = model_photo::table
            .filter(model_photo::id.eq(photo_id))
            .select(model_photo::model_id)
            .first::<i64>(tx)
            .optional()?;
        if owner != Some(model_id) {
            return Err(DbError(format!(
                "Photo {photo_id} does not belong to model {model_id}"
            )));
        }
        diesel::update(model_photo::table.filter(model_photo::model_id.eq(model_id)))
            .set(model_photo::is_cover.eq(false))
            .execute(tx)?;
        diesel::update(model_photo::table.filter(model_photo::id.eq(photo_id)))
            .set(model_photo::is_cover.eq(true))
            .execute(tx)?;
        Ok(())
    })
}

/// True when `path` has a supported model photo extension (case-insensitive).
pub fn is_supported_photo_path(path: &Path) -> bool {
    path.extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| PHOTO_EXTENSIONS.iter().any(|allowed| ext.eq_ignore_ascii_case(allowed)))
}

/// Copy one or more image files into `photos_dir` and insert matching `model_photo` rows.
/// Returns the newly inserted [`ModelPhoto`] records.
pub fn upload_photos(
    conn: &mut SqliteConnection,
    photos_dir: &Path,
    model_id: i64,
    source_paths: &[PathBuf],
) -> Result<Vec<ModelPhoto>, DbError> {
    if source_paths.is_empty() {
        return Err(DbError("No photo files selected".to_owned()));
    }
    if find_by_id(conn, model_id)?.is_none() {
        return Err(DbError(format!("Model {model_id} not found")));
    }

    fs::create_dir_all(photos_dir).map_err(|err| {
        DbError(format!(
            "Cannot create model photos directory {}: {err}",
            photos_dir.display()
        ))
    })?;

    let mut staged: Vec<(String, String, PathBuf)> = Vec::new();
    let mut skipped_unsupported = 0usize;

    for src in source_paths {
        if !is_supported_photo_path(src) {
            skipped_unsupported += 1;
            continue;
        }
        let meta = fs::metadata(src).map_err(|err| {
            DbError(format!("Cannot read photo {}: {err}", src.display()))
        })?;
        if meta.len() == 0 {
            return Err(DbError(format!("Photo file is empty: {}", src.display())));
        }
        if meta.len() > MAX_PHOTO_BYTES {
            return Err(DbError(format!(
                "Photo {} exceeds the 25 MB size limit",
                src.display()
            )));
        }

        let ext = src
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("png")
            .to_ascii_lowercase();
        let original_name = src
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| format!("photo.{ext}"));
        let seq = PHOTO_FILENAME_SEQ.fetch_add(1, Ordering::Relaxed);
        let ts_ms = Utc::now().timestamp_millis();
        let filename = format!("{model_id}_{ts_ms}_{}_{seq}.{ext}", std::process::id());
        let dest = photos_dir.join(&filename);
        fs::copy(src, &dest).map_err(|err| {
            for (_, _, prev) in &staged {
                let _ = fs::remove_file(prev);
            }
            DbError(format!("Cannot save photo {original_name}: {err}"))
        })?;
        staged.push((filename, original_name, dest));
    }

    if staged.is_empty() {
        let msg = if skipped_unsupported > 0 {
            "No supported image files selected (PNG, JPG, WebP, GIF, BMP)".to_owned()
        } else {
            "No photo files selected".to_owned()
        };
        return Err(DbError(msg));
    }

    let now = Utc::now().naive_utc();
    let db_result = conn.immediate_transaction::<Vec<ModelPhoto>, DbError, _>(|tx| {
        let mut inserted = Vec::with_capacity(staged.len());
        for (filename, original_name, _) in &staged {
            let id = diesel::insert_into(model_photo::table)
                .values((
                    model_photo::model_id.eq(model_id),
                    model_photo::filename.eq(filename),
                    model_photo::original_name.eq(original_name),
                    model_photo::created_at.eq(now),
                ))
                .returning(model_photo::id)
                .get_result::<i64>(tx)?;
            inserted.push(ModelPhoto {
                id,
                model_id,
                filename: filename.clone(),
                original_name: original_name.clone(),
                created_at: now,
                is_cover: false,
            });
        }
        Ok(inserted)
    });

    if db_result.is_err() {
        for (_, _, dest) in &staged {
            let _ = fs::remove_file(dest);
        }
    }
    db_result
}

/// Delete one photo row and best-effort remove its file from `photos_dir`.
pub fn delete_photo(
    conn: &mut SqliteConnection,
    photos_dir: &Path,
    photo_id: i64,
) -> Result<(), DbError> {
    let filename = conn.immediate_transaction::<Option<String>, DbError, _>(|tx| {
        let found = model_photo::table
            .filter(model_photo::id.eq(photo_id))
            .select(model_photo::filename)
            .first::<String>(tx)
            .optional()?;
        if found.is_some() {
            diesel::delete(model_photo::table.filter(model_photo::id.eq(photo_id))).execute(tx)?;
        }
        Ok(found)
    })?;
    if let Some(filename) = filename {
        remove_photo_file(photos_dir, &filename);
    }
    Ok(())
}

/// Best-effort remove a single stored photo file from `photos_dir`.
pub fn remove_photo_file(photos_dir: &Path, filename: &str) {
    if filename.is_empty() {
        return;
    }
    let path = photos_dir.join(filename);
    match fs::remove_file(&path) {
        Ok(()) => {}
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
        Err(err) => eprintln!("HeliLog: cannot remove model photo {}: {err}", path.display()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::{TempDb, insert_model};

    #[test]
    fn normalize_collapses_case_spaces_and_punctuation() {
        assert_eq!(normalize_model_name("Logo 700"), "logo700");
        assert_eq!(normalize_model_name("logo700"), "logo700");
        assert_eq!(normalize_model_name("Logo-700"), "logo700");
        assert_eq!(normalize_model_name("  LOGO__700!  "), "logo700");
        assert_eq!(normalize_model_name("---"), "");
    }

    #[test]
    fn find_all_sorts_alphabetically_and_find_by_id_loads_record() {
        let db = TempDb::new("models-list");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Oxy 3");
        insert_model(conn, 2, "Logo 700");
        insert_model(conn, 3, "Goblin Raw");

        let all = find_all(conn).expect("find_all");
        assert_eq!(
            all,
            vec![
                ModelRef { id: 3, name: "Goblin Raw".into() },
                ModelRef { id: 2, name: "Logo 700".into() },
                ModelRef { id: 1, name: "Oxy 3".into() },
            ]
        );

        let found = find_by_id(conn, 2).expect("find_by_id").expect("exists");
        assert_eq!(found.id, 2);
        assert_eq!(found.name, "Logo 700");
        assert_eq!(found.maintenance_interval, None);
        assert_eq!(found.last_maintenance, None);
        assert!(find_by_id(conn, 999).expect("missing").is_none());
    }

    #[test]
    fn rename_allows_arbitrary_unique_display_names_without_touching_aliases() {
        use crate::db::import_rules;

        let db = TempDb::new("models-rename");
        let conn = &mut db.connect();
        insert_model(conn, 1, "logo700");
        insert_model(conn, 2, "Oxy 3");

        // Changing formatting or picking any custom display name succeeds.
        let updated = rename(conn, 1, "  Mikado Logo 700 (Yellow)  ").expect("custom display rename");
        assert_eq!(updated.name, "Mikado Logo 700 (Yellow)");

        // Even names with different punctuation or symbols that share a normalized key
        // with another model are allowed because display names are decoupled from imports.
        let updated = rename(conn, 1, "oxy-3").expect("same normalized key allowed for display");
        assert_eq!(updated.name, "oxy-3");
        let updated = rename(conn, 1, "---").expect("symbol-only display name allowed");
        assert_eq!(updated.name, "---");

        // Original import alias for model 1 stays intact and untouched.
        let aliases = import_rules::list_for_model(conn, 1).expect("aliases");
        assert_eq!(aliases.len(), 1);
        assert_eq!(aliases[0].source_key, "logo700");

        // Exact trimmed display-name collision with another model is still rejected.
        let err = rename(conn, 1, "Oxy 3").expect_err("exact display collision");
        assert!(err.0.contains("Oxy 3"));

        // Empty names and unknown ids are rejected.
        assert!(rename(conn, 1, "   ").is_err());
        assert!(rename(conn, 999, "Ghost").is_err());
    }

    #[test]
    fn delete_model_can_transfer_or_ignore_aliases_and_reports_photos() {
        use crate::db::flights as db_flights;
        use crate::db::import_rules;
        use crate::db::testutil::insert_flight;
        use chrono::{NaiveDate, NaiveTime};

        let db = TempDb::new("models-delete");
        let conn = &mut db.connect();
        let photos_dir = db.path().parent().unwrap().join("model_photos");

        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Logo 550SX");
        insert_model(conn, 3, "Oxy 3");
        insert_model(conn, 4, "Bench Test");

        let d = NaiveDate::from_ymd_opt(2026, 8, 1)
            .unwrap()
            .and_time(NaiveTime::MIN);
        insert_flight(conn, 1, 10, d, 300, None, None);
        insert_flight(conn, 1, 11, d, 310, None, None);
        insert_flight(conn, 3, 20, d, 200, None, None);

        // Attach a photo to model 1.
        let src_photo = db.path().parent().unwrap().join("heli.png");
        fs::write(&src_photo, b"fake-png-bytes").expect("write temp photo");
        let uploaded = upload_photos(conn, &photos_dir, 1, &[src_photo]).expect("upload photo");
        assert_eq!(uploaded.len(), 1);
        assert!(photos_dir.join(&uploaded[0].filename).exists());

        // Self-transfer and unknown target are rejected.
        assert!(
            delete(
                conn,
                1,
                DeleteModelFlightsAction::TransferTo {
                    target_model_id: 1,
                    transfer_aliases: true,
                },
            )
            .is_err()
        );
        assert!(
            delete(
                conn,
                1,
                DeleteModelFlightsAction::TransferTo {
                    target_model_id: 999,
                    transfer_aliases: true,
                },
            )
            .is_err()
        );

        // Transfer flights + aliases from model 1 -> model 2, then delete model 1.
        let removed_photos = delete(
            conn,
            1,
            DeleteModelFlightsAction::TransferTo {
                target_model_id: 2,
                transfer_aliases: true,
            },
        )
        .expect("delete with transfer");
        assert_eq!(removed_photos, vec![uploaded[0].filename.clone()]);
        assert!(find_by_id(conn, 1).expect("find deleted").is_none());
        let transferred = db_flights::find_by_model(conn, 2).expect("model 2 flights");
        assert_eq!(transferred.len(), 2);
        assert!(find_photos(conn, 1).expect("photos gone").is_empty());
        let m2_aliases: Vec<String> = import_rules::list_for_model(conn, 2)
            .expect("model 2 aliases")
            .into_iter()
            .map(|r| r.source_key)
            .collect();
        assert_eq!(m2_aliases, vec!["logo550sx", "logo700"]);

        // Delete model 3 with ignore_aliases = true -> converts its alias into an ignore rule.
        let removed_photos_3 = delete(
            conn,
            3,
            DeleteModelFlightsAction::DeleteFlights { ignore_aliases: true },
        )
        .expect("delete with ignore");
        assert!(removed_photos_3.is_empty());
        assert!(find_by_id(conn, 3).expect("find model 3").is_none());
        assert!(db_flights::find_by_model(conn, 3).expect("model 3 flights").is_empty());
        let all_rules = import_rules::list_all(conn).expect("all rules");
        assert!(
            all_rules
                .iter()
                .any(|r| r.source_key == "oxy3" && r.target_model_id.is_none()),
            "oxy3 alias converted to ignore rule"
        );

        // Delete model 4 with ignore_aliases = false -> cascades alias away completely.
        delete(
            conn,
            4,
            DeleteModelFlightsAction::DeleteFlights { ignore_aliases: false },
        )
        .expect("delete without ignore");
        let all_rules = import_rules::list_all(conn).expect("all rules after 4");
        assert!(
            !all_rules.iter().any(|r| r.source_key == "benchtest"),
            "benchtest alias removed when ignore_aliases = false"
        );
    }

    #[test]
    fn upload_and_delete_photos_roundtrip() {
        let db = TempDb::new("models-photos");
        let conn = &mut db.connect();
        let dir = db.path().parent().unwrap();
        let photos_dir = dir.join("model_photos");
        insert_model(conn, 1, "Logo 700");

        let p1 = dir.join("canopy.jpg");
        let p2 = dir.join("bench.PNG");
        let bad = dir.join("notes.txt");
        fs::write(&p1, b"jpg-bytes").expect("write p1");
        fs::write(&p2, b"png-bytes").expect("write p2");
        fs::write(&bad, b"text").expect("write bad");

        // Unsupported-only selection errors.
        assert!(upload_photos(conn, &photos_dir, 1, std::slice::from_ref(&bad)).is_err());

        // Mixed selection uploads valid images and skips unsupported files.
        let added = upload_photos(conn, &photos_dir, 1, &[p1, bad, p2]).expect("upload");
        assert_eq!(added.len(), 2);
        assert_eq!(find_photos(conn, 1).expect("list photos").len(), 2);
        for photo in &added {
            assert!(photos_dir.join(&photo.filename).exists());
        }

        // Delete one photo removes DB row and file.
        delete_photo(conn, &photos_dir, added[0].id).expect("delete photo");
        assert!(!photos_dir.join(&added[0].filename).exists());
        assert_eq!(find_photos(conn, 1).expect("remaining photos").len(), 1);
    }

    #[test]
    fn set_cover_photo_orders_cover_first_and_falls_back_on_delete() {
        let db = TempDb::new("models-cover-photo");
        let conn = &mut db.connect();
        let dir = db.path().parent().unwrap();
        let photos_dir = dir.join("model_photos");
        insert_model(conn, 1, "Logo 700");
        insert_model(conn, 2, "Oxy 3");

        let p1 = dir.join("first.jpg");
        let p2 = dir.join("second.png");
        fs::write(&p1, b"jpg-bytes").expect("write p1");
        fs::write(&p2, b"png-bytes").expect("write p2");

        let added = upload_photos(conn, &photos_dir, 1, &[p1, p2]).expect("upload");
        let first_id = added[0].id;
        let second_id = added[1].id;

        // Default cover is newest (highest id when same timestamp).
        assert_eq!(
            find_cover_photo(conn, 1).expect("default cover").map(|p| p.id),
            Some(second_id)
        );

        // Explicitly set first photo as cover.
        set_cover_photo(conn, 1, first_id).expect("set cover");
        let ordered = find_photos(conn, 1).expect("ordered");
        assert_eq!(ordered[0].id, first_id);
        assert!(ordered[0].is_cover);
        assert!(!ordered[1].is_cover);
        assert_eq!(
            find_cover_photo(conn, 1).expect("explicit cover").map(|p| p.id),
            Some(first_id)
        );

        // Wrong model id is rejected.
        assert!(set_cover_photo(conn, 2, first_id).is_err());

        // Deleting the cover falls back to the remaining photo.
        delete_photo(conn, &photos_dir, first_id).expect("delete cover");
        assert_eq!(
            find_cover_photo(conn, 1).expect("fallback cover").map(|p| p.id),
            Some(second_id)
        );
    }
}
