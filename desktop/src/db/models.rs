//! Models domain: the `Model` table, canonical model-name normalization, model
//! listing/lookup, and renaming with normalized-name collision checks — ported
//! from `apps/backend/src/model/{model.name.ts,model.prisma.ts,model.service.ts}`.

use chrono::{NaiveDateTime, Utc};
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::schema::model;
use super::DbError;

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

/// Rename model `id` to `new_name`, enforcing the backend's normalized-name
/// uniqueness rule (`ModelService.update`):
/// - trims whitespace and rejects empty names or names with no ASCII letters/digits;
/// - allows changing spelling/casing/spacing of the *same* model (e.g. `"logo700"`
///   → `"Logo 700"` keeps the same normalized key `"logo700"`);
/// - rejects renaming to a name whose normalized key collides with a *different*
///   existing model.
pub fn rename(conn: &mut SqliteConnection, id: i64, new_name: &str) -> Result<Model, DbError> {
    let trimmed = new_name.trim();
    if trimmed.is_empty() {
        return Err(DbError("Model name cannot be empty".to_owned()));
    }
    let key = normalize_model_name(trimmed);
    if key.is_empty() {
        return Err(DbError(
            "Model name must contain at least one letter or number (a-z, 0-9)".to_owned(),
        ));
    }

    conn.immediate_transaction::<Model, DbError, _>(|tx| {
        let Some(current) = find_by_id(tx, id)? else {
            return Err(DbError(format!("Model {id} not found")));
        };

        let existing: Vec<(i64, String)> = model::table
            .select((model::id, model::name))
            .load::<(i64, String)>(tx)?;

        if let Some((_, conflict_name)) = existing
            .into_iter()
            .find(|(other_id, other_name)| *other_id != id && normalize_model_name(other_name) == key)
        {
            return Err(DbError(format!(
                "Model \"{conflict_name}\" already exists (matches normalized name \"{key}\")"
            )));
        }

        if current.name == trimmed {
            return Ok(current);
        }

        let now = Utc::now().naive_utc();
        diesel::update(model::table.filter(model::id.eq(id)))
            .set((model::name.eq(trimmed), model::updated_at.eq(now)))
            .execute(tx)?;

        find_by_id(tx, id)?
            .ok_or_else(|| DbError(format!("Model {id} not found after rename")))
    })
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
    fn rename_allows_same_normalized_spelling_and_blocks_other_model_collision() {
        let db = TempDb::new("models-rename");
        let conn = &mut db.connect();
        insert_model(conn, 1, "logo700");
        insert_model(conn, 2, "Oxy 3");

        // Changing formatting of the same model ("logo700" -> "Logo 700") succeeds.
        let updated = rename(conn, 1, "  Logo 700  ").expect("reformat rename");
        assert_eq!(updated.name, "Logo 700");

        // Changing to a distinct normalized name also succeeds.
        let updated = rename(conn, 1, "Logo 700 Xxtreme").expect("distinct rename");
        assert_eq!(updated.name, "Logo 700 Xxtreme");

        // Colliding with another model's normalized name ("oxy3") is rejected.
        let err = rename(conn, 1, "oxy-3").expect_err("normalized collision");
        assert!(err.0.contains("Oxy 3"));
        assert!(err.0.contains("oxy3"));

        // Empty or punctuation-only names are rejected.
        assert!(rename(conn, 1, "   ").is_err());
        assert!(rename(conn, 1, "---").is_err());
        assert!(rename(conn, 999, "Ghost").is_err());
    }
}
