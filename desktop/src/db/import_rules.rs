//! Model import rules (`model_import_rule` table): maps normalized incoming
//! source model names (`source_key`) either to a target [`crate::db::models::Model`]
//! (`target_model_id = Some(id)`, an alias) or to `None` (ignore on future imports).
//!
//! Because imports resolve exclusively through this table, `model.name` is purely
//! a UI display name and can be renamed freely without affecting future imports.

use std::collections::HashSet;

use chrono::Utc;
use diesel::prelude::*;
use diesel::sqlite::SqliteConnection;

use super::models::{find_by_id as find_model_by_id, normalize_model_name};
use super::schema::{model, model_import_rule};
use super::DbError;

/// Sentinel prefix written by the backfill migration and finalized once in
/// [`finalize_pending_migration_rules`].
const PENDING_KEY_PREFIX: &str = "__pending__:";

/// Normalize an incoming import source model name into its lookup key.
///
/// Uses [`normalize_model_name`] (lowercased ASCII `a-z0-9`) so `"Logo700"`,
/// `"Logo 700"`, and `"logo-700"` across EdgeTX and VBar Cloud match the same
/// alias automatically. Falls back to `trimmed.to_lowercase()` when the source
/// name has no ASCII letters/digits (e.g. non-ASCII model names).
pub fn normalize_source_key(name: &str) -> String {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let normalized = normalize_model_name(trimmed);
    if normalized.is_empty() {
        trimmed.to_lowercase()
    } else {
        normalized
    }
}

/// One model import rule: either an alias pointing to a model (`target_model_id = Some`),
/// or an ignore rule (`target_model_id = None`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelImportRule {
    pub id: i64,
    pub source_key: String,
    pub source_name: String,
    pub target_model_id: Option<i64>,
    pub target_model_name: Option<String>,
}

/// Finalize any `__pending__:<id>` rules seeded by the migration using Rust's
/// [`normalize_source_key`]. Runs once right after migrations in [`crate::db::open`];
/// immediately returns `Ok(())` when no pending rows exist.
pub fn finalize_pending_migration_rules(conn: &mut SqliteConnection) -> Result<(), DbError> {
    let pending: Vec<(i64, String)> = model_import_rule::table
        .filter(model_import_rule::source_key.like(format!("{PENDING_KEY_PREFIX}%")))
        .order_by(model_import_rule::id.asc())
        .select((model_import_rule::id, model_import_rule::source_name))
        .load::<(i64, String)>(conn)?;
    if pending.is_empty() {
        return Ok(());
    }

    conn.immediate_transaction::<(), DbError, _>(|tx| {
        let existing_keys: Vec<String> = model_import_rule::table
            .filter(model_import_rule::source_key.not_like(format!("{PENDING_KEY_PREFIX}%")))
            .select(model_import_rule::source_key)
            .load::<String>(tx)?;
        let mut seen: HashSet<String> = existing_keys.into_iter().collect();

        for (id, source_name) in pending {
            let key = normalize_source_key(&source_name);
            if !key.is_empty() && seen.insert(key.clone()) {
                diesel::update(model_import_rule::table.filter(model_import_rule::id.eq(id)))
                    .set(model_import_rule::source_key.eq(key))
                    .execute(tx)?;
            } else {
                diesel::delete(model_import_rule::table.filter(model_import_rule::id.eq(id)))
                    .execute(tx)?;
            }
        }
        Ok(())
    })
}

/// All import rules (aliases and ignored names), ordered alphabetically by `source_name`.
pub fn list_all(conn: &mut SqliteConnection) -> Result<Vec<ModelImportRule>, DbError> {
    let rows = model_import_rule::table
        .left_join(
            model::table.on(model_import_rule::target_model_id.eq(model::id.nullable())),
        )
        .order_by((
            model_import_rule::source_name.asc(),
            model_import_rule::id.asc(),
        ))
        .select((
            model_import_rule::id,
            model_import_rule::source_key,
            model_import_rule::source_name,
            model_import_rule::target_model_id,
            model::name.nullable(),
        ))
        .load::<(i64, String, String, Option<i64>, Option<String>)>(conn)?;

    Ok(rows
        .into_iter()
        .map(
            |(id, source_key, source_name, target_model_id, target_model_name)| ModelImportRule {
                id,
                source_key,
                source_name,
                target_model_id,
                target_model_name,
            },
        )
        .collect())
}

/// All alias rules targeting `model_id`, ordered alphabetically by `source_name`.
pub fn list_for_model(
    conn: &mut SqliteConnection,
    model_id: i64,
) -> Result<Vec<ModelImportRule>, DbError> {
    let rows = model_import_rule::table
        .inner_join(model::table.on(model_import_rule::target_model_id.eq(model::id.nullable())))
        .filter(model_import_rule::target_model_id.eq(Some(model_id)))
        .order_by((
            model_import_rule::source_name.asc(),
            model_import_rule::id.asc(),
        ))
        .select((
            model_import_rule::id,
            model_import_rule::source_key,
            model_import_rule::source_name,
            model_import_rule::target_model_id,
            model::name.nullable(),
        ))
        .load::<(i64, String, String, Option<i64>, Option<String>)>(conn)?;

    Ok(rows
        .into_iter()
        .map(
            |(id, source_key, source_name, target_model_id, target_model_name)| ModelImportRule {
                id,
                source_key,
                source_name,
                target_model_id,
                target_model_name,
            },
        )
        .collect())
}

/// Insert an initial alias `(normalize_source_key(source_name), source_name) → model_id`
/// if no rule for that `source_key` already exists. Intended for use inside an active
/// transaction when creating a new model.
pub fn ensure_alias_tx(
    conn: &mut SqliteConnection,
    model_id: i64,
    source_name: &str,
) -> Result<(), DbError> {
    let trimmed = source_name.trim();
    let key = normalize_source_key(trimmed);
    if key.is_empty() {
        return Ok(());
    }
    let exists = model_import_rule::table
        .filter(model_import_rule::source_key.eq(&key))
        .select(model_import_rule::id)
        .first::<i64>(conn)
        .optional()?
        .is_some();
    if exists {
        return Ok(());
    }
    let now = Utc::now().naive_utc();
    diesel::insert_into(model_import_rule::table)
        .values((
            model_import_rule::source_key.eq(key),
            model_import_rule::source_name.eq(trimmed),
            model_import_rule::target_model_id.eq(Some(model_id)),
            model_import_rule::created_at.eq(now),
            model_import_rule::updated_at.eq(now),
        ))
        .execute(conn)?;
    Ok(())
}

/// Add a manual import alias `source_name` pointing to `model_id`.
///
/// - Rejects empty input.
/// - Rejects a `source_key` already mapped to this or another model.
/// - If `source_key` is currently an ignore rule (`target_model_id = NULL`),
///   converts it into an alias pointing to `model_id`.
pub fn add_alias(
    conn: &mut SqliteConnection,
    model_id: i64,
    source_name: &str,
) -> Result<ModelImportRule, DbError> {
    let trimmed = source_name.trim();
    if trimmed.is_empty() {
        return Err(DbError("Alias name cannot be empty".to_owned()));
    }
    let key = normalize_source_key(trimmed);
    if key.is_empty() {
        return Err(DbError("Alias name cannot be empty".to_owned()));
    }

    conn.immediate_transaction::<ModelImportRule, DbError, _>(|tx| {
        let Some(target) = find_model_by_id(tx, model_id)? else {
            return Err(DbError(format!("Model {model_id} not found")));
        };

        let existing = model_import_rule::table
            .left_join(
                model::table.on(model_import_rule::target_model_id.eq(model::id.nullable())),
            )
            .filter(model_import_rule::source_key.eq(&key))
            .select((
                model_import_rule::id,
                model_import_rule::source_name,
                model_import_rule::target_model_id,
                model::name.nullable(),
            ))
            .first::<(i64, String, Option<i64>, Option<String>)>(tx)
            .optional()?;

        let now = Utc::now().naive_utc();
        if let Some((rule_id, existing_name, existing_target_id, existing_target_name)) = existing {
            match existing_target_id {
                Some(tid) if tid == model_id => {
                    return Err(DbError(format!(
                        "\"{existing_name}\" is already an import alias for this model"
                    )));
                }
                Some(_) => {
                    let owner = existing_target_name.unwrap_or_else(|| "another model".to_owned());
                    return Err(DbError(format!(
                        "\"{trimmed}\" is already mapped to \"{owner}\". Remove that rule first."
                    )));
                }
                None => {
                    // Convert an ignore rule into an alias for this model.
                    diesel::update(
                        model_import_rule::table.filter(model_import_rule::id.eq(rule_id)),
                    )
                    .set((
                        model_import_rule::source_name.eq(trimmed),
                        model_import_rule::target_model_id.eq(Some(model_id)),
                        model_import_rule::updated_at.eq(now),
                    ))
                    .execute(tx)?;
                    return Ok(ModelImportRule {
                        id: rule_id,
                        source_key: key,
                        source_name: trimmed.to_owned(),
                        target_model_id: Some(model_id),
                        target_model_name: Some(target.name),
                    });
                }
            }
        }

        let id = diesel::insert_into(model_import_rule::table)
            .values((
                model_import_rule::source_key.eq(&key),
                model_import_rule::source_name.eq(trimmed),
                model_import_rule::target_model_id.eq(Some(model_id)),
                model_import_rule::created_at.eq(now),
                model_import_rule::updated_at.eq(now),
            ))
            .returning(model_import_rule::id)
            .get_result::<i64>(tx)?;

        Ok(ModelImportRule {
            id,
            source_key: key,
            source_name: trimmed.to_owned(),
            target_model_id: Some(model_id),
            target_model_name: Some(target.name),
        })
    })
}

/// Remove a single import rule (deletes an alias or un-ignores an ignored model name).
pub fn remove_rule(conn: &mut SqliteConnection, rule_id: i64) -> Result<(), DbError> {
    diesel::delete(model_import_rule::table.filter(model_import_rule::id.eq(rule_id)))
        .execute(conn)?;
    Ok(())
}

/// Look up an existing model id for `source_name` via active alias rules only.
pub fn find_target_model_id(
    conn: &mut SqliteConnection,
    source_name: &str,
) -> Result<Option<i64>, DbError> {
    let key = normalize_source_key(source_name);
    if key.is_empty() {
        return Ok(None);
    }
    let found = model_import_rule::table
        .filter(model_import_rule::source_key.eq(key))
        .select(model_import_rule::target_model_id)
        .first::<Option<i64>>(conn)
        .optional()?;
    Ok(found.flatten())
}

/// All normalized `source_key`s currently marked as ignored (`target_model_id IS NULL`).
pub fn ignored_source_keys(conn: &mut SqliteConnection) -> Result<HashSet<String>, DbError> {
    let keys: Vec<String> = model_import_rule::table
        .filter(model_import_rule::target_model_id.is_null())
        .select(model_import_rule::source_key)
        .load::<String>(conn)?;
    Ok(keys.into_iter().collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::testutil::{TempDb, insert_model};

    #[test]
    fn normalize_source_key_strips_punctuation_and_falls_back_for_non_ascii() {
        assert_eq!(normalize_source_key("Logo 700"), "logo700");
        assert_eq!(normalize_source_key("logo-700"), "logo700");
        assert_eq!(normalize_source_key("  ---  "), "---");
        assert_eq!(normalize_source_key("  Übung  "), "bung");
        assert_eq!(normalize_source_key("  🚁  "), "🚁");
        assert_eq!(normalize_source_key("   "), "");
    }

    #[test]
    fn add_list_and_remove_alias_and_convert_ignored_rule() {
        let db = TempDb::new("import-rules-crud");
        let conn = &mut db.connect();
        insert_model(conn, 1, "Mikado Logo 700");
        insert_model(conn, 2, "Oxy 5");

        // `insert_model` seeds the initial alias for each model.
        let m1 = list_for_model(conn, 1).expect("list_for_model");
        assert_eq!(m1.len(), 1);
        assert_eq!(m1[0].source_key, "mikadologo700");

        // Add an extra alias to model 1.
        let added = add_alias(conn, 1, "Logo700").expect("add alias");
        assert_eq!(added.source_key, "logo700");
        assert_eq!(added.target_model_id, Some(1));
        assert_eq!(added.target_model_name.as_deref(), Some("Mikado Logo 700"));

        // Duplicate on same model or another model is rejected.
        assert!(add_alias(conn, 1, "Logo-700").is_err());
        let err = add_alias(conn, 2, "logo 700").expect_err("conflict with model 1");
        assert!(err.0.contains("Mikado Logo 700"));

        // An ignored rule can be converted into an alias when explicitly added.
        let now = Utc::now().naive_utc();
        diesel::insert_into(model_import_rule::table)
            .values((
                model_import_rule::source_key.eq("sim"),
                model_import_rule::source_name.eq("Sim"),
                model_import_rule::target_model_id.eq(None::<i64>),
                model_import_rule::created_at.eq(now),
                model_import_rule::updated_at.eq(now),
            ))
            .execute(conn)
            .expect("insert ignore rule");

        let converted = add_alias(conn, 2, "Sim").expect("convert ignored to alias");
        assert_eq!(converted.target_model_id, Some(2));
        assert_eq!(converted.target_model_name.as_deref(), Some("Oxy 5"));

        // Removing an alias works cleanly.
        remove_rule(conn, added.id).expect("remove rule");
        let remaining = list_for_model(conn, 1).expect("remaining");
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].source_key, "mikadologo700");
    }
}
