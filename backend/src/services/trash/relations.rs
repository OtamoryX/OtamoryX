use super::quote_identifier;
use super::types::{PersonalStateSnapshot, VersionPersonalStateMigration};
use super::{ReadingProgressSnapshot, VersionProgressMigration, VersionRelationMigration};
use anyhow::{anyhow, Result};
use sqlx::{Sqlite, Transaction};
use uuid::Uuid;

pub(super) async fn migrate_version_relations(
    tx: &mut Transaction<'_, Sqlite>,
    archive_id: &str,
    keep_archive_id: &str,
    keeper_pages: i32,
) -> Result<VersionRelationMigration> {
    // Preserve pre-boundary legacy theme relations alongside ordinary archive tags. Canonical
    // themes are stored through content_analysis_themes and should not have archive_tags rows.
    let before_tag_ids =
        keeper_relation_ids(tx, "archive_tags", "tag_id", "archive_id", keep_archive_id).await?;
    let source_tag_ids =
        keeper_relation_ids(tx, "archive_tags", "tag_id", "archive_id", archive_id).await?;
    let theme_guard_was_present = super::suspend_legacy_theme_archive_tag_guard(tx).await?;
    for tag_id in source_tag_ids {
        sqlx::query("INSERT OR IGNORE INTO archive_tags (archive_id, tag_id) VALUES (?, ?)")
            .bind(keep_archive_id)
            .bind(tag_id)
            .execute(&mut **tx)
            .await?;
    }
    super::restore_legacy_theme_archive_tag_guard(tx, theme_guard_was_present).await?;
    let after_tag_ids =
        keeper_relation_ids(tx, "archive_tags", "tag_id", "archive_id", keep_archive_id).await?;

    let before_category_ids = keeper_relation_ids(
        tx,
        "category_archives",
        "category_id",
        "archive_id",
        keep_archive_id,
    )
    .await?;
    let source_category_ids = keeper_relation_ids(
        tx,
        "category_archives",
        "category_id",
        "archive_id",
        archive_id,
    )
    .await?;
    for category_id in source_category_ids {
        sqlx::query(
            "INSERT OR IGNORE INTO category_archives (category_id, archive_id) VALUES (?, ?)",
        )
        .bind(category_id)
        .bind(keep_archive_id)
        .execute(&mut **tx)
        .await?;
    }
    let after_category_ids = keeper_relation_ids(
        tx,
        "category_archives",
        "category_id",
        "archive_id",
        keep_archive_id,
    )
    .await?;

    let mut personal_states = Vec::new();
    let has_states: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'user_archive_states'",
    )
    .fetch_one(&mut **tx)
    .await?;
    if has_states != 0 {
        let source = sqlx::query_as::<_, PersonalStateSnapshot>(
            "SELECT * FROM user_archive_states WHERE archive_id = ? ORDER BY user_id",
        )
        .bind(archive_id)
        .fetch_all(&mut **tx)
        .await?;
        for state in source {
            let before = sqlx::query_as::<_, PersonalStateSnapshot>(
                "SELECT * FROM user_archive_states WHERE user_id = ? AND archive_id = ?",
            )
            .bind(&state.user_id)
            .bind(keep_archive_id)
            .fetch_optional(&mut **tx)
            .await?;
            let old_liked = before.as_ref().is_some_and(|state| state.liked != 0);
            let old_cleared = before.as_ref().is_some_and(|state| state.new_cleared != 0);
            if (!old_liked && state.liked != 0) || (!old_cleared && state.new_cleared != 0) {
                sqlx::query("INSERT INTO user_archive_states (user_id, archive_id, liked, new_cleared, version) VALUES (?, ?, ?, ?, 1) ON CONFLICT(user_id, archive_id) DO UPDATE SET liked = MAX(user_archive_states.liked, excluded.liked), new_cleared = MAX(user_archive_states.new_cleared, excluded.new_cleared), version = user_archive_states.version + 1, updated_at = CURRENT_TIMESTAMP")
                    .bind(&state.user_id).bind(keep_archive_id).bind(state.liked).bind(state.new_cleared).execute(&mut **tx).await?;
                let after = sqlx::query_as::<_, PersonalStateSnapshot>(
                    "SELECT * FROM user_archive_states WHERE user_id = ? AND archive_id = ?",
                )
                .bind(&state.user_id)
                .bind(keep_archive_id)
                .fetch_one(&mut **tx)
                .await?;
                if old_liked != (after.liked != 0) {
                    crate::services::personal_state::enqueue_like_change(
                        tx,
                        &state.user_id,
                        keep_archive_id,
                        after.liked != 0,
                        after.version,
                        "version_cleanup",
                    )
                    .await?;
                }
                personal_states.push(VersionPersonalStateMigration {
                    user_id: state.user_id.clone(),
                    before,
                    after,
                });
            }
        }
    }

    let progress_rows = sqlx::query_as::<_, ReadingProgressSnapshot>(
        "SELECT id, user_id, archive_id, current_page, total_pages, progress_percentage,
                last_read_at, created_at, updated_at
         FROM reading_progress WHERE archive_id = ?",
    )
    .bind(archive_id)
    .fetch_all(&mut **tx)
    .await?;
    let mut progress = Vec::with_capacity(progress_rows.len());
    for source_progress in progress_rows {
        let before = sqlx::query_as::<_, ReadingProgressSnapshot>(
            "SELECT id, user_id, archive_id, current_page, total_pages, progress_percentage,
                    last_read_at, created_at, updated_at
             FROM reading_progress WHERE user_id = ? AND archive_id = ?",
        )
        .bind(&source_progress.user_id)
        .bind(keep_archive_id)
        .fetch_optional(&mut **tx)
        .await?;
        let current_page =
            ((source_progress.progress_percentage * f64::from(keeper_pages)).ceil() as i32).max(1);
        sqlx::query(
            "INSERT INTO reading_progress
                (id, user_id, archive_id, current_page, total_pages, progress_percentage, last_read_at, created_at, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)
             ON CONFLICT(user_id, archive_id) DO UPDATE SET
                current_page = CASE WHEN excluded.progress_percentage > reading_progress.progress_percentage THEN excluded.current_page ELSE reading_progress.current_page END,
                total_pages = CASE WHEN excluded.progress_percentage > reading_progress.progress_percentage THEN excluded.total_pages ELSE reading_progress.total_pages END,
                progress_percentage = MAX(reading_progress.progress_percentage, excluded.progress_percentage),
                last_read_at = CASE WHEN excluded.progress_percentage > reading_progress.progress_percentage THEN excluded.last_read_at ELSE reading_progress.last_read_at END,
                updated_at = CURRENT_TIMESTAMP",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(&source_progress.user_id)
        .bind(keep_archive_id)
        .bind(current_page)
        .bind(keeper_pages)
        .bind(source_progress.progress_percentage)
        .execute(&mut **tx)
        .await?;
        let after = sqlx::query_as::<_, ReadingProgressSnapshot>(
            "SELECT id, user_id, archive_id, current_page, total_pages, progress_percentage,
                    last_read_at, created_at, updated_at
             FROM reading_progress WHERE user_id = ? AND archive_id = ?",
        )
        .bind(&source_progress.user_id)
        .bind(keep_archive_id)
        .fetch_one(&mut **tx)
        .await?;
        progress.push(VersionProgressMigration {
            user_id: source_progress.user_id,
            before,
            after,
        });
    }

    Ok(VersionRelationMigration {
        version: 1,
        keeper_archive_id: keep_archive_id.to_string(),
        before_tag_ids,
        after_tag_ids,
        before_category_ids,
        after_category_ids,
        progress,
        personal_states,
    })
}

async fn keeper_relation_ids(
    tx: &mut Transaction<'_, Sqlite>,
    table: &str,
    relation_column: &str,
    archive_column: &str,
    archive_id: &str,
) -> Result<Vec<String>> {
    let table = quote_identifier(table);
    let relation_column = quote_identifier(relation_column);
    let archive_column = quote_identifier(archive_column);
    let mut ids = sqlx::query_scalar::<_, String>(&format!(
        "SELECT {relation_column} FROM {table} WHERE {archive_column} = ? ORDER BY {relation_column}"
    ))
    .bind(archive_id)
    .fetch_all(&mut **tx)
    .await?;
    ids.sort();
    Ok(ids)
}

pub(super) async fn revert_version_relations(
    tx: &mut Transaction<'_, Sqlite>,
    migration: &VersionRelationMigration,
    reverted_states: &mut std::collections::HashMap<(String, String), PersonalStateSnapshot>,
) -> Result<()> {
    for state in &migration.personal_states {
        let current = sqlx::query_as::<_, PersonalStateSnapshot>(
            "SELECT * FROM user_archive_states WHERE user_id = ? AND archive_id = ?",
        )
        .bind(&state.user_id)
        .bind(&migration.keeper_archive_id)
        .fetch_optional(&mut **tx)
        .await?;
        let internally_reverted =
            reverted_states.get(&(state.user_id.clone(), migration.keeper_archive_id.clone()));
        let valid = current.as_ref() == Some(&state.after)
            || (current.as_ref() == internally_reverted
                && current.as_ref().is_some_and(|current| {
                    current.liked == state.after.liked
                        && current.new_cleared == state.after.new_cleared
                }));
        if !valid {
            return Err(anyhow!(
                "version cleanup relation state changed since cleanup (personal state)"
            ));
        }
    }
    let current_tag_ids = keeper_relation_ids(
        tx,
        "archive_tags",
        "tag_id",
        "archive_id",
        &migration.keeper_archive_id,
    )
    .await?;
    if current_tag_ids != migration.after_tag_ids {
        return Err(anyhow!(
            "version cleanup relation state changed since cleanup (tags)"
        ));
    }
    for tag_id in migration
        .after_tag_ids
        .iter()
        .filter(|id| !migration.before_tag_ids.contains(id))
    {
        sqlx::query("DELETE FROM archive_tags WHERE archive_id = ? AND tag_id = ?")
            .bind(&migration.keeper_archive_id)
            .bind(tag_id)
            .execute(&mut **tx)
            .await?;
    }

    let current_category_ids = keeper_relation_ids(
        tx,
        "category_archives",
        "category_id",
        "archive_id",
        &migration.keeper_archive_id,
    )
    .await?;
    if current_category_ids != migration.after_category_ids {
        return Err(anyhow!(
            "version cleanup relation state changed since cleanup (categories)"
        ));
    }
    for category_id in migration
        .after_category_ids
        .iter()
        .filter(|id| !migration.before_category_ids.contains(id))
    {
        sqlx::query("DELETE FROM category_archives WHERE category_id = ? AND archive_id = ?")
            .bind(category_id)
            .bind(&migration.keeper_archive_id)
            .execute(&mut **tx)
            .await?;
    }

    for progress in &migration.progress {
        let current = sqlx::query_as::<_, ReadingProgressSnapshot>(
            "SELECT id, user_id, archive_id, current_page, total_pages, progress_percentage,
                    last_read_at, created_at, updated_at
             FROM reading_progress WHERE user_id = ? AND archive_id = ?",
        )
        .bind(&progress.user_id)
        .bind(&migration.keeper_archive_id)
        .fetch_optional(&mut **tx)
        .await?;
        if current.as_ref() != Some(&progress.after) {
            return Err(anyhow!(
                "version cleanup relation state changed since cleanup (reading progress)"
            ));
        }
        if let Some(before) = &progress.before {
            sqlx::query(
                "UPDATE reading_progress SET id = ?, current_page = ?, total_pages = ?,
                        progress_percentage = ?, last_read_at = ?, created_at = ?, updated_at = ?
                 WHERE user_id = ? AND archive_id = ?",
            )
            .bind(&before.id)
            .bind(before.current_page)
            .bind(before.total_pages)
            .bind(before.progress_percentage)
            .bind(&before.last_read_at)
            .bind(&before.created_at)
            .bind(&before.updated_at)
            .bind(&progress.user_id)
            .bind(&migration.keeper_archive_id)
            .execute(&mut **tx)
            .await?;
        } else {
            sqlx::query("DELETE FROM reading_progress WHERE user_id = ? AND archive_id = ?")
                .bind(&progress.user_id)
                .bind(&migration.keeper_archive_id)
                .execute(&mut **tx)
                .await?;
        }
    }

    for state in &migration.personal_states {
        let liked = state.before.as_ref().map_or(0, |state| state.liked);
        let cleared = state.before.as_ref().map_or(0, |state| state.new_cleared);
        sqlx::query("UPDATE user_archive_states SET liked = ?, new_cleared = ?, version = version + 1, updated_at = CURRENT_TIMESTAMP WHERE user_id = ? AND archive_id = ? AND (liked != ? OR new_cleared != ?)")
            .bind(liked).bind(cleared).bind(&state.user_id).bind(&migration.keeper_archive_id).bind(liked).bind(cleared).execute(&mut **tx).await?;
        let current = sqlx::query_as::<_, PersonalStateSnapshot>(
            "SELECT * FROM user_archive_states WHERE user_id = ? AND archive_id = ?",
        )
        .bind(&state.user_id)
        .bind(&migration.keeper_archive_id)
        .fetch_one(&mut **tx)
        .await?;
        if state.after.liked != liked {
            crate::services::personal_state::enqueue_like_change(
                tx,
                &state.user_id,
                &migration.keeper_archive_id,
                liked != 0,
                current.version,
                "version_restore",
            )
            .await?;
        }
        reverted_states.insert(
            (state.user_id.clone(), migration.keeper_archive_id.clone()),
            current,
        );
    }
    Ok(())
}
