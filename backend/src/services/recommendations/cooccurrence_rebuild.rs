use anyhow::{ensure, Result};
use sqlx::{Pool, Row, Sqlite};
use std::collections::{BTreeSet, HashMap, HashSet};

use super::namespace_policy::{
    is_system_managed_theme_namespace, METADATA_NAMESPACE_POLICY_VERSION,
};
use super::tag_cooccurrence::{TAG_COOCCURRENCE_ALGORITHM_VERSION, TAG_COOCCURRENCE_RELATION_KIND};

/// Checks persisted source state before reading the associations. Startup still recovers
/// an interrupted build, including an empty graph and the first startup after an upgrade.
pub async fn refresh_tag_cooccurrence_edges(pool: &Pool<Sqlite>) -> Result<Option<usize>> {
    rebuild(pool, false).await
}

/// Explicit repair entry point; callers may request a full rebuild even if the source is current.
pub async fn rebuild_tag_cooccurrence_edges(pool: &Pool<Sqlite>) -> Result<usize> {
    Ok(rebuild(pool, true).await?.unwrap_or_default())
}

async fn rebuild(pool: &Pool<Sqlite>, force: bool) -> Result<Option<usize>> {
    let version = format!(
        "{TAG_COOCCURRENCE_RELATION_KIND}:{TAG_COOCCURRENCE_ALGORITHM_VERSION}:{METADATA_NAMESPACE_POLICY_VERSION}"
    );
    let mut snapshot = pool.begin().await?;
    let (revision, built_revision, built_version): (i64, i64, String) = sqlx::query_as(
        "SELECT source_revision, built_revision, build_version FROM tag_cooccurrence_state WHERE id = 1",
    )
    .fetch_one(&mut *snapshot)
    .await?;
    if !force && revision == built_revision && built_version == version {
        snapshot.commit().await?;
        return Ok(None);
    }
    let metadata_namespaces: HashSet<String> = sqlx::query_scalar::<_, String>(
        "SELECT namespace FROM recommendation_metadata_namespaces WHERE policy_version = ? ORDER BY namespace",
    )
    .bind(METADATA_NAMESPACE_POLICY_VERSION)
    .fetch_all(&mut *snapshot)
    .await?
    .into_iter()
    .map(|value| value.to_ascii_lowercase())
    .collect();
    let rows = sqlx::query(
        "SELECT at.archive_id, t.id, t.namespace
         FROM archive_tags at
         JOIN tags t ON t.id = at.tag_id
         ORDER BY at.archive_id, t.id",
    )
    .fetch_all(&mut *snapshot)
    .await?;
    snapshot.commit().await?;

    let mut tags_by_archive: HashMap<String, BTreeSet<String>> = HashMap::new();
    for row in rows {
        let namespace: String = row.get("namespace");
        let normalized_namespace = namespace.trim().to_ascii_lowercase();
        if is_system_managed_theme_namespace(&normalized_namespace)
            || metadata_namespaces.contains(&normalized_namespace)
        {
            continue;
        }
        tags_by_archive
            .entry(row.get("archive_id"))
            .or_default()
            .insert(row.get("id"));
    }
    let mut archive_counts: HashMap<String, i64> = HashMap::new();
    let mut pair_counts: HashMap<(String, String), i64> = HashMap::new();
    for tag_ids in tags_by_archive.values() {
        let tag_ids = tag_ids.iter().cloned().collect::<Vec<_>>();
        for tag_id in &tag_ids {
            *archive_counts.entry(tag_id.clone()).or_default() += 1;
        }
        for (index, left) in tag_ids.iter().enumerate() {
            for right in tag_ids.iter().skip(index + 1) {
                *pair_counts
                    .entry((left.clone(), right.clone()))
                    .or_default() += 1;
            }
        }
    }

    // The snapshot need not hold the writer lock during counting. Check its revision
    // after acquiring the lock so a concurrent tag change cannot publish a stale graph.
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let (current, built, current_version): (i64, i64, String) = sqlx::query_as(
        "SELECT source_revision, built_revision, build_version FROM tag_cooccurrence_state WHERE id = 1",
    )
    .fetch_one(&mut *transaction)
    .await?;
    ensure!(
        current == revision,
        "tag associations changed during graph rebuild; retry required"
    );
    if !force && built == revision && current_version == version {
        transaction.commit().await?;
        return Ok(None);
    }
    sqlx::query("DELETE FROM tag_cooccurrence_edges WHERE relation_kind = ?")
        .bind(TAG_COOCCURRENCE_RELATION_KIND)
        .execute(&mut *transaction)
        .await?;
    let mut inserted = 0;
    for ((tag_a_id, tag_b_id), coarchive_count) in pair_counts {
        if coarchive_count < 2 {
            continue;
        }
        let tag_a_archive_count = archive_counts.get(&tag_a_id).copied().unwrap_or_default();
        let tag_b_archive_count = archive_counts.get(&tag_b_id).copied().unwrap_or_default();
        let union_count = tag_a_archive_count + tag_b_archive_count - coarchive_count;
        if union_count <= 0 {
            continue;
        }
        let jaccard = coarchive_count as f64 / union_count as f64;
        sqlx::query(
            "INSERT INTO tag_cooccurrence_edges
             (tag_a_id, tag_b_id, coarchive_count, tag_a_archive_count,
              tag_b_archive_count, jaccard, relation_kind, algorithm_version, updated_at)
             VALUES (?, ?, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP)",
        )
        .bind(&tag_a_id)
        .bind(&tag_b_id)
        .bind(coarchive_count)
        .bind(tag_a_archive_count)
        .bind(tag_b_archive_count)
        .bind(jaccard)
        .bind(TAG_COOCCURRENCE_RELATION_KIND)
        .bind(TAG_COOCCURRENCE_ALGORITHM_VERSION)
        .execute(&mut *transaction)
        .await?;
        inserted += 1;
    }
    sqlx::query(
        "UPDATE tag_cooccurrence_state SET built_revision = ?, build_version = ? WHERE id = 1",
    )
    .bind(revision)
    .bind(version)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(Some(inserted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn test_pool() -> Pool<Sqlite> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        pool
    }

    async fn add_tag(pool: &Pool<Sqlite>, id: &str) {
        sqlx::query("INSERT INTO tags (id, name, namespace) VALUES (?, ?, 'general')")
            .bind(id)
            .bind(id)
            .execute(pool)
            .await
            .unwrap();
    }

    async fn add_archive(pool: &Pool<Sqlite>, id: &str) {
        sqlx::query(
            "INSERT INTO archives (id, title, path, file_hash, file_size, page_count)
             VALUES (?, ?, ?, ?, 1, 1)",
        )
        .bind(id)
        .bind(id)
        .bind(format!("/{id}.cbz"))
        .bind(format!("hash-{id}"))
        .execute(pool)
        .await
        .unwrap();
    }

    async fn link(pool: &Pool<Sqlite>, archive: &str, tag: &str) {
        sqlx::query("INSERT INTO archive_tags (archive_id, tag_id) VALUES (?, ?)")
            .bind(archive)
            .bind(tag)
            .execute(pool)
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn unchanged_sources_skip_rebuild_and_changed_associations_refresh_edges() {
        let pool = test_pool().await;
        add_tag(&pool, "tag-a").await;
        add_tag(&pool, "tag-b").await;
        add_tag(&pool, "tag-c").await;
        for archive in ["archive-1", "archive-2"] {
            add_archive(&pool, archive).await;
            link(&pool, archive, "tag-a").await;
            link(&pool, archive, "tag-b").await;
        }

        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );
        let state: (i64, i64) = sqlx::query_as(
            "SELECT source_revision, built_revision FROM tag_cooccurrence_state WHERE id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state.0, state.1);
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);

        for archive in ["archive-1", "archive-2"] {
            link(&pool, archive, "tag-c").await;
        }
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(3)
        );
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
        let edge_count: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM tag_cooccurrence_edges WHERE relation_kind = ?",
        )
        .bind(TAG_COOCCURRENCE_RELATION_KIND)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(edge_count, 3);

        sqlx::query("DELETE FROM archive_tags WHERE archive_id = 'archive-2' AND tag_id = 'tag-c'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );

        sqlx::query("UPDATE tags SET namespace = 'artist' WHERE id = 'tag-c'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );

        // REPLACE can remove and recreate a tag without emitting an UPDATE trigger.
        sqlx::query(
            "INSERT OR REPLACE INTO tags (id, name, namespace) VALUES ('tag-c', 'tag-c', 'general')",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );

        sqlx::query(
            "INSERT INTO recommendation_metadata_namespaces (namespace, reason, policy_version)
             VALUES ('general', 'synthetic test policy', 'metadata-v1')",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(0)
        );
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);

        sqlx::query(
            "UPDATE recommendation_metadata_namespaces SET policy_version = 'metadata-v2'
             WHERE namespace = 'general'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );

        sqlx::query("DELETE FROM archives WHERE id = 'archive-2'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(0)
        );
    }

    #[tokio::test]
    async fn source_change_during_publish_stays_dirty_for_next_startup_retry() {
        let pool = test_pool().await;
        for tag in ["tag-a", "tag-b", "tag-c"] {
            add_tag(&pool, tag).await;
        }
        for archive in ["archive-1", "archive-2"] {
            add_archive(&pool, archive).await;
            link(&pool, archive, "tag-a").await;
            link(&pool, archive, "tag-b").await;
        }
        sqlx::query(
            "CREATE TRIGGER test_source_change_during_graph_publish
             AFTER INSERT ON tag_cooccurrence_edges
             WHEN NEW.tag_a_id = 'tag-a' AND NEW.tag_b_id = 'tag-b'
             BEGIN
                 INSERT OR IGNORE INTO archive_tags (archive_id, tag_id)
                 VALUES ('archive-1', 'tag-c'), ('archive-2', 'tag-c');
             END",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );
        let state: (i64, i64) = sqlx::query_as(
            "SELECT source_revision, built_revision FROM tag_cooccurrence_state WHERE id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(state.0 > state.1);

        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(3)
        );
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn unverified_or_old_algorithm_state_recovers_existing_graph() {
        let pool = test_pool().await;
        add_tag(&pool, "tag-a").await;
        add_tag(&pool, "tag-b").await;
        for archive in ["archive-1", "archive-2"] {
            add_archive(&pool, archive).await;
            link(&pool, archive, "tag-a").await;
            link(&pool, archive, "tag-b").await;
        }
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );
        sqlx::query("UPDATE tag_cooccurrence_state SET build_version = 'older' WHERE id = 1")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
        let edge_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tag_cooccurrence_edges")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(edge_count, 1);
    }

    #[tokio::test]
    async fn updating_an_association_key_invalidates_the_graph() {
        let pool = test_pool().await;
        for tag in ["tag-a", "tag-b", "tag-c"] {
            add_tag(&pool, tag).await;
        }
        for archive in ["archive-1", "archive-2"] {
            add_archive(&pool, archive).await;
            link(&pool, archive, "tag-a").await;
            link(&pool, archive, "tag-b").await;
        }

        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );
        sqlx::query(
            "UPDATE archive_tags SET tag_id = 'tag-c'
             WHERE archive_id = 'archive-2' AND tag_id = 'tag-b'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(0)
        );

        let state: (i64, i64) = sqlx::query_as(
            "SELECT source_revision, built_revision FROM tag_cooccurrence_state WHERE id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state.0, state.1);
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn older_migrator_can_open_newer_database_and_its_writes_remain_visible() {
        let pool = test_pool().await;
        for tag in ["tag-a", "tag-b", "tag-c"] {
            add_tag(&pool, tag).await;
        }
        for archive in ["archive-1", "archive-2"] {
            add_archive(&pool, archive).await;
            link(&pool, archive, "tag-a").await;
            link(&pool, archive, "tag-b").await;
        }
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );

        // The release migrator ignores database migrations unknown to the older binary.
        let mut older_migrator = sqlx::migrate!("./migrations/sqlite");
        older_migrator.migrations = std::borrow::Cow::Owned(
            older_migrator
                .migrations
                .iter()
                .filter(|migration| migration.version < 50)
                .cloned()
                .collect(),
        );
        older_migrator.set_ignore_missing(true);
        older_migrator.run(&pool).await.unwrap();

        // Simulate the previous binary writing only archive_tags, unaware of revision state.
        sqlx::query("INSERT INTO archive_tags (archive_id, tag_id) VALUES ('archive-1', 'tag-c'), ('archive-2', 'tag-c')")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(3)
        );
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
    }

    #[tokio::test]
    async fn failed_edge_publication_keeps_prior_graph_and_retries_after_restart() {
        let pool = test_pool().await;
        for tag in ["tag-a", "tag-b", "tag-c"] {
            add_tag(&pool, tag).await;
        }
        for archive in ["archive-1", "archive-2"] {
            add_archive(&pool, archive).await;
            link(&pool, archive, "tag-a").await;
            link(&pool, archive, "tag-b").await;
        }
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(1)
        );
        for archive in ["archive-1", "archive-2"] {
            link(&pool, archive, "tag-c").await;
        }
        sqlx::query(
            "CREATE TRIGGER test_abort_graph_publish BEFORE INSERT ON tag_cooccurrence_edges
             BEGIN SELECT RAISE(ABORT, 'synthetic publication interruption'); END",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert!(refresh_tag_cooccurrence_edges(&pool).await.is_err());
        let edge_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM tag_cooccurrence_edges")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(edge_count, 1);
        let state: (i64, i64) = sqlx::query_as(
            "SELECT source_revision, built_revision FROM tag_cooccurrence_state WHERE id = 1",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(state.0 > state.1);

        sqlx::query("DROP TRIGGER test_abort_graph_publish")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
            Some(3)
        );
        assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
    }
}
