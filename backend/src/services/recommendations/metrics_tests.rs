use super::*;
use sqlx::sqlite::SqlitePoolOptions;

async fn test_pool() -> Pool<Sqlite> {
    let pool = SqlitePoolOptions::new()
        .max_connections(1)
        .connect("sqlite::memory:")
        .await
        .unwrap();
    sqlx::raw_sql(
        "CREATE TABLE random_recommendation_sessions (
            id TEXT PRIMARY KEY, user_id TEXT NOT NULL, algorithm_variant TEXT NOT NULL,
            candidate_topics_json TEXT NOT NULL, created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
         );
         CREATE TABLE random_recommendation_items (
            session_id TEXT NOT NULL, user_id TEXT NOT NULL, position INTEGER NOT NULL,
            preference_tier TEXT NOT NULL, topics_json TEXT NOT NULL,
            visible_at DATETIME, opened_at DATETIME, effective_read_at DATETIME,
            quick_exit_at DATETIME, manual_delete_at DATETIME,
            created_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP
         );",
    )
    .execute(&pool)
    .await
    .unwrap();
    pool
}

#[tokio::test]
async fn metrics_use_the_same_visible_cohort_for_the_funnel_and_topics() {
    let pool = test_pool().await;
    sqlx::raw_sql(
        r#"INSERT INTO random_recommendation_sessions VALUES
            ('recent','user-a','sample-a','["garden","pond","cloud","bridge","forest","mountain","field"]', datetime('now','-6 days')),
            ('other','user-b','sample-b','["garden","coast"]', datetime('now')),
            ('old','user-a','sample-old','["orchard"]', datetime('now','-8 days'));
         INSERT INTO random_recommendation_items (session_id,user_id,position,preference_tier,topics_json,visible_at,opened_at,effective_read_at,quick_exit_at,manual_delete_at) VALUES
            ('recent','user-a',0,'keep','["garden"]',NULL,datetime('now','-3 minutes'),datetime('now','-2 minutes'),NULL,datetime('now','-1 minute')),
            ('recent','user-a',1,'keep','["pond"]',NULL,NULL,NULL,NULL,datetime('now')),
            ('recent','user-a',2,'unknown','["cloud"]',NULL,datetime('now'),datetime('now'),NULL,NULL),
            ('recent','user-a',3,'unknown','["mountain"]',NULL,datetime('now'),datetime('now'),datetime('now'),datetime('now')),
            ('recent','user-a',4,'unknown','["bridge"]',datetime('now'),datetime('now'),NULL,datetime('now'),NULL),
            ('recent','user-a',5,'unknown','["field"]',NULL,NULL,NULL,NULL,datetime('now')),
            ('recent','user-a',6,'keep','["forest"]',datetime('now'),NULL,datetime('now'),datetime('now'),NULL),
            ('recent','user-a',7,'keep','[]',NULL,datetime('now'),NULL,NULL,NULL),
            ('other','user-b',0,'keep','["garden","coast"]',NULL,datetime('now'),NULL,NULL,NULL),
            ('recent','user-b',0,'keep','["coast"]',NULL,datetime('now'),NULL,NULL,NULL),
            ('old','user-a',0,'keep','["orchard"]',NULL,datetime('now'),NULL,NULL,NULL);"#,
    )
    .execute(&pool)
    .await
    .unwrap();
    let service = RandomMetricsService::new(pool);
    let personal = service.metrics("user-a", false, 7).await.unwrap();
    let overall = &personal.overall;
    assert_eq!(overall.served, 8);
    assert_eq!(overall.visible, 5);
    assert_eq!(overall.opened, 3);
    assert_eq!(overall.effective_reads, 2);
    assert_eq!(overall.quick_exits, 1);
    assert_eq!(overall.visible_manual_deletes, 2);
    assert_eq!(overall.manual_deletes_before_open, 2);
    assert_eq!(overall.manual_deletes_after_effective_read, 1);
    assert_eq!(overall.effective_reads_not_deleted, 1);
    assert_eq!(overall.opened_without_visibility, 2);
    assert_eq!(overall.manual_deletes_without_visibility, 2);
    assert_eq!(overall.effective_read_rate, Some(2.0 / 3.0));
    assert_eq!(overall.manual_deletes_per_100_visible, Some(40.0));
    assert_eq!(personal.preferred.opened, 1);
    assert_eq!(personal.preferred.effective_read_rate, Some(1.0));
    assert_eq!(personal.exploration.visible, 2);
    assert_eq!(personal.exploration.effective_read_rate, Some(0.5));
    assert_eq!(personal.exploration.visible_manual_deletes, 0);
    assert_eq!(personal.exploration.manual_deletes_before_open, 1);
    assert_eq!(personal.topics.candidate_topic_count, 7);
    assert_eq!(personal.topics.visible_topic_count, 5);
    assert_eq!(personal.topics.exploration_topic_count, 2);
    assert_eq!(personal.topics.visibility_coverage, Some(5.0 / 7.0));
    assert_eq!(personal.topics.exploration_coverage, Some(2.0 / 7.0));
    assert_eq!(personal.by_algorithm.len(), 1);
    assert_eq!(personal.by_algorithm[0].algorithm_variant, "sample-a");
    assert_eq!(personal.by_algorithm[0].overall.visible, 5);

    let admin = service.metrics("user-a", true, 7).await.unwrap();
    assert_eq!(admin.overall.served, 9);
    assert_eq!(admin.overall.visible, 6);
    assert_eq!(admin.overall.opened, 4);
    assert_eq!(admin.overall.effective_read_rate, Some(0.5));
    assert_eq!(admin.topics.candidate_topic_count, 8);
    assert_eq!(admin.topics.visible_topic_count, 6);
    assert_eq!(admin.topics.exploration_topic_count, 2);
    assert_eq!(admin.by_algorithm.len(), 2);
    assert_eq!(admin.by_algorithm[1].algorithm_variant, "sample-b");
    assert_eq!(admin.by_algorithm[1].overall.effective_read_rate, Some(0.0));
    assert_eq!(admin.by_algorithm[1].topics.visible_topic_count, 2);
}

#[tokio::test]
async fn no_visible_samples_keep_rates_null_without_hiding_negative_feedback() {
    let pool = test_pool().await;
    sqlx::raw_sql(
        "INSERT INTO random_recommendation_sessions VALUES ('session','user-a','sample','[]',datetime('now'));
         INSERT INTO random_recommendation_items (session_id,user_id,position,preference_tier,topics_json,manual_delete_at)
         VALUES ('session','user-a',3,'unknown','[]',datetime('now'));",
    )
    .execute(&pool)
    .await
    .unwrap();
    let service = RandomMetricsService::new(pool);
    let metrics = service.metrics("user-a", false, 1).await.unwrap();
    assert_eq!(metrics.days, 7);
    assert_eq!(metrics.overall.served, 1);
    assert_eq!(metrics.overall.visible, 0);
    assert_eq!(metrics.overall.visible_manual_deletes, 0);
    assert_eq!(metrics.overall.manual_deletes_before_open, 1);
    assert_eq!(metrics.overall.manual_deletes_without_visibility, 1);
    assert_eq!(metrics.overall.effective_read_rate, None);
    assert_eq!(metrics.overall.manual_deletes_per_100_visible, None);
    assert_eq!(metrics.topics.visibility_coverage, None);
    assert_eq!(metrics.topics.exploration_coverage, None);
    let json = serde_json::to_value(metrics).unwrap();
    let overall = json["overall"].as_object().unwrap();
    assert_eq!(
        overall.get("effectiveReadRate"),
        Some(&serde_json::Value::Null)
    );
    assert_eq!(
        overall.get("manualDeletesPer100Visible"),
        Some(&serde_json::Value::Null)
    );
    assert!(!overall.contains_key("exposed"));
    assert!(!overall.contains_key("manualDeletesPer100Opens"));
}
