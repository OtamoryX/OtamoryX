//! Positive ordinary-tag interest seeds from existing cold-start learner state.

use anyhow::Result;
use serde_json::Value;
use sqlx::{Pool, Row, Sqlite};
use std::collections::HashMap;

use crate::services::preferences::learning::{condition_feature_key, condition_is_ordinary_tag};
use crate::services::recommendations::namespace_policy::load_metadata_namespace_set;

// Provisional values from the fixed-tag replay proposal: prior=8, half-baseline correction,
// and a 0.5 score cap. The replay establishes bounded response, not an optimal calibration.
const TAG_SEED_PRIOR: f64 = 8.0;
const BASELINE_CALIBRATION: f64 = 0.5;
const TAG_SEED_CAP: f64 = 0.5;

pub async fn positive_tag_seeds(
    pool: &Pool<Sqlite>,
    user_id: &str,
) -> Result<HashMap<String, f64>> {
    let metadata = load_metadata_namespace_set(pool).await?;
    let snapshot = current_like_snapshot(pool, user_id).await?;
    let rows = sqlx::query(
        "SELECT c.conditions_json, c.feature_kind, c.status, c.evidence_state,
                c.positive_support, c.negative_support, c.evidence_json, r.action
         FROM preference_rule_candidates c
         LEFT JOIN preference_rules r ON r.user_id = c.user_id
             AND r.conditions_json = c.conditions_json AND r.source = 'learned_cold_start'
             AND r.enabled = 1 AND r.auto_paused = 0
         WHERE c.user_id = ? AND c.source = 'cold_start_v1'
           AND ((c.status = 'observing'
                 AND c.evidence_state IN ('observing', 'insufficient_evidence'))
             OR (c.status = 'promoted' AND c.evidence_state = 'eligible' AND r.action = 'keep'))",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut identities = HashMap::new();
    for row in rows {
        if !evidence_is_current(
            Some(row.get::<String, _>("evidence_json").as_str()),
            &snapshot,
        ) {
            continue;
        }
        if row.get::<Option<String>, _>("feature_kind").as_deref() != Some("binary") {
            continue;
        }
        let Ok(condition) = serde_json::from_str::<Value>(&row.get::<String, _>("conditions_json"))
        else {
            continue;
        };
        if !condition_is_ordinary_tag(&condition, &metadata) {
            continue;
        }
        let Some(key) = condition_feature_key(&condition) else {
            continue;
        };
        let Some(identity) = key.strip_prefix("tag:") else {
            continue;
        };
        let positive_support = row.get::<i64, _>("positive_support").max(0) as f64;
        let negative_support = row.get::<i64, _>("negative_support").max(0) as f64;
        let evidence_mass = positive_support + negative_support;
        if evidence_mass <= 0.0 {
            continue;
        }
        let evidence: Value = serde_json::from_str(row.get::<String, _>("evidence_json").as_str())
            .unwrap_or_else(|_| Value::Object(Default::default()));
        let Some(candidate_net) = evidence.get("candidateNet").and_then(Value::as_f64) else {
            continue;
        };
        let Some(baseline_net) = evidence.get("baselineNet").and_then(Value::as_f64) else {
            continue;
        };
        if !candidate_net.is_finite() || !baseline_net.is_finite() {
            continue;
        }
        let strength = continuous_tag_seed_strength(
            positive_support,
            negative_support,
            candidate_net,
            baseline_net,
        );
        if strength > 0.0 {
            identities
                .entry(identity.to_ascii_lowercase())
                .and_modify(|value: &mut f64| *value = value.max(strength))
                .or_insert(strength);
        }
    }
    let mut seeds = load_seed_tags(pool, &identities).await?;
    for (tag_id, strength) in current_liked_tag_seeds(pool, user_id).await? {
        seeds
            .entry(tag_id)
            .and_modify(|value| *value = value.max(strength))
            .or_insert(strength);
    }
    Ok(seeds)
}

/// One current state per independent archive, not one vote per event. Reuses the existing seed
/// prior/cap so the first unread like has a bounded effect without a profile or graph dependency.
/// A deletion remains negative even if its retained personal state is liked.
pub(crate) async fn current_liked_tag_seeds(
    pool: &Pool<Sqlite>,
    user_id: &str,
) -> Result<HashMap<String, f64>> {
    let metadata = load_metadata_namespace_set(pool).await?;
    let rows = sqlx::query(
        "SELECT tag.id, tag.namespace, tag.name, COUNT(DISTINCT state.archive_id) AS support
         FROM user_archive_states state
         JOIN archives archive ON archive.id = state.archive_id
         JOIN archive_tags association ON association.archive_id = state.archive_id
         JOIN tags tag ON tag.id = association.tag_id
         LEFT JOIN preference_feedback_aggregates feedback
           ON feedback.user_id = state.user_id AND feedback.archive_id = state.archive_id
         WHERE state.user_id = ? AND state.liked = 1
           AND COALESCE(feedback.manual_delete, 0) = 0
           AND NOT EXISTS (SELECT 1 FROM archive_dispositions disposition
                           WHERE disposition.user_id = state.user_id
                             AND disposition.archive_id = state.archive_id
                             AND disposition.disposition = 'manual_delete')
         GROUP BY tag.id, tag.namespace, tag.name",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let mut seeds = HashMap::new();
    for row in rows {
        let condition = serde_json::json!({"feature": format!("tag:{}:{}",
            row.get::<String, _>("namespace").trim().to_ascii_lowercase(),
            row.get::<String, _>("name").trim().to_ascii_lowercase())});
        if condition_is_ordinary_tag(&condition, &metadata) {
            seeds.insert(
                row.get("id"),
                continuous_tag_seed_strength(row.get::<i64, _>("support") as f64, 0.0, 1.0, 0.0),
            );
        }
    }
    Ok(seeds)
}

/// Minimal invalidation token for explicit-derived learner evidence. Includes content identity
/// and tag data, not versions/event timestamps: toggling back to the same state cannot pump it.
/// Unlike or retagging invalidates learned rules immediately, before the durable queue rebuilds.
pub(crate) async fn current_like_snapshot(pool: &Pool<Sqlite>, user_id: &str) -> Result<Value> {
    let rows = sqlx::query(
        "SELECT state.archive_id, archive.file_hash, tag.id AS tag_id,
                tag.namespace, tag.name
         FROM user_archive_states state
         JOIN archives archive ON archive.id = state.archive_id
         LEFT JOIN archive_tags association ON association.archive_id = archive.id
         LEFT JOIN tags tag ON tag.id = association.tag_id
         WHERE state.user_id = ? AND state.liked = 1
         ORDER BY state.archive_id, tag.id",
    )
    .bind(user_id)
    .fetch_all(pool)
    .await?;
    let input = rows
        .into_iter()
        .map(|row| {
            serde_json::json!([
                row.get::<String, _>("archive_id"),
                row.get::<String, _>("file_hash"),
                row.get::<Option<String>, _>("tag_id"),
                row.get::<Option<String>, _>("namespace"),
                row.get::<Option<String>, _>("name")
            ])
        })
        .collect::<Vec<_>>();
    use sha2::{Digest, Sha256};
    Ok(Value::String(format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&input)?)
    )))
}

pub(crate) fn evidence_is_current(evidence_json: Option<&str>, snapshot: &Value) -> bool {
    evidence_json
        .and_then(|raw| serde_json::from_str::<Value>(raw).ok())
        .and_then(|value| value.get("explicitLikeSnapshot").cloned())
        .is_none_or(|saved| saved == *snapshot)
}

async fn load_seed_tags(
    pool: &Pool<Sqlite>,
    identities: &HashMap<String, f64>,
) -> Result<HashMap<String, f64>> {
    if identities.is_empty() {
        return Ok(HashMap::new());
    }
    let identity_keys = identities.keys().collect::<Vec<_>>();
    let mut seeds = HashMap::new();
    for row in sqlx::query(
        "SELECT id, lower(trim(namespace)) || ':' || lower(trim(name)) AS identity
         FROM tags
         WHERE (lower(trim(namespace)) || ':' || lower(trim(name))) IN (SELECT value FROM json_each(?))",
    )
    .bind(serde_json::to_string(&identity_keys)?)
    .fetch_all(pool)
    .await?
    {
        if let Some(strength) = identities.get(&row.get::<String, _>("identity")) {
            seeds.insert(row.get("id"), *strength);
        }
    }
    Ok(seeds)
}

fn continuous_tag_seed_strength(
    positive_support: f64,
    negative_support: f64,
    candidate_net: f64,
    baseline_net: f64,
) -> f64 {
    let evidence_mass = positive_support.max(0.0) + negative_support.max(0.0);
    if !evidence_mass.is_finite() || evidence_mass == 0.0 {
        return 0.0;
    }
    let relative_signal = candidate_net - BASELINE_CALIBRATION * baseline_net;
    if !relative_signal.is_finite() {
        return 0.0;
    }
    (evidence_mass / (evidence_mass + TAG_SEED_PRIOR) * relative_signal)
        .clamp(-TAG_SEED_CAP, TAG_SEED_CAP)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn seed_lookup_retains_all_normalized_identity_matches() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("create seed lookup pool");
        crate::database::run_sqlite_migrations(&pool)
            .await
            .expect("create seed lookup schema");
        sqlx::query(
            "INSERT INTO tags (id, namespace, name) VALUES
             ('plain', 'general', 'book:club'),
             ('case-space', ' General ', ' BOOK:CLUB '),
             ('colon-collision', 'general:book', 'club'),
             ('unrelated', 'general', 'another book')",
        )
        .execute(&pool)
        .await
        .expect("insert seed lookup samples");
        let identities = HashMap::from([
            ("general:book:club".to_string(), 0.125),
            ("general:missing".to_string(), 0.25),
        ]);
        let seeds = load_seed_tags(&pool, &identities)
            .await
            .expect("load indexed seed matches");
        assert_eq!(
            seeds,
            HashMap::from([
                ("plain".to_string(), 0.125),
                ("case-space".to_string(), 0.125),
                ("colon-collision".to_string(), 0.125),
            ])
        );
    }

    #[tokio::test]
    async fn current_like_seeds_count_independent_archives_and_cap_support() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        sqlx::query(
            "INSERT INTO users(id,username,password_hash,api_key)
            VALUES ('seed-user','seed-user','sample','sample')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO tags(id,namespace,name) VALUES ('seed-tag','general','sample')")
            .execute(&pool)
            .await
            .unwrap();
        for index in 0..20 {
            let id = format!("sample-{index}");
            sqlx::query("INSERT INTO archives(id,title,path,file_hash,file_size,page_count) VALUES (?,?,?,?,1,10)")
                .bind(&id).bind(&id).bind(format!("/{id}.cbz")).bind(&id).execute(&pool).await.unwrap();
            sqlx::query("INSERT INTO archive_tags(archive_id,tag_id) VALUES (?,'seed-tag')")
                .bind(&id)
                .execute(&pool)
                .await
                .unwrap();
            sqlx::query("INSERT INTO user_archive_states(user_id,archive_id,liked) VALUES ('seed-user',?,1)")
                .bind(&id).execute(&pool).await.unwrap();
        }
        assert_eq!(
            current_liked_tag_seeds(&pool, "seed-user").await.unwrap()["seed-tag"],
            0.5
        );
        sqlx::query("UPDATE user_archive_states SET liked=0 WHERE archive_id NOT IN ('sample-0','sample-1')")
            .execute(&pool).await.unwrap();
        assert_eq!(
            current_liked_tag_seeds(&pool, "seed-user").await.unwrap()["seed-tag"],
            0.2
        );
        sqlx::query(
            "UPDATE user_archive_states SET version=version+20 WHERE archive_id='sample-0'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            current_liked_tag_seeds(&pool, "seed-user").await.unwrap()["seed-tag"],
            0.2,
            "version/event count never provides additional archive support"
        );
        sqlx::query("UPDATE user_archive_states SET liked=0 WHERE archive_id='sample-1'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            current_liked_tag_seeds(&pool, "seed-user").await.unwrap()["seed-tag"],
            1.0 / 9.0
        );
    }

    #[test]
    fn one_direct_positive_archive_produces_a_small_continuous_seed() {
        let strength = continuous_tag_seed_strength(1.0, 0.0, 1.0, 0.0);
        assert!((strength - 1.0 / 9.0).abs() < f64::EPSILON);
    }

    #[test]
    fn negative_delete_evidence_never_becomes_a_positive_seed() {
        let strength = continuous_tag_seed_strength(0.0, 1.0, -1.0, 0.0);
        assert!(strength < 0.0);
    }

    #[test]
    fn promoted_keep_uses_the_same_continuous_baseline_adjustment() {
        let strength = continuous_tag_seed_strength(4.0, 0.0, 0.2, 0.8);
        assert!(strength < 0.0);
        assert!(strength > -TAG_SEED_CAP);
    }
}
