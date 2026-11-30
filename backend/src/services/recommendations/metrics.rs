use super::service::VISIBLE_EXPOSURE_SLOTS;
use anyhow::{Context, Result};
use chrono::{Duration, Utc};
use serde::Serialize;
use sqlx::{Pool, Row, Sqlite, SqliteConnection};
use std::collections::{BTreeMap, HashSet};

fn visible_item_condition() -> String {
    format!(
        "(i.visible_at IS NOT NULL OR (i.position >= 0 AND i.position < {VISIBLE_EXPOSURE_SLOTS}))"
    )
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RandomRecommendationMetric {
    pub served: i64,
    pub visible: i64,
    // Rates use the visible cohort; effective reads and quick exits also require an
    // attributed open. Missing visibility is diagnostic, never backfilled.
    pub opened: i64,
    #[serde(rename = "effectiveReads")]
    pub effective_reads: i64,
    #[serde(rename = "quickExits")]
    pub quick_exits: i64,
    #[serde(rename = "visibleManualDeletes")]
    pub visible_manual_deletes: i64,
    // Keep pre-open deletions of served cards as negative feedback even without a visibility report.
    #[serde(rename = "manualDeletesBeforeOpen")]
    pub manual_deletes_before_open: i64,
    #[serde(rename = "manualDeletesAfterEffectiveRead")]
    pub manual_deletes_after_effective_read: i64,
    #[serde(rename = "effectiveReadsNotDeleted")]
    pub effective_reads_not_deleted: i64,
    #[serde(rename = "openedWithoutVisibility")]
    pub opened_without_visibility: i64,
    #[serde(rename = "manualDeletesWithoutVisibility")]
    pub manual_deletes_without_visibility: i64,
    #[serde(rename = "effectiveReadRate")]
    pub effective_read_rate: Option<f64>,
    #[serde(rename = "manualDeletesPer100Visible")]
    pub manual_deletes_per_100_visible: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RandomRecommendationTopicCoverage {
    #[serde(rename = "candidateTopicCount")]
    pub candidate_topic_count: i64,
    #[serde(rename = "visibleTopicCount")]
    pub visible_topic_count: i64,
    #[serde(rename = "explorationTopicCount")]
    pub exploration_topic_count: i64,
    #[serde(rename = "visibilityCoverage")]
    pub visibility_coverage: Option<f64>,
    #[serde(rename = "explorationCoverage")]
    pub exploration_coverage: Option<f64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RandomRecommendationAlgorithmMetrics {
    #[serde(rename = "algorithmVariant")]
    pub algorithm_variant: String,
    pub overall: RandomRecommendationMetric,
    pub preferred: RandomRecommendationMetric,
    pub exploration: RandomRecommendationMetric,
    pub topics: RandomRecommendationTopicCoverage,
}

#[derive(Debug, Clone, Serialize)]
pub struct RandomRecommendationMetrics {
    pub days: i64,
    pub overall: RandomRecommendationMetric,
    pub preferred: RandomRecommendationMetric,
    pub exploration: RandomRecommendationMetric,
    pub topics: RandomRecommendationTopicCoverage,
    #[serde(rename = "byAlgorithm")]
    pub by_algorithm: Vec<RandomRecommendationAlgorithmMetrics>,
}

#[derive(Clone)]
pub struct RandomMetricsService {
    pool: Pool<Sqlite>,
}

impl RandomMetricsService {
    pub fn new(pool: Pool<Sqlite>) -> Self {
        Self { pool }
    }

    pub async fn metrics(
        &self,
        user_id: &str,
        admin: bool,
        days: i64,
    ) -> Result<RandomRecommendationMetrics> {
        let days = days.clamp(7, 90);
        let since = (Utc::now() - Duration::days(days))
            .format("%Y-%m-%d %H:%M:%S")
            .to_string();
        let scope = if admin { "1=1" } else { "s.user_id = ?" };
        let visible = visible_item_condition();
        let sql = format!(
            "WITH cohort AS (
                SELECT s.algorithm_variant, i.preference_tier, {visible} AS visible,
                    i.opened_at, i.effective_read_at, i.quick_exit_at, i.manual_delete_at
                FROM random_recommendation_items i
                JOIN random_recommendation_sessions s ON s.id = i.session_id AND s.user_id = i.user_id
                WHERE {scope} AND s.created_at >= ?
             )
             SELECT algorithm_variant, preference_tier, COUNT(*) AS served,
                COUNT(*) FILTER (WHERE visible) AS visible,
                COUNT(*) FILTER (WHERE visible AND opened_at IS NOT NULL) AS opened,
                COUNT(*) FILTER (WHERE visible AND opened_at IS NOT NULL AND effective_read_at IS NOT NULL) AS effective_reads,
                COUNT(*) FILTER (WHERE visible AND opened_at IS NOT NULL AND quick_exit_at IS NOT NULL) AS quick_exits,
                COUNT(*) FILTER (WHERE visible AND manual_delete_at IS NOT NULL) AS visible_manual_deletes,
                COUNT(*) FILTER (WHERE manual_delete_at IS NOT NULL AND (
                    opened_at IS NULL OR julianday(manual_delete_at) < julianday(opened_at)
                )) AS manual_deletes_before_open,
                COUNT(*) FILTER (WHERE visible AND opened_at IS NOT NULL
                    AND julianday(manual_delete_at) >= julianday(effective_read_at)
                    AND julianday(manual_delete_at) >= julianday(opened_at)
                ) AS manual_deletes_after_effective_read,
                COUNT(*) FILTER (WHERE visible AND opened_at IS NOT NULL AND effective_read_at IS NOT NULL
                    AND manual_delete_at IS NULL
                ) AS effective_reads_not_deleted,
                COUNT(*) FILTER (WHERE NOT visible AND opened_at IS NOT NULL) AS opened_without_visibility,
                COUNT(*) FILTER (WHERE NOT visible AND manual_delete_at IS NOT NULL) AS manual_deletes_without_visibility
             FROM cohort
             GROUP BY algorithm_variant, preference_tier"
        );
        let mut request = sqlx::query(&sql);
        if !admin {
            request = request.bind(user_id);
        }
        let mut snapshot = self
            .pool
            .begin()
            .await
            .context("failed to begin recommendation metrics snapshot")?;
        let rows = request
            .bind(&since)
            .fetch_all(&mut *snapshot)
            .await
            .context("failed to query random recommendation metrics")?;
        let mut topic_coverage = self
            .topic_coverage(&mut snapshot, user_id, admin, &since)
            .await?;
        snapshot.commit().await?;

        let mut overall = RandomRecommendationMetric::default();
        let mut preferred = RandomRecommendationMetric::default();
        let mut exploration = RandomRecommendationMetric::default();
        let mut variants: BTreeMap<String, MetricBreakdown> = BTreeMap::new();
        for row in rows {
            let metric = RandomRecommendationMetric {
                served: row.get("served"),
                visible: row.get("visible"),
                opened: row.get("opened"),
                effective_reads: row.get("effective_reads"),
                quick_exits: row.get("quick_exits"),
                visible_manual_deletes: row.get("visible_manual_deletes"),
                manual_deletes_before_open: row.get("manual_deletes_before_open"),
                manual_deletes_after_effective_read: row.get("manual_deletes_after_effective_read"),
                effective_reads_not_deleted: row.get("effective_reads_not_deleted"),
                opened_without_visibility: row.get("opened_without_visibility"),
                manual_deletes_without_visibility: row.get("manual_deletes_without_visibility"),
                effective_read_rate: None,
                manual_deletes_per_100_visible: None,
            };
            let variant: String = row.get("algorithm_variant");
            let variant_metrics = variants.entry(variant).or_default();
            add_metric(&mut overall, &metric);
            add_metric(&mut variant_metrics.overall, &metric);
            if row.get::<String, _>("preference_tier") == "unknown" {
                add_metric(&mut exploration, &metric);
                add_metric(&mut variant_metrics.exploration, &metric);
            } else {
                add_metric(&mut preferred, &metric);
                add_metric(&mut variant_metrics.preferred, &metric);
            }
        }
        finalize_metric(&mut overall);
        finalize_metric(&mut preferred);
        finalize_metric(&mut exploration);

        let mut by_algorithm = Vec::with_capacity(variants.len());
        for (algorithm_variant, mut metric) in variants {
            finalize_metric(&mut metric.overall);
            finalize_metric(&mut metric.preferred);
            finalize_metric(&mut metric.exploration);
            by_algorithm.push(RandomRecommendationAlgorithmMetrics {
                topics: topic_coverage
                    .by_algorithm
                    .remove(&algorithm_variant)
                    .unwrap_or_default(),
                algorithm_variant,
                overall: metric.overall,
                preferred: metric.preferred,
                exploration: metric.exploration,
            });
        }
        for (algorithm_variant, topics) in topic_coverage.by_algorithm {
            by_algorithm.push(RandomRecommendationAlgorithmMetrics {
                algorithm_variant,
                overall: RandomRecommendationMetric::default(),
                preferred: RandomRecommendationMetric::default(),
                exploration: RandomRecommendationMetric::default(),
                topics,
            });
        }
        Ok(RandomRecommendationMetrics {
            days,
            overall,
            preferred,
            exploration,
            topics: topic_coverage.overall,
            by_algorithm,
        })
    }

    async fn topic_coverage(
        &self,
        connection: &mut SqliteConnection,
        user_id: &str,
        admin: bool,
        since: &str,
    ) -> Result<TopicCoverage> {
        let scope = if admin { "1=1" } else { "s.user_id = ?" };
        let session_sql = format!(
            "SELECT s.algorithm_variant, s.candidate_topics_json
             FROM random_recommendation_sessions s
             WHERE {scope} AND s.created_at >= ?"
        );
        let mut session_request = sqlx::query(&session_sql);
        if !admin {
            session_request = session_request.bind(user_id);
        }
        let session_rows = session_request
            .bind(since)
            .fetch_all(&mut *connection)
            .await
            .context("failed to query random recommendation topic sessions")?;

        let visible = visible_item_condition();
        let item_sql = format!(
            "SELECT s.algorithm_variant, i.topics_json, i.preference_tier
             FROM random_recommendation_items i
             JOIN random_recommendation_sessions s ON s.id=i.session_id AND s.user_id=i.user_id
             WHERE {scope} AND s.created_at >= ? AND {visible}"
        );
        let mut item_request = sqlx::query(&item_sql);
        if !admin {
            item_request = item_request.bind(user_id);
        }
        let item_rows = item_request
            .bind(since)
            .fetch_all(&mut *connection)
            .await
            .context("failed to query random recommendation visible topics")?;

        let mut topic_sets: BTreeMap<String, TopicSets> = BTreeMap::new();
        for row in session_rows {
            let variant: String = row.get("algorithm_variant");
            topic_sets
                .entry(variant)
                .or_default()
                .candidate
                .extend(parse_topics(row.get::<String, _>("candidate_topics_json")));
        }
        for row in item_rows {
            let variant: String = row.get("algorithm_variant");
            let values = topic_sets.entry(variant).or_default();
            let topics = parse_topics(row.get::<String, _>("topics_json"));
            values.visible.extend(topics.iter().cloned());
            if row.get::<String, _>("preference_tier") == "unknown" {
                values.exploration.extend(topics);
            }
        }
        let mut overall_sets = TopicSets::default();
        let mut by_algorithm = BTreeMap::new();
        for (variant, sets) in topic_sets {
            overall_sets
                .candidate
                .extend(sets.candidate.iter().cloned());
            overall_sets.visible.extend(sets.visible.iter().cloned());
            overall_sets
                .exploration
                .extend(sets.exploration.iter().cloned());
            by_algorithm.insert(variant, coverage_metric(&sets));
        }
        Ok(TopicCoverage {
            overall: coverage_metric(&overall_sets),
            by_algorithm,
        })
    }

    pub async fn purge_expired(&self, limit: i64) -> Result<u64> {
        let result = sqlx::query("DELETE FROM random_recommendation_sessions WHERE id IN (SELECT id FROM random_recommendation_sessions WHERE expires_at < CURRENT_TIMESTAMP ORDER BY expires_at LIMIT ?)")
            .bind(limit.clamp(1, 10_000)).execute(&self.pool).await?;
        Ok(result.rows_affected())
    }
}

#[derive(Default)]
struct MetricBreakdown {
    overall: RandomRecommendationMetric,
    preferred: RandomRecommendationMetric,
    exploration: RandomRecommendationMetric,
}

#[derive(Default)]
struct TopicSets {
    candidate: HashSet<String>,
    visible: HashSet<String>,
    exploration: HashSet<String>,
}

struct TopicCoverage {
    overall: RandomRecommendationTopicCoverage,
    by_algorithm: BTreeMap<String, RandomRecommendationTopicCoverage>,
}

fn coverage_metric(sets: &TopicSets) -> RandomRecommendationTopicCoverage {
    let candidate_topic_count = sets.candidate.len() as i64;
    let visible_topic_count = sets.visible.len() as i64;
    let exploration_topic_count = sets.exploration.len() as i64;
    RandomRecommendationTopicCoverage {
        candidate_topic_count,
        visible_topic_count,
        exploration_topic_count,
        visibility_coverage: coverage_ratio(visible_topic_count, candidate_topic_count),
        exploration_coverage: coverage_ratio(exploration_topic_count, candidate_topic_count),
    }
}

fn coverage_ratio(numerator: i64, denominator: i64) -> Option<f64> {
    if denominator == 0 {
        None
    } else {
        Some(numerator as f64 / denominator as f64)
    }
}

fn parse_topics(value: String) -> Vec<String> {
    serde_json::from_str::<Vec<String>>(&value).unwrap_or_default()
}

fn add_metric(target: &mut RandomRecommendationMetric, source: &RandomRecommendationMetric) {
    target.served += source.served;
    target.visible += source.visible;
    target.opened += source.opened;
    target.effective_reads += source.effective_reads;
    target.quick_exits += source.quick_exits;
    target.visible_manual_deletes += source.visible_manual_deletes;
    target.manual_deletes_before_open += source.manual_deletes_before_open;
    target.manual_deletes_after_effective_read += source.manual_deletes_after_effective_read;
    target.effective_reads_not_deleted += source.effective_reads_not_deleted;
    target.opened_without_visibility += source.opened_without_visibility;
    target.manual_deletes_without_visibility += source.manual_deletes_without_visibility;
}

fn finalize_metric(metric: &mut RandomRecommendationMetric) {
    metric.effective_read_rate = if metric.opened == 0 {
        None
    } else {
        Some(metric.effective_reads as f64 / metric.opened as f64)
    };
    metric.manual_deletes_per_100_visible = if metric.visible == 0 {
        None
    } else {
        Some(metric.visible_manual_deletes as f64 * 100.0 / metric.visible as f64)
    };
}

#[cfg(test)]
#[path = "metrics_tests.rs"]
mod metrics_tests;
pub fn spawn_random_recommendation_cleanup(pool: Pool<Sqlite>) {
    tokio::spawn(async move {
        let service = RandomMetricsService::new(pool);
        loop {
            match service.purge_expired(500).await {
                Ok(count) if count > 0 => {
                    tracing::info!(count, "expired random recommendation sessions purged")
                }
                Err(error) => {
                    tracing::warn!(%error, "random recommendation retention cleanup failed")
                }
                _ => {}
            }
            tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
        }
    });
}
