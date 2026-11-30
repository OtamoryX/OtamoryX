use anyhow::{Context, Result};
use serde_json::Value;
use sqlx::{Pool, Row, Sqlite};
use std::collections::{HashMap, HashSet};

use crate::models::{
    Archive, CollectionDetail, CollectionMember, CollectionMemberReview, CollectionReviewItem,
    CollectionSummary,
};
use crate::services::archive::query::{ArchiveDeleteTarget, ArchiveQueryService};

pub async fn list_collections(
    pool: &Pool<Sqlite>,
    matching_archive_ids: Option<&[String]>,
    sort_by: Option<&str>,
    sort_order: Option<&str>,
) -> Result<Vec<CollectionSummary>> {
    if matching_archive_ids.is_some_and(|ids| ids.is_empty()) {
        return Ok(Vec::new());
    }
    let match_expression = matching_archive_ids.map(|ids| {
        format!(
            "SUM(CASE WHEN cm.archive_id IN ({}) THEN 1 ELSE 0 END)",
            ids.iter().map(|_| "?").collect::<Vec<_>>().join(",")
        )
    });
    let mut sql = String::from(
        "SELECT c.id, c.display_title, c.subtitle, c.cover_archive_id, c.status, c.is_manual_locked, COUNT(cm.archive_id) AS member_count, COUNT(DISTINCT COALESCE(cm.variant_group_key, cm.archive_id)) AS content_count, (SELECT COUNT(*) FROM (SELECT COALESCE(variant_group_key, archive_id) AS unit_key FROM collection_members WHERE collection_id = c.id GROUP BY unit_key HAVING COUNT(*) > 1)) AS variant_group_count, COUNT(cm.archive_id) - COUNT(DISTINCT COALESCE(cm.variant_group_key, cm.archive_id)) AS variant_count, (SELECT COUNT(*) FROM collection_review_items r WHERE r.collection_id = c.id AND r.status = 'pending') AS review_count, ",
    );
    sql.push_str(
        match_expression
            .as_deref()
            .unwrap_or("COUNT(cm.archive_id)"),
    );
    sql.push_str(" AS matched_member_count FROM collections c LEFT JOIN collection_members cm ON cm.collection_id = c.id GROUP BY c.id HAVING (COUNT(cm.archive_id) > 1 OR c.is_manual_locked = TRUE)");
    if let Some(expression) = &match_expression {
        sql.push_str(" AND ");
        sql.push_str(expression);
        sql.push_str(" > 0");
    }
    if let Some(sort_by) = sort_by {
        let sort_column = match sort_by {
            "recognitionPriority" => {
                "CASE
                WHEN c.status = 'auto' AND c.is_manual_locked = FALSE THEN 0
                WHEN c.status = 'manual' OR c.is_manual_locked = TRUE THEN 1
                WHEN c.status = 'needs_review' THEN 2
                ELSE 1
              END"
            }
            "title" => "c.display_title COLLATE NOCASE",
            "contentCount" => "content_count",
            "memberCount" => "member_count",
            _ => "c.updated_at",
        };
        let sort_direction = if sort_by == "recognitionPriority"
            || sort_order.is_some_and(|value| value.eq_ignore_ascii_case("asc"))
        {
            "ASC"
        } else {
            "DESC"
        };
        sql.push_str(&format!(
            " ORDER BY {sort_column} {sort_direction}, c.display_title COLLATE NOCASE, c.id"
        ));
    } else {
        sql.push_str(
            " ORDER BY CASE
                WHEN c.status = 'auto' AND c.is_manual_locked = FALSE THEN 0
                WHEN c.status = 'manual' OR c.is_manual_locked = TRUE THEN 1
                WHEN c.status = 'needs_review' THEN 2
                ELSE 1
              END, c.display_title COLLATE NOCASE, c.id",
        );
    }
    let mut request = sqlx::query(&sql);
    if let Some(ids) = matching_archive_ids {
        for id in ids {
            request = request.bind(id);
        }
        for id in ids {
            request = request.bind(id);
        }
    }
    let rows = request
        .fetch_all(pool)
        .await
        .context("Failed to list collections")?;
    Ok(rows.into_iter().map(summary_from_row).collect())
}

pub async fn get_collection(pool: &Pool<Sqlite>, id: &str) -> Result<Option<CollectionDetail>> {
    let Some(summary) = get_collection_summary(pool, id).await? else {
        return Ok(None);
    };
    let member_rows = sqlx::query(
        "SELECT cm.archive_id, cm.unit_type, cm.volume_number, cm.chapter_number,
                cm.issue_number, cm.raw_number, cm.sort_key, cm.variant_group_key,
                cm.confidence, cm.membership_source, cm.is_manual_locked,
                r.id AS review_id, r.reason AS review_reason, r.evidence_json AS review_evidence
         FROM collection_members cm
         LEFT JOIN collection_review_items r
           ON r.archive_id = cm.archive_id AND r.collection_id = cm.collection_id AND r.status = 'pending'
         WHERE cm.collection_id = ?
         ORDER BY cm.sort_key, cm.archive_id",
    )
    .bind(id)
    .fetch_all(pool)
    .await
    .context("Failed to fetch collection members")?;

    let archive_ids = member_rows
        .iter()
        .map(|row| row.get::<String, _>("archive_id"))
        .collect::<Vec<_>>();
    let archives = load_archives(pool, &archive_ids).await?;
    let mut members = Vec::with_capacity(member_rows.len());
    for member_row in member_rows {
        let archive_id: String = member_row.get("archive_id");
        let Some(archive) = archives.get(&archive_id).cloned() else {
            continue;
        };
        let review =
            member_row
                .get::<Option<String>, _>("review_id")
                .map(|id| CollectionMemberReview {
                    id,
                    reason: member_row.get("review_reason"),
                    evidence: member_row
                        .get::<Option<String>, _>("review_evidence")
                        .and_then(|value| serde_json::from_str(&value).ok())
                        .unwrap_or(Value::Null),
                });
        members.push(CollectionMember {
            archive,
            matches_filter: false,
            unit_type: member_row.get("unit_type"),
            volume_number: member_row.get("volume_number"),
            chapter_number: member_row.get("chapter_number"),
            issue_number: member_row.get("issue_number"),
            raw_number: member_row.get("raw_number"),
            sort_key: member_row.get("sort_key"),
            variant_group_key: member_row.get("variant_group_key"),
            confidence: member_row.get("confidence"),
            membership_source: member_row.get("membership_source"),
            is_manual_locked: member_row.get("is_manual_locked"),
            review,
        });
    }

    Ok(Some(CollectionDetail {
        collection: summary,
        members,
    }))
}
pub async fn list_review_items(pool: &Pool<Sqlite>) -> Result<Vec<CollectionReviewItem>> {
    let rows = sqlx::query(
        "SELECT r.id, r.archive_id, r.collection_id, r.reason, r.evidence_json, r.status
         FROM collection_review_items r
         WHERE r.status = 'pending'
         ORDER BY r.updated_at DESC",
    )
    .fetch_all(pool)
    .await
    .context("Failed to list collection reviews")?;

    let archive_ids = rows
        .iter()
        .map(|row| row.get::<String, _>("archive_id"))
        .collect::<Vec<_>>();
    let collection_ids = rows
        .iter()
        .map(|row| row.get::<String, _>("collection_id"))
        .collect::<Vec<_>>();
    let archives = load_archives(pool, &archive_ids).await?;
    let collections = get_collection_summaries(pool, &collection_ids).await?;
    let mut items = Vec::with_capacity(rows.len());
    for row in rows {
        let archive_id: String = row.get("archive_id");
        let collection_id: String = row.get("collection_id");
        let Some(archive) = archives.get(&archive_id).cloned() else {
            continue;
        };
        let Some(collection) = collections.get(&collection_id).cloned() else {
            continue;
        };
        let evidence_json: String = row.get("evidence_json");
        items.push(CollectionReviewItem {
            id: row.get("id"),
            archive,
            collection,
            reason: row.get("reason"),
            evidence: serde_json::from_str(&evidence_json).unwrap_or(Value::Null),
            status: row.get("status"),
        });
    }
    Ok(items)
}

pub async fn collection_member_delete_targets(
    pool: &Pool<Sqlite>,
    collection_id: &str,
) -> Result<Vec<ArchiveDeleteTarget>> {
    let exists = sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM collections WHERE id = ?")
        .bind(collection_id)
        .fetch_one(pool)
        .await
        .context("Failed to find collection")?;
    if exists == 0 {
        return Err(anyhow::anyhow!("collection not found"));
    }

    let rows = sqlx::query(
        "SELECT a.id, a.path
         FROM collection_members cm
         JOIN archives a ON a.id = cm.archive_id
         WHERE cm.collection_id = ?
         ORDER BY cm.sort_key, cm.archive_id",
    )
    .bind(collection_id)
    .fetch_all(pool)
    .await
    .context("Failed to load collection members for deletion")?;

    Ok(rows
        .into_iter()
        .map(|row| ArchiveDeleteTarget {
            id: row.get("id"),
            path: row.get("path"),
        })
        .collect())
}

pub async fn delete_collection(pool: &Pool<Sqlite>, collection_id: &str) -> Result<()> {
    let deleted = sqlx::query("DELETE FROM collections WHERE id = ?")
        .bind(collection_id)
        .execute(pool)
        .await
        .context("Failed to delete collection")?
        .rows_affected();
    if deleted == 0 {
        return Err(anyhow::anyhow!("collection not found"));
    }
    Ok(())
}
/// Load progress for the whole list in one query. Variants contribute their maximum
/// progress before averaging content units, including units without reading progress.
pub async fn collection_progress(
    pool: &Pool<Sqlite>,
    collection_ids: &[String],
    user_id: &str,
) -> Result<HashMap<String, f64>> {
    if collection_ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT collection_id, AVG(unit_progress) AS progress FROM (
             SELECT cm.collection_id, MAX(COALESCE(rp.progress_percentage, 0)) AS unit_progress
             FROM collection_members cm
             LEFT JOIN reading_progress rp ON rp.archive_id = cm.archive_id AND rp.user_id = ?
             WHERE cm.collection_id IN (SELECT value FROM json_each(?))
             GROUP BY cm.collection_id, COALESCE(cm.variant_group_key, cm.archive_id)
         ) GROUP BY collection_id",
    )
    .bind(user_id)
    .bind(unique_ids_json(collection_ids)?)
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| (row.get("collection_id"), row.get("progress")))
        .collect())
}
pub(crate) async fn get_collection_summary(
    pool: &Pool<Sqlite>,
    id: &str,
) -> Result<Option<CollectionSummary>> {
    Ok(get_collection_summaries(pool, &[id.to_string()])
        .await?
        .remove(id))
}

async fn get_collection_summaries(
    pool: &Pool<Sqlite>,
    ids: &[String],
) -> Result<HashMap<String, CollectionSummary>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT c.id, c.display_title, c.subtitle, c.cover_archive_id, c.status, c.is_manual_locked,
                COUNT(cm.archive_id) AS member_count,
                COUNT(DISTINCT COALESCE(cm.variant_group_key, cm.archive_id)) AS content_count,
                (SELECT COUNT(*) FROM (SELECT COALESCE(variant_group_key, archive_id) AS unit_key FROM collection_members WHERE collection_id = c.id GROUP BY unit_key HAVING COUNT(*) > 1)) AS variant_group_count,
                COUNT(cm.archive_id) - COUNT(DISTINCT COALESCE(cm.variant_group_key, cm.archive_id)) AS variant_count,
                (SELECT COUNT(*) FROM collection_review_items r WHERE r.collection_id = c.id AND r.status = 'pending') AS review_count,
                COUNT(cm.archive_id) AS matched_member_count
         FROM collections c LEFT JOIN collection_members cm ON cm.collection_id = c.id
         WHERE c.id IN (SELECT value FROM json_each(?)) GROUP BY c.id",
    )
    .bind(unique_ids_json(ids)?)
    .fetch_all(pool)
    .await
    .context("Failed to fetch collection summaries")?;
    Ok(rows
        .into_iter()
        .map(summary_from_row)
        .map(|summary| (summary.id.clone(), summary))
        .collect())
}

pub(crate) fn summary_from_row(row: sqlx::sqlite::SqliteRow) -> CollectionSummary {
    CollectionSummary {
        id: row.get("id"),
        display_title: row.get("display_title"),
        subtitle: row.get("subtitle"),
        cover_archive_id: row.get("cover_archive_id"),
        status: row.get("status"),
        is_manual_locked: row.get("is_manual_locked"),
        member_count: row.get("member_count"),
        content_count: row.get("content_count"),
        variant_group_count: row.get("variant_group_count"),
        variant_count: row.get("variant_count"),
        review_count: row.get("review_count"),
        matched_member_count: row.get("matched_member_count"),
        progress_percentage: None,
    }
}
pub(crate) async fn load_archive(pool: &Pool<Sqlite>, id: &str) -> Result<Option<Archive>> {
    Ok(load_archives(pool, &[id.to_string()]).await?.remove(id))
}

async fn load_archives(pool: &Pool<Sqlite>, ids: &[String]) -> Result<HashMap<String, Archive>> {
    if ids.is_empty() {
        return Ok(HashMap::new());
    }
    let rows = sqlx::query(
        "SELECT id, title, subtitle, subtitle_language, path, file_size, page_count, file_hash, created_at, updated_at
         FROM archives WHERE id IN (SELECT value FROM json_each(?))",
    )
    .bind(unique_ids_json(ids)?)
    .fetch_all(pool)
    .await
    .context("Failed to fetch collection archives")?;
    let mut archives: Vec<Archive> = rows
        .into_iter()
        .map(|row| Archive {
            id: row.get("id"),
            title: row.get("title"),
            subtitle: row.get("subtitle"),
            subtitle_language: row.get("subtitle_language"),
            path: row.get("path"),
            file_size: row.get("file_size"),
            page_count: row.get("page_count"),
            hash: row.get("file_hash"),
            created_at: row.get("created_at"),
            updated_at: row.get("updated_at"),
            tags: Vec::new(),
        })
        .collect();
    let archive_ids = archives
        .iter()
        .map(|archive| archive.id.clone())
        .collect::<Vec<_>>();
    ArchiveQueryService::new(pool.clone())
        .populate_archive_tags(&mut archives, &archive_ids)
        .await?;
    Ok(archives
        .into_iter()
        .map(|archive| (archive.id.clone(), archive))
        .collect())
}

// Bind a single JSON array so the number of IDs does not affect statement count
// or hit SQLite's bind limit. Deduplicate IDs before sending them to SQLite.
fn unique_ids_json(ids: &[String]) -> Result<String> {
    let mut seen = HashSet::with_capacity(ids.len());
    let ids = ids
        .iter()
        .filter(|id| seen.insert(id.as_str()))
        .collect::<Vec<_>>();
    Ok(serde_json::to_string(&ids)?)
}
