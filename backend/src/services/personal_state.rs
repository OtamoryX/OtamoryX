use anyhow::Result;
use serde::{Deserialize, Serialize};
use sqlx::{Pool, Row, Sqlite};

use crate::models::{Archive, TagModel};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::archive::query::{
        ArchiveFilters, ArchiveQueryService, PaginationParams, QueryOptions,
    };

    async fn fixture(before_migration: bool) -> Pool<Sqlite> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        let mut migrator = sqlx::migrate!("./migrations/sqlite");
        if before_migration {
            migrator.migrations = migrator
                .migrations
                .iter()
                .filter(|migration| migration.version < 48)
                .cloned()
                .collect::<Vec<_>>()
                .into();
        }
        migrator.run(&pool).await.unwrap();
        sqlx::raw_sql("INSERT INTO users (id, username, password_hash, api_key) VALUES ('u1', 'reader-one', 'fixture', 'key-one'), ('u2', 'reader-two', 'fixture', 'key-two');
            INSERT INTO archives (id, title, path, file_hash, file_size, page_count) VALUES ('a1', 'Sample one', '/allowed/a.cbz', 'hash-one', 10, 10), ('a2', 'Sample two', '/hidden/b.cbz', 'hash-two', 10, 10);").execute(&pool).await.unwrap();
        pool
    }

    async fn archives(pool: &Pool<Sqlite>, user_id: Option<&str>, tags: &[&str]) -> Vec<Archive> {
        ArchiveQueryService::new(pool.clone())
            .query_archives(
                ArchiveFilters {
                    tags: Some(tags.iter().map(|tag| tag.to_string()).collect()),
                    ..Default::default()
                },
                PaginationParams {
                    page_numb: 1,
                    page_size: 20,
                    sort_by: None,
                    sort_order: None,
                },
                QueryOptions {
                    user_id: user_id.map(str::to_string),
                    include_tags: true,
                    ..Default::default()
                },
            )
            .await
            .unwrap()
            .data
    }

    fn request(liked: bool, version: Option<i64>) -> SetLikeRequest {
        SetLikeRequest {
            liked,
            expected_version: version,
        }
    }

    #[tokio::test]
    async fn personal_state_two_users_idempotency_versions_and_atomic_queue() {
        let pool = fixture(false).await;
        assert_eq!(
            set_liked(&pool, "u1", "a1", &request(true, Some(0)))
                .await
                .unwrap(),
            LikeState {
                liked: true,
                version: 1
            }
        );
        assert_eq!(
            set_liked(&pool, "u1", "a1", &request(true, Some(1)))
                .await
                .unwrap()
                .version,
            1
        );
        assert!(matches!(
            set_liked(&pool, "u1", "a1", &request(false, Some(0))).await,
            Err(SetLikeError::Conflict)
        ));
        assert!(load_liked_archive_ids(&pool, "u2")
            .await
            .unwrap()
            .is_empty());
        assert_eq!(load_liked_archive_ids(&pool, "u1").await.unwrap(), ["a1"]);
        clear_new(&pool, "u1", "a1").await.unwrap();
        clear_new(&pool, "u1", "a1").await.unwrap();
        assert_eq!(
            archives(&pool, Some("u1"), &["personal:new"]).await.len(),
            1
        );
        assert_eq!(
            archives(&pool, Some("u2"), &["personal:new"]).await.len(),
            2
        );
        assert_eq!(
            archives(&pool, Some("u1"), &["personal:liked"]).await.len(),
            1
        );
        assert!(archives(&pool, Some("u2"), &["personal:liked"])
            .await
            .is_empty());
        assert!(archives(&pool, None, &["personal:new"]).await.is_empty());
        assert!(archives(&pool, None, &[])
            .await
            .iter()
            .all(|archive| archive.tags.iter().all(|tag| tag.namespace != "personal")));
        let u1 = archives(&pool, Some("u1"), &[]).await;
        let a1 = u1.iter().find(|archive| archive.id == "a1").unwrap();
        assert_eq!(
            a1.tags
                .iter()
                .filter(|tag| tag.namespace == "personal")
                .map(|tag| tag.name.as_str())
                .collect::<Vec<_>>(),
            ["liked"]
        );
        assert_eq!(
            set_liked(&pool, "u1", "a1", &request(false, Some(2)))
                .await
                .unwrap()
                .version,
            3
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_behavior_events")
                .fetch_one(&pool)
                .await
                .unwrap(),
            2
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM preference_learning_events")
                .fetch_one(&pool)
                .await
                .unwrap(),
            2
        );
        // A failed durable queue insert rolls state and event back, not merely the queue.
        sqlx::raw_sql("CREATE TRIGGER fail_like_queue BEFORE INSERT ON preference_learning_events BEGIN SELECT RAISE(ABORT, 'fixture failure'); END;").execute(&pool).await.unwrap();
        assert!(set_liked(&pool, "u2", "a2", &request(true, None))
            .await
            .is_err());
        assert!(load_liked_archive_ids(&pool, "u2")
            .await
            .unwrap()
            .is_empty());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM user_behavior_events")
                .fetch_one(&pool)
                .await
                .unwrap(),
            2
        );
    }

    #[tokio::test]
    async fn migration_rewrites_custom_personal_filters_and_cleans_dependent_rows() {
        let pool = fixture(true).await;
        sqlx::raw_sql(
            "INSERT INTO tags(id,name,namespace) VALUES ('custom-new','new','personal'), ('custom-fav','favorite','personal');
             INSERT INTO archive_tags(archive_id,tag_id) VALUES ('a1','custom-new'), ('a1','custom-fav');
             INSERT INTO tag_localizations(tag_id,locale,name,status) VALUES ('new-tag-id','zh-Hans','旧新标签','completed');
             INSERT INTO tag_cooccurrence_edges(tag_a_id,tag_b_id,coarchive_count,tag_a_archive_count,tag_b_archive_count,jaccard,algorithm_version)
               VALUES ('custom-new','new-tag-id',2,2,2,1.0,'fixture');
             INSERT INTO categories(id,name,category_type,search_criteria) VALUES
               ('custom-new-cat','Custom new','dynamic','{\"tags\":[\"personal:new\"]}'),
               ('custom-fav-cat','Custom favorite','dynamic','{\"tags\":[\"personal:favorite\"]}'),
               ('stale-cat','Stale personal','dynamic','{\"tags\":[\"personal:missing\"]}');",
        )
        .execute(&pool)
        .await
        .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();

        let new_namespace: String =
            sqlx::query_scalar("SELECT namespace FROM tags WHERE id='custom-new'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(new_namespace, "legacy-personal");
        let favorite_namespace: String =
            sqlx::query_scalar("SELECT namespace FROM tags WHERE id='custom-fav'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(favorite_namespace, "legacy-personal");
        for (category, expected) in [
            ("custom-new-cat", "legacy-personal:new"),
            ("custom-fav-cat", "legacy-personal:favorite"),
            ("stale-cat", "removed-personal:missing"),
        ] {
            let saved: String =
                sqlx::query_scalar("SELECT search_criteria FROM categories WHERE id = ?")
                    .bind(category)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
            assert_eq!(saved["tags"][0], expected, "{category}");
        }
        assert_eq!(
            archives(&pool, None, &["legacy-personal:new"])
                .await
                .iter()
                .map(|archive| archive.id.as_str())
                .collect::<Vec<_>>(),
            ["a1"]
        );
        assert!(archives(&pool, None, &["removed-personal:missing"])
            .await
            .is_empty());
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM tag_localizations WHERE tag_id = 'new-tag-id'"
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
            0
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM tag_cooccurrence_edges WHERE tag_a_id = 'new-tag-id' OR tag_b_id = 'new-tag-id'"
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
            0
        );
        let violations: Vec<(String, i64, String, i64)> =
            sqlx::query_as("PRAGMA foreign_key_check")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert!(violations.is_empty(), "{violations:?}");
    }

    #[tokio::test]
    async fn personal_state_migration_uses_user_progress_not_global_tag_absence() {
        let pool = fixture(true).await;
        sqlx::raw_sql("DELETE FROM archive_tags; INSERT INTO archive_tags (archive_id, tag_id) VALUES ('a2', 'new-tag-id');
            INSERT INTO reading_progress (id, user_id, archive_id, current_page, total_pages) VALUES ('p1', 'u1', 'a1', 2, 10), ('p2', 'u2', 'a1', 1, 10);").execute(&pool).await.unwrap();
        sqlx::raw_sql("INSERT INTO tags (id,name,namespace) VALUES ('custom-note','sample','personal'), ('collision','sample','legacy-personal'); INSERT INTO archive_tags VALUES ('a1','custom-note');").execute(&pool).await.unwrap();
        sqlx::query("INSERT INTO categories (id, name, category_type, search_criteria) VALUES ('new-category', 'New books', 'dynamic', ?)")
            .bind(r#"{"tags":["system:new","general:sample"],"query":"system:new"}"#).execute(&pool).await.unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        let saved: String =
            sqlx::query_scalar("SELECT search_criteria FROM categories WHERE id = 'new-category'")
                .fetch_one(&pool)
                .await
                .unwrap();
        let saved: serde_json::Value = serde_json::from_str(&saved).unwrap();
        assert_eq!(
            saved["tags"],
            serde_json::json!(["personal:new", "general:sample"])
        );
        assert_eq!(saved["query"], "system:new");
        assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT namespace FROM tags WHERE id='custom-note'")
                .fetch_one(&pool)
                .await
                .unwrap(),
            "legacy-personal:custom-note"
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM archive_tags WHERE archive_id='a1' AND tag_id='custom-note'"
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
            1
        );
        assert_eq!(
            archives(&pool, Some("u1"), &["personal:new"])
                .await
                .iter()
                .map(|archive| archive.id.as_str())
                .collect::<Vec<_>>(),
            ["a2"]
        );
        assert_eq!(
            archives(&pool, Some("u2"), &["personal:new"]).await.len(),
            2
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT COUNT(*) FROM tags WHERE namespace = 'system' AND name = 'new'"
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
            0
        );
        sqlx::query("UPDATE reading_progress SET current_page = 1 WHERE id = 'p1'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            archives(&pool, Some("u1"), &["personal:new"]).await.len(),
            1
        );
        sqlx::query("UPDATE reading_progress SET current_page = 3 WHERE id = 'p2'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            archives(&pool, Some("u2"), &["personal:new"]).await.len(),
            1
        );
        assert!(sqlx::query(
            "INSERT INTO tags (id, name, namespace) VALUES ('bad', 'liked', 'personal')"
        )
        .execute(&pool)
        .await
        .is_err());
        assert!(sqlx::query(
            "INSERT INTO tags (id, name, namespace) VALUES ('old', 'new', 'system')"
        )
        .execute(&pool)
        .await
        .is_err());
    }

    #[tokio::test]
    async fn personal_state_like_handler_uses_actor_and_authorizes_before_mutation() {
        use axum::{
            extract::{Extension, Path, State},
            http::StatusCode,
            Json,
        };
        let pool = fixture(false).await;
        sqlx::query(
            "INSERT INTO user_paths (id, user_id, path) VALUES ('path1', 'u1', '/allowed')",
        )
        .execute(&pool)
        .await
        .unwrap();
        let auth = crate::middleware::auth::AuthInfo {
            user_id: "u1".into(),
            role: "user".into(),
        };
        assert_eq!(
            crate::handlers::archives::set_archive_like(
                State(pool.clone()),
                Path("a2".into()),
                Extension(auth.clone()),
                Json(request(true, None))
            )
            .await
            .unwrap_err(),
            StatusCode::FORBIDDEN
        );
        crate::handlers::archives::set_archive_like(
            State(pool.clone()),
            Path("a1".into()),
            Extension(auth),
            Json(request(true, None)),
        )
        .await
        .unwrap();
        assert_eq!(load_liked_archive_ids(&pool, "u1").await.unwrap(), ["a1"]);
        assert!(load_liked_archive_ids(&pool, "u2")
            .await
            .unwrap()
            .is_empty());
        assert!(serde_json::from_value::<SetLikeRequest>(
            serde_json::json!({"liked": false, "userId":"u2"})
        )
        .is_err());
    }
}

pub const NEW_TAG_ID: &str = "personal-new";
pub const LIKED_TAG_ID: &str = "personal-liked";

/// Reserved state identities may never be persisted as shared content tags.
pub fn is_personal_content_tag(namespace: &str, name: &str) -> bool {
    namespace.trim().eq_ignore_ascii_case("personal")
        || (namespace.trim().eq_ignore_ascii_case("system")
            && name.trim().eq_ignore_ascii_case("new"))
}

pub fn personal_tags() -> [TagModel; 2] {
    [
        TagModel {
            id: NEW_TAG_ID.into(),
            name: "new".into(),
            namespace: "personal".into(),
            localized_name: Some("新入库".into()),
        },
        TagModel {
            id: LIKED_TAG_ID.into(),
            name: "liked".into(),
            namespace: "personal".into(),
            localized_name: Some("喜欢".into()),
        },
    ]
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SetLikeRequest {
    pub liked: bool,
    pub expected_version: Option<i64>,
}

#[derive(Debug, Serialize, PartialEq)]
pub struct LikeState {
    pub liked: bool,
    pub version: i64,
}

#[derive(Debug, thiserror::Error)]
pub enum SetLikeError {
    #[error("personal state version conflict")]
    Conflict,
    #[error(transparent)]
    Database(#[from] sqlx::Error),
}

pub async fn load_liked_archive_ids(pool: &Pool<Sqlite>, user_id: &str) -> Result<Vec<String>> {
    Ok(sqlx::query_scalar("SELECT archive_id FROM user_archive_states WHERE user_id = ? AND liked = 1 ORDER BY archive_id")
        .bind(user_id).fetch_all(pool).await?)
}

/// Caller authorizes archive access first. The write lock is acquired before reading state,
/// serializing concurrent toggles without a read-to-write upgrade race.
pub async fn set_liked(
    pool: &Pool<Sqlite>,
    user_id: &str,
    archive_id: &str,
    request: &SetLikeRequest,
) -> Result<LikeState, SetLikeError> {
    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO user_archive_states (user_id, archive_id) VALUES (?, ?) ON CONFLICT(user_id, archive_id) DO NOTHING")
        .bind(user_id).bind(archive_id).execute(&mut *tx).await?;
    let row = sqlx::query(
        "SELECT liked, version FROM user_archive_states WHERE user_id = ? AND archive_id = ?",
    )
    .bind(user_id)
    .bind(archive_id)
    .fetch_one(&mut *tx)
    .await?;
    let mut state = LikeState {
        liked: row.get::<i64, _>("liked") != 0,
        version: row.get("version"),
    };
    if request
        .expected_version
        .is_some_and(|version| version != state.version)
    {
        return Err(SetLikeError::Conflict);
    }
    let changed = state.liked != request.liked;
    if changed {
        sqlx::query("UPDATE user_archive_states SET liked = ?, version = version + 1, updated_at = CURRENT_TIMESTAMP WHERE user_id = ? AND archive_id = ?")
            .bind(request.liked).bind(user_id).bind(archive_id).execute(&mut *tx).await?;
        state.liked = request.liked;
        state.version += 1;
        enqueue_like_change(
            &mut tx,
            user_id,
            archive_id,
            state.liked,
            state.version,
            "user",
        )
        .await?;
    }
    tx.commit().await?;
    if changed {
        crate::services::preferences::learning::notify_preference_learning_worker();
    }
    Ok(state)
}

pub(crate) async fn enqueue_like_change(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    user_id: &str,
    archive_id: &str,
    liked: bool,
    version: i64,
    source: &str,
) -> Result<(), sqlx::Error> {
    let event_id = uuid::Uuid::new_v4().to_string();
    let event_key = if source == "user" {
        format!("personal-like:{archive_id}:{version}")
    } else {
        format!("personal-like:{archive_id}:{version}:{source}:{event_id}")
    };
    let event_type = if liked { "like" } else { "unlike" };
    let metadata =
        serde_json::json!({"liked": liked, "version": version, "source": source}).to_string();
    sqlx::query("INSERT INTO user_behavior_events (id, user_id, archive_id, event_type, event_key, metadata_json, occurred_at, created_at) VALUES (?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)")
        .bind(&event_id).bind(user_id).bind(archive_id).bind(event_type).bind(event_key).bind(metadata).execute(&mut **tx).await?;
    sqlx::query(
        "INSERT INTO preference_learning_events (id, behavior_event_id, user_id) VALUES (?, ?, ?)",
    )
    .bind(uuid::Uuid::new_v4().to_string())
    .bind(event_id)
    .bind(user_id)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Trash/version operations refresh learned state without counting another explicit click.
pub(crate) async fn enqueue_archive_state_refresh(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    archive_id: &str,
    restoring: bool,
) -> Result<(), sqlx::Error> {
    let exists: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'user_archive_states'",
    )
    .fetch_one(&mut **tx)
    .await?;
    if exists == 0 {
        return Ok(());
    }
    let states = sqlx::query(
        "SELECT user_id, version FROM user_archive_states WHERE archive_id = ? AND liked = 1",
    )
    .bind(archive_id)
    .fetch_all(&mut **tx)
    .await?;
    for row in states {
        enqueue_like_change(
            tx,
            row.get("user_id"),
            archive_id,
            restoring,
            row.get("version"),
            if restoring {
                "archive_restore"
            } else {
                "archive_delete"
            },
        )
        .await?;
    }
    Ok(())
}

pub async fn clear_new(pool: &Pool<Sqlite>, user_id: &str, archive_id: &str) -> Result<()> {
    sqlx::query("INSERT INTO user_archive_states (user_id, archive_id, new_cleared, version) VALUES (?, ?, 1, 1) ON CONFLICT(user_id, archive_id) DO UPDATE SET new_cleared = 1, version = user_archive_states.version + 1, updated_at = CURRENT_TIMESTAMP WHERE user_archive_states.new_cleared = 0")
        .bind(user_id).bind(archive_id).execute(pool).await?;
    Ok(())
}

/// Only authenticated presentation paths call this. Internal/no-user queries never infer state.
pub async fn hydrate_archive_tags(
    pool: &Pool<Sqlite>,
    user_id: &str,
    archives: &mut [Archive],
) -> Result<()> {
    let mut refs = archives.iter_mut().collect::<Vec<_>>();
    hydrate_archive_refs(pool, user_id, &mut refs).await
}

pub async fn hydrate_archive_refs(
    pool: &Pool<Sqlite>,
    user_id: &str,
    archives: &mut [&mut Archive],
) -> Result<()> {
    if archives.is_empty() {
        return Ok(());
    }
    let ids = archives
        .iter()
        .map(|archive| &archive.id)
        .collect::<Vec<_>>();
    let states = sqlx::query("SELECT archive_id, liked, new_cleared FROM user_archive_states WHERE user_id = ? AND archive_id IN (SELECT value FROM json_each(?))")
        .bind(user_id).bind(serde_json::to_string(&ids)?).fetch_all(pool).await?;
    let states = states
        .into_iter()
        .map(|row| {
            (
                row.get::<String, _>("archive_id"),
                (
                    row.get::<i64, _>("liked") != 0,
                    row.get::<i64, _>("new_cleared") != 0,
                ),
            )
        })
        .collect::<std::collections::HashMap<_, _>>();
    let [new_tag, liked_tag] = personal_tags();
    for archive in archives {
        archive
            .tags
            .retain(|tag| !is_personal_content_tag(&tag.namespace, &tag.name));
        let (liked, cleared) = states.get(&archive.id).copied().unwrap_or_default();
        if !cleared {
            archive.tags.push(new_tag.clone());
        }
        if liked {
            archive.tags.push(liked_tag.clone());
        }
    }
    Ok(())
}
