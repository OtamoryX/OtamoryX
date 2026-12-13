use anyhow::{anyhow, Context, Result};
use serde_json::{json, Value};
use sqlx::{Pool, Row, Sqlite};
use std::{
    sync::{Arc, OnceLock},
    time::Duration as StdDuration,
};
use tokio::sync::Notify;
use uuid::Uuid;

use crate::models::{
    AutoDeleteDecision, ContentAnalysisResult, PreferenceRule, PreferenceRuleEvaluation,
    PreferenceRuleImpact, PreferenceRuleInput, PreferenceRuleStatus, PreferenceRuleVersionStats,
    PreferenceRuleVersionWindowStats,
};
use crate::services::{AutoDeleteResult, AutoDeleteService};

pub struct PreferenceDecisionService {
    pool: Pool<Sqlite>,
}

// One candidate per rule, scoped to the rule's owner and the current learner source.
// Prefer a formally eligible candidate to mirror the recommendation path's EXISTS semantics;
// otherwise the latest candidate is authoritative. This cannot duplicate API rows.
const RULE_SELECT_SQL: &str = "
    SELECT r.id,r.user_id,r.name,r.rule_version,r.conditions_json,r.exceptions_json,
           r.action,r.confidence_threshold,r.enabled,r.owner_role,r.false_positive_count,
           r.auto_paused,r.source,
           c.status AS candidate_status,c.evidence_state AS candidate_evidence_state,
           c.evidence_json AS candidate_evidence_json,
           (COALESCE(c.feature_kind, '') = 'canonical_theme_observing'
            OR c.condition_key LIKE 'profile:%:theme:%') AS candidate_is_canonical_theme
    FROM preference_rules r
    LEFT JOIN preference_rule_candidates c ON c.id = (
        SELECT candidate.id FROM preference_rule_candidates candidate
        WHERE candidate.user_id = r.user_id
          AND candidate.conditions_json = r.conditions_json
          AND candidate.source = 'cold_start_v1'
          AND r.source = 'learned_cold_start'
        ORDER BY (candidate.status = 'promoted' AND candidate.evidence_state = 'eligible'
                  AND COALESCE(candidate.feature_kind, '') <> 'canonical_theme_observing'
                  AND candidate.condition_key NOT LIKE 'profile:%:theme:%') DESC,
                 candidate.updated_at DESC, candidate.id DESC
        LIMIT 1
    )
";

static PREFERENCE_DECISION_SIGNAL: OnceLock<Arc<Notify>> = OnceLock::new();

const ELIGIBLE_RETRYABLE_EVALUATIONS_SQL: &str = "
    SELECT e.analysis_id, e.rule_id, e.rule_version, e.next_attempt_at
    FROM preference_rule_evaluations e
    JOIN content_analyses a ON a.id = e.analysis_id
    JOIN archives archive ON archive.id = a.archive_id
    JOIN preference_rules r ON r.id = e.rule_id
    WHERE e.execution_status = 'retryable'
      AND e.next_attempt_at IS NOT NULL
      AND a.status = 'completed'
      AND a.content_fingerprint = archive.file_hash
      AND r.enabled = 1
      AND r.auto_paused = 0
      AND COALESCE(r.source, 'manual') <> 'learned_cold_start'
      AND e.rule_version = r.rule_version
";

fn preference_decision_signal() -> &'static Arc<Notify> {
    PREFERENCE_DECISION_SIGNAL.get_or_init(|| Arc::new(Notify::new()))
}

pub fn notify_preference_decision_worker() {
    preference_decision_signal().notify_waiters();
}

impl PreferenceDecisionService {
    pub fn new(pool: Pool<Sqlite>) -> Self {
        Self { pool }
    }

    pub async fn create_rule(
        &self,
        user_id: &str,
        role: &str,
        input: PreferenceRuleInput,
    ) -> Result<PreferenceRule> {
        validate_input(&input, role)?;
        let id = Uuid::new_v4().to_string();
        let owner_role = if role == "admin" { "admin" } else { "user" };
        sqlx::query("INSERT INTO preference_rules (id,user_id,name,rule_version,conditions_json,exceptions_json,action,confidence_threshold,enabled,owner_role) VALUES (?,?,?,?,?,?,?,?,0,?)")
            .bind(&id).bind(user_id).bind(&input.name).bind(&input.rule_version)
            .bind(serde_json::to_string(&input.conditions)?).bind(serde_json::to_string(&input.exceptions)?).bind(&input.action)
            .bind(input.confidence_threshold).bind(owner_role).execute(&self.pool).await?;
        let rule = self
            .get_rule(user_id, &id)
            .await?
            .ok_or_else(|| anyhow!("created preference rule disappeared"))?;
        notify_preference_decision_worker();
        Ok(rule)
    }

    pub async fn update_rule(
        &self,
        user_id: &str,
        role: &str,
        id: &str,
        input: PreferenceRuleInput,
    ) -> Result<PreferenceRule> {
        validate_input(&input, role)?;
        let result = sqlx::query("UPDATE preference_rules SET name=?, rule_version=?, conditions_json=?, exceptions_json=?, action=?, confidence_threshold=?, updated_at=CURRENT_TIMESTAMP WHERE id=? AND user_id=?")
            .bind(&input.name).bind(&input.rule_version).bind(serde_json::to_string(&input.conditions)?).bind(serde_json::to_string(&input.exceptions)?).bind(&input.action).bind(input.confidence_threshold).bind(id).bind(user_id).execute(&self.pool).await?;
        if result.rows_affected() == 0 {
            return Err(anyhow!("preference rule not found"));
        }
        let rule = self
            .get_rule(user_id, id)
            .await?
            .ok_or_else(|| anyhow!("preference rule not found"))?;
        notify_preference_decision_worker();
        Ok(rule)
    }

    pub async fn set_enabled(
        &self,
        user_id: &str,
        role: &str,
        id: &str,
        enabled: bool,
    ) -> Result<()> {
        let rule = self
            .get_rule(user_id, id)
            .await?
            .ok_or_else(|| anyhow!("preference rule not found"))?;
        if enabled && rule.action == "auto_delete" && role != "admin" && rule.owner_role != "system"
        {
            return Err(anyhow!(
                "only administrators may enable automatic deletion rules"
            ));
        }
        sqlx::query("UPDATE preference_rules SET enabled=?, auto_paused=0, updated_at=CURRENT_TIMESTAMP WHERE id=? AND user_id=?").bind(enabled).bind(id).bind(user_id).execute(&self.pool).await?;
        notify_preference_decision_worker();
        Ok(())
    }

    pub async fn list_rules(&self, user_id: &str) -> Result<Vec<PreferenceRule>> {
        let rows = sqlx::query(&format!("{RULE_SELECT_SQL} WHERE r.user_id=? OR r.owner_role='system' ORDER BY r.created_at DESC"))
            .bind(user_id).fetch_all(&self.pool).await?;
        let snapshot =
            crate::services::recommendations::tag_seeds::current_like_snapshot(&self.pool, user_id)
                .await?;
        let mut rules = rows
            .into_iter()
            .map(|row| rule_from_row_with_snapshot(row, Some(&snapshot)))
            .collect::<Result<Vec<_>>>()?;
        self.qualify_impacts(user_id, &snapshot, &mut rules).await?;
        Ok(rules)
    }

    pub async fn get_rule(&self, user_id: &str, id: &str) -> Result<Option<PreferenceRule>> {
        let row = sqlx::query(&format!(
            "{RULE_SELECT_SQL} WHERE r.id=? AND (r.user_id=? OR r.owner_role='system')"
        ))
        .bind(id)
        .bind(user_id)
        .fetch_optional(&self.pool)
        .await?;
        let Some(row) = row else { return Ok(None) };
        let snapshot =
            crate::services::recommendations::tag_seeds::current_like_snapshot(&self.pool, user_id)
                .await?;
        let mut rules = [rule_from_row_with_snapshot(row, Some(&snapshot))?];
        self.qualify_impacts(user_id, &snapshot, &mut rules).await?;
        Ok(rules.into_iter().next())
    }

    async fn qualify_impacts(
        &self,
        user_id: &str,
        snapshot: &Value,
        rules: &mut [PreferenceRule],
    ) -> Result<()> {
        use crate::services::recommendations::{
            namespace_policy::load_metadata_namespace_set, tag_seeds::evidence_is_current,
        };
        // Load all current owner-scoped candidates: a stale preferred lifecycle row must not
        // hide another candidate that recommendation scoring actually uses.
        let candidates = sqlx::query("SELECT candidate.*, rule.id AS impact_rule_id, (COALESCE(candidate.feature_kind, '') = 'canonical_theme_observing' OR candidate.condition_key LIKE 'profile:%:theme:%') AS impact_canonical FROM preference_rule_candidates candidate JOIN preference_rules rule ON rule.user_id=candidate.user_id AND rule.conditions_json=candidate.conditions_json AND rule.source='learned_cold_start' WHERE candidate.user_id=? AND candidate.source='cold_start_v1' ORDER BY candidate.updated_at DESC, candidate.id DESC")
            .bind(user_id).fetch_all(&self.pool).await?;
        let metadata = load_metadata_namespace_set(&self.pool).await?;
        for rule in rules {
            if rule.source != "learned_cold_start" {
                if rule.enabled && !rule.auto_paused {
                    rule.impact = PreferenceRuleImpact::Formal;
                    rule.effective_action = Some(rule.action.clone());
                    rule.impact_reason = "manual_rule".into();
                } else {
                    rule.impact = PreferenceRuleImpact::Paused;
                    rule.impact_reason = if rule.auto_paused {
                        "auto_paused"
                    } else {
                        "user_paused"
                    }
                    .into();
                }
                continue;
            }
            // Learned rules belong only to their reader, even for a system-owned row.
            if rule.user_id != user_id {
                continue;
            }
            let matching = candidates
                .iter()
                .filter(|candidate| candidate.get::<String, _>("impact_rule_id") == rule.id)
                .collect::<Vec<_>>();
            let current = matching
                .iter()
                .copied()
                .filter(|candidate| {
                    evidence_is_current(
                        candidate
                            .get::<Option<String>, _>("evidence_json")
                            .as_deref(),
                        snapshot,
                    )
                })
                .collect::<Vec<_>>();
            let formal = current.iter().any(|candidate| {
                candidate.get::<String, _>("status") == "promoted"
                    && candidate.get::<String, _>("evidence_state") == "eligible"
                    && candidate.get::<i64, _>("impact_canonical") == 0
            });
            if formal && rule.enabled && !rule.auto_paused {
                rule.impact = PreferenceRuleImpact::Formal;
                rule.effective_action = Some(rule.action.clone());
                rule.impact_reason = "qualified_evidence".into();
                continue;
            }
            // Scoring multiplies every qualifying candidate. Aggregate in stable order rather
            // than choosing the lifecycle row or trusting a cached evidence.softLift value.
            let lifts = current
                .iter()
                .filter(|candidate| {
                    candidate.get::<String, _>("status") == "observing"
                        && candidate.get::<String, _>("evidence_state") == "observing"
                })
                .filter_map(|candidate| {
                    super::impact::current_observing_soft_lift(
                        candidate,
                        &rule.conditions,
                        &metadata,
                        snapshot,
                    )
                })
                .collect::<Vec<_>>();
            if !lifts.is_empty() {
                let multiplier = lifts.iter().fold(1.0_f64, |value, lift| {
                    (value * (1.0 + lift)).clamp(0.25, 4.0)
                });
                let lift = multiplier - 1.0;
                if lift.abs() > f64::EPSILON {
                    rule.impact = PreferenceRuleImpact::Soft;
                    rule.effective_action =
                        Some(if lift > 0.0 { "keep" } else { "downrank" }.into());
                    rule.soft_lift = Some(lift);
                    rule.impact_reason = "limited_evidence".into();
                    continue;
                }
            }
            if current.iter().any(|candidate| {
                candidate.get::<String, _>("status") == "observing"
                    && matches!(
                        candidate.get::<String, _>("evidence_state").as_str(),
                        "observing" | "insufficient_evidence"
                    )
                    && crate::services::recommendations::tag_seeds::candidate_tag_seed_strength(
                        candidate,
                        &rule.conditions,
                        &metadata,
                        snapshot,
                    )
                    .is_some()
            }) {
                rule.impact = PreferenceRuleImpact::Related;
                rule.impact_reason = "related_seed".into();
                continue;
            }
            if formal {
                rule.impact = PreferenceRuleImpact::Paused;
                rule.impact_reason = if rule.auto_paused {
                    "auto_paused"
                } else {
                    "user_paused"
                }
                .into();
            } else {
                rule.impact_reason = if matching.is_empty() {
                    "missing_evidence"
                } else if current.is_empty() {
                    "stale_evidence"
                } else if current.iter().any(|candidate| {
                    matches!(
                        candidate.get::<String, _>("evidence_state").as_str(),
                        "observing" | "insufficient_evidence"
                    )
                }) {
                    "insufficient_evidence"
                } else {
                    "ineligible_evidence"
                }
                .into();
            }
        }
        Ok(())
    }

    pub async fn evaluate_archive(
        &self,
        user_id: &str,
        archive_id: &str,
    ) -> Result<Vec<PreferenceRuleEvaluation>> {
        let row = sqlx::query("SELECT analysis.id, analysis.result_json FROM content_analyses analysis JOIN archives archive ON archive.id = analysis.archive_id WHERE analysis.archive_id=? AND analysis.content_fingerprint = archive.file_hash AND analysis.status='completed' ORDER BY analysis.created_at DESC LIMIT 1").bind(archive_id).fetch_optional(&self.pool).await?.ok_or_else(|| anyhow!("completed content analysis not found"))?;
        let analysis_id: String = row.get("id");
        let result: ContentAnalysisResult =
            serde_json::from_str(row.get::<String, _>("result_json").as_str())
                .context("invalid stored content analysis")?;
        let rules = self.list_rules(user_id).await?;
        let mut output = Vec::new();
        for rule in rules.into_iter().filter(|r| r.enabled && !r.auto_paused) {
            let (matched, evidence, detail, confidence) =
                evaluate_condition(&rule.conditions, &result)?;
            let excepted = !rule.exceptions.is_null()
                && rule.exceptions != json!({})
                && evaluate_condition(&rule.exceptions, &result)?.0;
            let eligible = matched
                && !excepted
                && (confidence as f64) >= rule.confidence_threshold
                && (rule.action != "auto_delete" || !evidence.is_empty());
            let decision = if !eligible {
                "no_match"
            } else {
                rule.action.as_str()
            };
            let key = format!(
                "analysis:{analysis_id}:rule:{}:{}",
                rule.id, rule.rule_version
            );
            let eval_id = Uuid::new_v4().to_string();
            let inserted = sqlx::query("INSERT OR IGNORE INTO preference_rule_evaluations (id,analysis_id,rule_id,rule_version,matched,matched_conditions_json,evidence_pages_json,decision,execution_status) VALUES (?,?,?,?,?,?,?,?,?)")
                .bind(&eval_id).bind(&analysis_id).bind(&rule.id).bind(&rule.rule_version).bind(eligible).bind(serde_json::to_string(&detail)?).bind(serde_json::to_string(&evidence)?).bind(decision).bind(if decision == "auto_delete" { "pending" } else { "recorded" }).execute(&self.pool).await?;
            let actual_id = if inserted.rows_affected() == 1 {
                eval_id
            } else {
                sqlx::query_scalar::<_,String>("SELECT id FROM preference_rule_evaluations WHERE analysis_id=? AND rule_id=? AND rule_version=?").bind(&analysis_id).bind(&rule.id).bind(&rule.rule_version).fetch_one(&self.pool).await?
            };
            let mut status = if decision == "auto_delete" {
                "pending".to_string()
            } else {
                "recorded".to_string()
            };
            let mut error = None;
            if decision == "auto_delete" {
                let restored: Option<i64> = sqlx::query_scalar("SELECT 1 FROM trash_entries WHERE archive_id=? AND rule_version=? AND status='restored' LIMIT 1").bind(archive_id).bind(&rule.rule_version).fetch_optional(&self.pool).await?;
                if restored.is_some() {
                    status = "skipped_correction".into();
                } else {
                    let model_confidence = confidence as f64;
                    let decision_result = AutoDeleteService::new(self.pool.clone())
                        .execute(AutoDeleteDecision {
                            archive_id: archive_id.into(),
                            user_id: user_id.into(),
                            reason: format!("preference rule {} matched", rule.name),
                            rule_version: rule.rule_version.clone(),
                            rule_id: rule.id.clone(),
                            evaluation_id: actual_id.clone(),
                            model_confidence,
                            evidence_pages: evidence.clone(),
                            decision_key: key,
                        })
                        .await;
                    match decision_result {
                        Ok(AutoDeleteResult::Applied | AutoDeleteResult::AlreadyCompleted) => {
                            status = "completed".into()
                        }
                        Err(e) => {
                            status = "retryable".into();
                            error = Some(e.to_string());
                        }
                    }
                }
                sqlx::query("UPDATE preference_rule_evaluations SET execution_status=?, error=?, next_attempt_at=CASE WHEN ? = 'retryable' THEN datetime('now', '+60 seconds') ELSE NULL END, updated_at=CURRENT_TIMESTAMP WHERE id=?").bind(&status).bind(&error).bind(&status).bind(&actual_id).execute(&self.pool).await?;
            }
            output.push(PreferenceRuleEvaluation {
                id: actual_id,
                analysis_id: analysis_id.clone(),
                rule_id: rule.id,
                rule_version: rule.rule_version,
                matched: eligible,
                matched_conditions: detail,
                evidence_pages: evidence,
                decision: decision.into(),
                execution_status: status,
                error,
            });
        }
        Ok(output)
    }

    pub async fn list_evaluations(
        &self,
        user_id: &str,
        archive_id: &str,
    ) -> Result<Vec<PreferenceRuleEvaluation>> {
        let rows = sqlx::query("SELECT e.id,e.analysis_id,e.rule_id,e.rule_version,e.matched,e.matched_conditions_json,e.evidence_pages_json,e.decision,e.execution_status,e.error FROM preference_rule_evaluations e JOIN content_analyses a ON a.id=e.analysis_id JOIN preference_rules r ON r.id=e.rule_id WHERE a.archive_id=? AND (r.user_id=? OR r.owner_role='system') ORDER BY e.created_at DESC").bind(archive_id).bind(user_id).fetch_all(&self.pool).await?;
        rows.into_iter()
            .map(|r| {
                Ok(PreferenceRuleEvaluation {
                    id: r.get("id"),
                    analysis_id: r.get("analysis_id"),
                    rule_id: r.get("rule_id"),
                    rule_version: r.get("rule_version"),
                    matched: r.get::<i64, _>("matched") != 0,
                    matched_conditions: serde_json::from_str(
                        r.get::<String, _>("matched_conditions_json").as_str(),
                    )?,
                    evidence_pages: serde_json::from_str(
                        r.get::<String, _>("evidence_pages_json").as_str(),
                    )?,
                    decision: r.get("decision"),
                    execution_status: r.get("execution_status"),
                    error: r.get("error"),
                })
            })
            .collect()
    }

    pub async fn rule_version_stats(
        &self,
        rule_id: &str,
        rule_version: &str,
    ) -> Result<PreferenceRuleVersionStats> {
        let mut windows = Vec::new();
        for days in [7_u16, 30, 90] {
            let interval = format!("-{days} days");
            let row = sqlx::query(
                "WITH evaluations AS (
                    SELECT e.id, e.matched, e.decision, e.execution_status, e.created_at, a.archive_id,
                           EXISTS(SELECT 1 FROM preference_rule_corrections c WHERE c.evaluation_id=e.id) AS restored_correction
                    FROM preference_rule_evaluations e
                    JOIN content_analyses a ON a.id=e.analysis_id
                    WHERE e.rule_id=? AND e.rule_version=? AND e.created_at >= datetime('now', ?)
                 )
                 SELECT
                    COALESCE(SUM(CASE WHEN matched=1 THEN 1 ELSE 0 END), 0) AS matched_count,
                    COUNT(DISTINCT CASE WHEN matched=1 THEN archive_id END) AS unique_archive_count,
                    COALESCE(SUM(CASE WHEN matched=1 AND decision='keep' THEN 1 ELSE 0 END), 0) AS keep_count,
                    COALESCE(SUM(CASE WHEN matched=1 AND decision='downrank' THEN 1 ELSE 0 END), 0) AS downrank_count,
                    COALESCE(SUM(CASE WHEN matched=1 AND decision='auto_delete' THEN 1 ELSE 0 END), 0) AS auto_delete_count,
                    COALESCE(SUM(CASE WHEN matched=1 AND decision='auto_delete' AND execution_status='completed' THEN 1 ELSE 0 END), 0) AS auto_delete_success_count,
                    COALESCE(SUM(CASE WHEN restored_correction=1 THEN 1 ELSE 0 END), 0) AS restore_correction_count,
                    MAX(CASE WHEN matched=1 THEN created_at END) AS last_matched_at
                 FROM evaluations",
            )
            .bind(rule_id)
            .bind(rule_version)
            .bind(interval)
            .fetch_one(&self.pool)
            .await?;
            let auto_delete_success_count: i64 = row.get("auto_delete_success_count");
            let restore_correction_count: i64 = row.get("restore_correction_count");
            windows.push(PreferenceRuleVersionWindowStats {
                days,
                matched_count: row.get("matched_count"),
                unique_archive_count: row.get("unique_archive_count"),
                keep_count: row.get("keep_count"),
                downrank_count: row.get("downrank_count"),
                auto_delete_count: row.get("auto_delete_count"),
                auto_delete_success_count,
                restore_correction_count,
                false_positive_rate: if auto_delete_success_count == 0 {
                    0.0
                } else {
                    restore_correction_count as f64 / auto_delete_success_count as f64
                },
                last_matched_at: row.get("last_matched_at"),
            });
        }
        Ok(PreferenceRuleVersionStats {
            rule_id: rule_id.to_string(),
            rule_version: rule_version.to_string(),
            windows,
        })
    }

    async fn process_completed_once(&self) -> Result<bool> {
        let rows = sqlx::query(&format!(
            "WITH eligible_retryable_evaluations AS ({ELIGIBLE_RETRYABLE_EVALUATIONS_SQL})
             SELECT DISTINCT a.archive_id, r.user_id FROM content_analyses a
             JOIN archives archive ON archive.id = a.archive_id
             JOIN preference_rules r ON r.enabled=1 AND r.auto_paused=0
             AND COALESCE(r.source, 'manual') <> 'learned_cold_start'
             WHERE a.status='completed' AND a.content_fingerprint = archive.file_hash AND NOT EXISTS
             (SELECT 1 FROM preference_rule_evaluations e
              WHERE e.analysis_id=a.id AND e.rule_id=r.id AND e.rule_version=r.rule_version
                AND e.execution_status <> 'retryable')
             AND NOT EXISTS
             (SELECT 1 FROM eligible_retryable_evaluations e
              WHERE e.analysis_id=a.id AND e.rule_id=r.id AND e.rule_version=r.rule_version
                AND e.next_attempt_at > CURRENT_TIMESTAMP)
             LIMIT 20",
        ))
        .fetch_all(&self.pool)
        .await?;
        let mut processed = false;
        for row in rows {
            let archive_id: String = row.get("archive_id");
            let user_id: String = row.get("user_id");
            if let Err(error) = self.evaluate_archive(&user_id, &archive_id).await {
                tracing::warn!(%archive_id, %user_id, %error, "preference rule evaluation failed");
            }
            processed = true;
        }
        Ok(processed)
    }

    async fn next_retry_delay(&self) -> Result<Option<StdDuration>> {
        let seconds: Option<f64> = sqlx::query_scalar(&format!(
            "WITH eligible_retryable_evaluations AS ({ELIGIBLE_RETRYABLE_EVALUATIONS_SQL})
             SELECT MIN(julianday(next_attempt_at) - julianday('now'))
             FROM eligible_retryable_evaluations",
        ))
        .fetch_one(&self.pool)
        .await?;
        Ok(seconds
            .map(|value| StdDuration::from_secs_f64((value.max(0.0) * 86_400.0).min(86_400.0))))
    }
}

pub fn spawn_preference_decision_worker(pool: Pool<Sqlite>) {
    let signal = preference_decision_signal().clone();
    tokio::spawn(async move {
        let service = PreferenceDecisionService::new(pool);
        loop {
            let notified = signal.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            match service.process_completed_once().await {
                Ok(true) => {}
                Ok(false) => match service.next_retry_delay().await {
                    Ok(Some(delay)) if delay.is_zero() => continue,
                    Ok(Some(delay)) => {
                        tokio::select! {
                            _ = notified => {}
                            _ = tokio::time::sleep(delay) => {}
                        }
                    }
                    Ok(None) => notified.await,
                    Err(error) => {
                        tracing::warn!(%error, "preference decision retry timer query failed");
                        tokio::select! {
                            _ = notified => {}
                            _ = tokio::time::sleep(StdDuration::from_secs(30)) => {}
                        }
                    }
                },
                Err(error) => {
                    tracing::warn!(%error, "preference decision worker iteration failed");
                    tokio::select! {
                        _ = notified => {}
                        _ = tokio::time::sleep(StdDuration::from_secs(30)) => {}
                    }
                }
            }
        }
    });
}

fn rule_from_row_with_snapshot(
    r: sqlx::sqlite::SqliteRow,
    snapshot: Option<&Value>,
) -> Result<PreferenceRule> {
    let enabled = r.get::<i64, _>("enabled") != 0;
    let auto_paused = r.get::<i64, _>("auto_paused") != 0;
    let source: String = r.get("source");
    let candidate_status: Option<String> = r.get("candidate_status");
    let evidence_state: Option<String> = r.get("candidate_evidence_state");
    let canonical_theme = r.get::<Option<i64>, _>("candidate_is_canonical_theme") == Some(1);
    let stale_explicit_evidence = source == "learned_cold_start"
        && snapshot.is_some_and(|snapshot| {
            !crate::services::recommendations::tag_seeds::evidence_is_current(
                r.get::<Option<String>, _>("candidate_evidence_json")
                    .as_deref(),
                snapshot,
            )
        });
    let status = if stale_explicit_evidence
        || auto_paused
        || (r.get::<String, _>("owner_role") == "system" && !enabled)
    {
        PreferenceRuleStatus::Inactive
    } else if source != "learned_cold_start" {
        if enabled {
            PreferenceRuleStatus::Active
        } else {
            PreferenceRuleStatus::Paused
        }
    } else {
        match (candidate_status.as_deref(), evidence_state.as_deref()) {
            (Some("promoted"), Some("eligible")) if !canonical_theme => {
                if enabled {
                    PreferenceRuleStatus::Active
                } else {
                    PreferenceRuleStatus::Paused
                }
            }
            (Some("observing" | "promoted"), Some("observing" | "insufficient_evidence")) => {
                PreferenceRuleStatus::Observing
            }
            _ => PreferenceRuleStatus::Inactive,
        }
    };
    Ok(PreferenceRule {
        id: r.get("id"),
        user_id: r.get("user_id"),
        name: r.get("name"),
        rule_version: r.get("rule_version"),
        conditions: serde_json::from_str(r.get::<String, _>("conditions_json").as_str())?,
        exceptions: serde_json::from_str(r.get::<String, _>("exceptions_json").as_str())?,
        action: r.get("action"),
        confidence_threshold: r.get("confidence_threshold"),
        enabled,
        owner_role: r.get("owner_role"),
        false_positive_count: r.get("false_positive_count"),
        auto_paused,
        source,
        status,
        impact: PreferenceRuleImpact::None,
        effective_action: None,
        impact_reason: "missing_evidence".into(),
        soft_lift: None,
    })
}

fn validate_input(input: &PreferenceRuleInput, role: &str) -> Result<()> {
    if input.name.trim().is_empty()
        || input.rule_version.trim().is_empty()
        || !matches!(input.action.as_str(), "keep" | "downrank" | "auto_delete")
    {
        return Err(anyhow!("invalid preference rule"));
    }
    if !(0.0..=1.0).contains(&input.confidence_threshold) {
        return Err(anyhow!("rule confidence threshold must be between 0 and 1"));
    }
    if input.action == "auto_delete" && role != "admin" {
        return Err(anyhow!(
            "only administrators may create automatic deletion rules"
        ));
    }
    Ok(())
}

fn evaluate_condition(
    condition: &Value,
    result: &ContentAnalysisResult,
) -> Result<(bool, Vec<i32>, Value, f32)> {
    if let Some(all) = condition.get("all").and_then(Value::as_array) {
        let mut pages = Vec::new();
        let mut details = Vec::new();
        let mut confidence: f32 = 1.0;
        for c in all {
            let (ok, p, d, conf) = evaluate_condition(c, result)?;
            if !ok {
                return Ok((false, p, json!({"all":details}), conf));
            }
            pages.extend(p);
            details.push(d);
            confidence = confidence.min(conf);
        }
        pages.sort_unstable();
        pages.dedup();
        return Ok((true, pages, json!({"all":details}), confidence));
    }
    if let Some(any) = condition.get("any").and_then(Value::as_array) {
        for c in any {
            let (ok, p, d, conf) = evaluate_condition(c, result)?;
            if ok {
                return Ok((true, p, json!({"any":[d]}), conf));
            }
        }
        return Ok((false, Vec::new(), json!({"any":[]} ), 0.0));
    }
    if let Some(not) = condition.get("not") {
        let (ok, _, _, _) = evaluate_condition(not, result)?;
        return Ok((!ok, Vec::new(), json!({"not":!ok}), 1.0));
    }
    if let Some(theme) = condition.get("theme").and_then(Value::as_str) {
        let ok = result.themes.iter().any(|t| t.eq_ignore_ascii_case(theme));
        return Ok((
            ok,
            Vec::new(),
            json!({"theme":theme,"matched":ok}),
            if ok { 1.0 } else { 0.0 },
        ));
    }
    if let Some(themes) = condition.get("themes").and_then(Value::as_array) {
        let ok = themes.iter().all(|t| {
            t.as_str()
                .is_some_and(|x| result.themes.iter().any(|v| v.eq_ignore_ascii_case(x)))
        });
        return Ok((
            ok,
            Vec::new(),
            json!({"themes":themes,"matched":ok}),
            if ok { 1.0 } else { 0.0 },
        ));
    }
    if let Some(concept) = condition.get("concept").and_then(Value::as_str) {
        let ok = result
            .themes
            .iter()
            .any(|theme| theme.eq_ignore_ascii_case(concept));
        return Ok((
            ok,
            Vec::new(),
            json!({"theme":concept,"matched":ok}),
            if ok { 1.0 } else { 0.0 },
        ));
    }
    Err(anyhow!("unsupported preference condition"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::ContentAnalysisResult;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn retry_timer_test_pool() -> Pool<Sqlite> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("SQLite test database should connect");
        for statement in [
            "CREATE TABLE archives (id TEXT PRIMARY KEY, file_hash TEXT NOT NULL)",
            "CREATE TABLE content_analyses (id TEXT PRIMARY KEY, archive_id TEXT NOT NULL, content_fingerprint TEXT NOT NULL, status TEXT NOT NULL)",
            "CREATE TABLE preference_rules (id TEXT PRIMARY KEY, rule_version TEXT NOT NULL, enabled INTEGER NOT NULL, auto_paused INTEGER NOT NULL, source TEXT)",
            "CREATE TABLE preference_rule_evaluations (id TEXT PRIMARY KEY, analysis_id TEXT NOT NULL, rule_id TEXT NOT NULL, rule_version TEXT NOT NULL, execution_status TEXT NOT NULL, next_attempt_at DATETIME)",
        ] {
            sqlx::query(statement)
                .execute(&pool)
                .await
                .expect("retry timer test schema should be created");
        }
        pool
    }

    #[tokio::test]
    async fn retry_timer_ignores_ineligible_evaluations() {
        let pool = retry_timer_test_pool().await;
        sqlx::query(
            "INSERT INTO archives (id, file_hash) VALUES
             ('archive-disabled', 'hash-disabled'),
             ('archive-paused', 'hash-paused'),
             ('archive-version', 'hash-version'),
             ('archive-fingerprint', 'hash-fingerprint-current'),
             ('archive-pending', 'hash-pending'),
             ('archive-learned', 'hash-learned')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO content_analyses (id, archive_id, content_fingerprint, status) VALUES
             ('analysis-disabled', 'archive-disabled', 'hash-disabled', 'completed'),
             ('analysis-paused', 'archive-paused', 'hash-paused', 'completed'),
             ('analysis-version', 'archive-version', 'hash-version', 'completed'),
             ('analysis-fingerprint', 'archive-fingerprint', 'hash-fingerprint-old', 'completed'),
             ('analysis-pending', 'archive-pending', 'hash-pending', 'processing'),
             ('analysis-learned', 'archive-learned', 'hash-learned', 'completed')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO preference_rules (id, rule_version, enabled, auto_paused, source) VALUES
             ('rule-disabled', 'v1', 0, 0, 'manual'),
             ('rule-paused', 'v1', 1, 1, 'manual'),
             ('rule-version', 'v2', 1, 0, 'manual'),
             ('rule-fingerprint', 'v1', 1, 0, 'manual'),
             ('rule-pending', 'v1', 1, 0, 'manual'),
             ('rule-learned', 'v1', 1, 0, 'learned_cold_start')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO preference_rule_evaluations
             (id, analysis_id, rule_id, rule_version, execution_status, next_attempt_at) VALUES
             ('eval-disabled', 'analysis-disabled', 'rule-disabled', 'v1', 'retryable', datetime('now', '-1 minute')),
             ('eval-paused', 'analysis-paused', 'rule-paused', 'v1', 'retryable', datetime('now', '-1 minute')),
             ('eval-version', 'analysis-version', 'rule-version', 'v1', 'retryable', datetime('now', '-1 minute')),
             ('eval-fingerprint', 'analysis-fingerprint', 'rule-fingerprint', 'v1', 'retryable', datetime('now', '-1 minute')),
             ('eval-pending', 'analysis-pending', 'rule-pending', 'v1', 'retryable', datetime('now', '-1 minute')),
             ('eval-learned', 'analysis-learned', 'rule-learned', 'v1', 'retryable', datetime('now', '-1 minute'))",
        )
        .execute(&pool)
        .await
        .unwrap();

        let service = PreferenceDecisionService::new(pool);
        assert!(service.next_retry_delay().await.unwrap().is_none());
    }

    #[tokio::test]
    async fn retry_timer_keeps_future_and_due_eligible_evaluations() {
        let pool = retry_timer_test_pool().await;
        sqlx::query(
            "INSERT INTO archives (id, file_hash) VALUES ('archive-eligible', 'hash-eligible')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO content_analyses (id, archive_id, content_fingerprint, status)
             VALUES ('analysis-eligible', 'archive-eligible', 'hash-eligible', 'completed')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO preference_rules (id, rule_version, enabled, auto_paused, source)
             VALUES ('rule-eligible', 'v1', 1, 0, 'manual')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO preference_rule_evaluations
             (id, analysis_id, rule_id, rule_version, execution_status, next_attempt_at)
             VALUES ('eval-eligible', 'analysis-eligible', 'rule-eligible', 'v1', 'retryable', datetime('now', '+1 hour'))",
        )
        .execute(&pool)
        .await
        .unwrap();

        let service = PreferenceDecisionService::new(pool.clone());
        let future_delay = service
            .next_retry_delay()
            .await
            .unwrap()
            .expect("future eligible retry should be scheduled");
        assert!(future_delay > StdDuration::from_secs(3_000));
        assert!(future_delay <= StdDuration::from_secs(3_600));

        sqlx::query(
            "UPDATE preference_rule_evaluations
             SET next_attempt_at = datetime('now', '-1 minute')
             WHERE id = 'eval-eligible'",
        )
        .execute(&pool)
        .await
        .unwrap();
        let due_delay = service.next_retry_delay().await.unwrap();
        assert_eq!(due_delay, Some(StdDuration::ZERO));
    }

    async fn rule_status_test_pool() -> Pool<Sqlite> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        pool
    }

    async fn insert_status_rule(
        pool: &Pool<Sqlite>,
        id: &str,
        user_id: &str,
        source: &str,
        enabled: bool,
        auto_paused: bool,
    ) -> String {
        let conditions =
            json!({"feature": format!("tag:general:{id}"), "operator": "eq", "value": 1})
                .to_string();
        sqlx::query("INSERT INTO preference_rules (id,user_id,name,rule_version,conditions_json,action,source,enabled,auto_paused) VALUES (?,?,?,'v1',?,'keep',?,?,?)")
            .bind(id).bind(user_id).bind(id).bind(&conditions).bind(source).bind(enabled).bind(auto_paused)
            .execute(pool).await.unwrap();
        conditions
    }

    async fn insert_status_candidate(
        pool: &Pool<Sqlite>,
        id: &str,
        user_id: &str,
        conditions: &str,
        status: &str,
        evidence_state: &str,
        source: &str,
    ) {
        sqlx::query("INSERT INTO preference_rule_candidates (id,user_id,condition_key,conditions_json,status,evidence_state,source) VALUES (?,?,?,?,?,?,?)")
            .bind(id).bind(user_id).bind(format!("profile:v1:tag:general:{id}:eq:1")).bind(conditions)
            .bind(status).bind(evidence_state).bind(source).execute(pool).await.unwrap();
    }

    #[tokio::test]
    async fn explicit_like_rule_display_rejects_unlike_and_retag_before_rebuild() {
        use PreferenceRuleStatus::*;
        let pool = rule_status_test_pool().await;
        sqlx::raw_sql("INSERT INTO users(id,username,password_hash,api_key) VALUES ('reader-a','reader-a','fixture','key-a'),('reader-b','reader-b','fixture','key-b');
            INSERT INTO archives(id,title,path,file_hash,file_size,page_count) VALUES ('book','Safe travel sample','/sample/book.cbz','hash',1,24);
            INSERT INTO tags(id,name,namespace) VALUES ('travel','travel','genre'),('forest','forest','genre');
            INSERT INTO archive_tags(archive_id,tag_id) VALUES ('book','travel');
            INSERT INTO user_archive_states(user_id,archive_id,liked) VALUES ('reader-a','book',1),('reader-b','book',1);")
            .execute(&pool).await.unwrap();
        for user in ["reader-a", "reader-b"] {
            let conditions =
                insert_status_rule(&pool, user, user, "learned_cold_start", true, false).await;
            insert_status_candidate(
                &pool,
                &format!("candidate-{user}"),
                user,
                &conditions,
                "promoted",
                "eligible",
                "cold_start_v1",
            )
            .await;
            let snapshot =
                crate::services::recommendations::tag_seeds::current_like_snapshot(&pool, user)
                    .await
                    .unwrap();
            sqlx::query("UPDATE preference_rule_candidates SET evidence_json=? WHERE user_id=?")
                .bind(json!({"explicitLikeSnapshot":snapshot}).to_string())
                .bind(user)
                .execute(&pool)
                .await
                .unwrap();
        }
        let implicit_conditions = insert_status_rule(
            &pool,
            "implicit",
            "reader-a",
            "learned_cold_start",
            true,
            false,
        )
        .await;
        insert_status_candidate(
            &pool,
            "candidate-implicit",
            "reader-a",
            &implicit_conditions,
            "promoted",
            "eligible",
            "cold_start_v1",
        )
        .await;
        let service = PreferenceDecisionService::new(pool.clone());
        assert_eq!(
            service
                .get_rule("reader-a", "reader-a")
                .await
                .unwrap()
                .unwrap()
                .status,
            Active
        );
        sqlx::query("UPDATE user_archive_states SET liked=0 WHERE user_id='reader-a'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .get_rule("reader-a", "reader-a")
                .await
                .unwrap()
                .unwrap()
                .status,
            Inactive
        );
        assert_eq!(
            service
                .get_rule("reader-b", "reader-b")
                .await
                .unwrap()
                .unwrap()
                .status,
            Active
        );
        let listed = service.list_rules("reader-a").await.unwrap();
        assert_eq!(
            listed
                .iter()
                .find(|rule| rule.id == "reader-a")
                .unwrap()
                .status,
            Inactive
        );
        assert_eq!(
            listed
                .iter()
                .find(|rule| rule.id == "implicit")
                .unwrap()
                .status,
            Active
        );
        sqlx::query("UPDATE user_archive_states SET liked=1 WHERE user_id='reader-a'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .get_rule("reader-a", "reader-a")
                .await
                .unwrap()
                .unwrap()
                .status,
            Active
        );
        sqlx::query("UPDATE archive_tags SET tag_id='forest' WHERE archive_id='book'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .get_rule("reader-a", "reader-a")
                .await
                .unwrap()
                .unwrap()
                .status,
            Inactive
        );
        assert_eq!(
            service
                .get_rule("reader-a", "implicit")
                .await
                .unwrap()
                .unwrap()
                .status,
            Active
        );
        let enabled: i64 =
            sqlx::query_scalar("SELECT enabled FROM preference_rules WHERE id='reader-a'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(
            enabled, 1,
            "read-side status must not mutate persisted controls"
        );
    }

    #[tokio::test]
    async fn rule_impacts_use_current_sorting_qualification() {
        use PreferenceRuleImpact::*;
        let pool = rule_status_test_pool().await;
        for (
            id,
            status,
            evidence,
            enabled,
            auto_paused,
            kind,
            archives,
            informative,
            positive,
            negative,
            lift,
            expected,
        ) in [
            (
                "formal", "promoted", "eligible", true, false, "binary", 0, 0, 0, 0, 0.4, Formal,
            ),
            (
                "disabled", "promoted", "eligible", false, false, "binary", 0, 0, 0, 0, 0.4, Paused,
            ),
            (
                "auto", "promoted", "eligible", true, true, "binary", 0, 0, 0, 0, 0.4, Paused,
            ),
            (
                "positive",
                "observing",
                "observing",
                false,
                true,
                "binary",
                3,
                3,
                2,
                0,
                0.5,
                Soft,
            ),
            (
                "negative",
                "observing",
                "observing",
                true,
                false,
                "binary",
                3,
                3,
                0,
                2,
                -0.5,
                Soft,
            ),
            (
                "numeric",
                "observing",
                "observing",
                true,
                false,
                "numeric",
                3,
                3,
                2,
                0,
                0.5,
                None,
            ),
            (
                "few-archives",
                "observing",
                "observing",
                true,
                false,
                "binary",
                2,
                3,
                2,
                0,
                0.5,
                None,
            ),
            (
                "few-results",
                "observing",
                "observing",
                true,
                false,
                "binary",
                3,
                2,
                2,
                0,
                0.5,
                None,
            ),
            (
                "few-positive",
                "observing",
                "observing",
                true,
                false,
                "binary",
                3,
                3,
                1,
                2,
                0.5,
                None,
            ),
            (
                "few-negative",
                "observing",
                "observing",
                true,
                false,
                "binary",
                3,
                3,
                2,
                1,
                -0.5,
                None,
            ),
            (
                "insufficient",
                "observing",
                "insufficient_evidence",
                true,
                false,
                "binary",
                3,
                3,
                2,
                0,
                0.5,
                None,
            ),
            (
                "retired", "promoted", "retired", true, false, "binary", 3, 3, 2, 0, 0.5, None,
            ),
            (
                "theme",
                "observing",
                "observing",
                true,
                false,
                "binary",
                3,
                3,
                2,
                0,
                0.5,
                None,
            ),
            (
                "metadata",
                "observing",
                "observing",
                true,
                false,
                "binary",
                3,
                3,
                2,
                0,
                0.5,
                None,
            ),
        ] {
            let mut conditions = insert_status_rule(
                &pool,
                id,
                "user-1",
                "learned_cold_start",
                enabled,
                auto_paused,
            )
            .await;
            if id == "theme" || id == "metadata" {
                conditions = json!({"feature": if id == "theme" { "theme:sample" } else { "tag:artist:sample" }, "operator":"eq", "value":1}).to_string();
                sqlx::query("UPDATE preference_rules SET conditions_json=? WHERE id=?")
                    .bind(&conditions)
                    .bind(id)
                    .execute(&pool)
                    .await
                    .unwrap();
            }
            insert_status_candidate(
                &pool,
                id,
                "user-1",
                &conditions,
                status,
                evidence,
                "cold_start_v1",
            )
            .await;
            sqlx::query("UPDATE preference_rule_candidates SET feature_kind=?, unique_archive_count=?, informative_result_count=?, positive_support=?, negative_support=?, lift=?, evidence_json=? WHERE id=?")
                .bind(kind).bind(archives).bind(informative).bind(positive).bind(negative).bind(lift)
                .bind(json!({"softLift": if lift > 0.0 { -0.15 } else { 0.15 }}).to_string()).bind(id).execute(&pool).await.unwrap();
            // Deliberately reverse the persisted action from current soft evidence.
            sqlx::query(
                "UPDATE preference_rules SET action=?, confidence_threshold=0.99 WHERE id=?",
            )
            .bind(if lift > 0.0 { "downrank" } else { "keep" })
            .bind(id)
            .execute(&pool)
            .await
            .unwrap();
            let service = PreferenceDecisionService::new(pool.clone());
            let rule = service.get_rule("user-1", id).await.unwrap().unwrap();
            assert_eq!(rule.impact, expected, "{id}");
            if expected == Soft {
                assert_eq!(
                    rule.effective_action.as_deref(),
                    Some(if lift > 0.0 { "keep" } else { "downrank" }),
                    "{id}"
                );
                assert!(rule.soft_lift.unwrap().abs() <= 0.15 + f64::EPSILON);
            } else if expected != Formal {
                assert!(rule.effective_action.is_none(), "{id}");
            }
        }
    }

    #[tokio::test]
    async fn insufficient_positive_evidence_still_participates_as_related_seed() {
        let pool = rule_status_test_pool().await;
        let conditions = insert_status_rule(
            &pool,
            "related",
            "user-1",
            "learned_cold_start",
            false,
            false,
        )
        .await;
        insert_status_candidate(
            &pool,
            "related",
            "user-1",
            &conditions,
            "observing",
            "insufficient_evidence",
            "cold_start_v1",
        )
        .await;
        sqlx::query("UPDATE preference_rule_candidates SET feature_kind='binary', positive_support=1, negative_support=0, evidence_json=? WHERE id='related'")
            .bind(json!({"candidateNet":1.0,"baselineNet":0.0}).to_string()).execute(&pool).await.unwrap();
        let rule = PreferenceDecisionService::new(pool.clone())
            .get_rule("user-1", "related")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(rule.impact, PreferenceRuleImpact::Related);
        assert_eq!(rule.impact_reason, "related_seed");
        assert!(rule.effective_action.is_none());
        assert!(rule.soft_lift.is_none());
    }

    #[tokio::test]
    async fn rule_impacts_scope_all_candidates_without_stale_preferred_row_or_duplicates() {
        use PreferenceRuleImpact::*;
        let pool = rule_status_test_pool().await;
        let conditions =
            insert_status_rule(&pool, "sample", "user-1", "learned_cold_start", true, false).await;
        for (id, user, source, status, evidence) in [
            ("other", "user-2", "cold_start_v1", "promoted", "eligible"),
            ("legacy", "user-1", "legacy", "promoted", "eligible"),
            (
                "stale-preferred",
                "user-1",
                "cold_start_v1",
                "promoted",
                "eligible",
            ),
            (
                "fresh-soft",
                "user-1",
                "cold_start_v1",
                "observing",
                "observing",
            ),
            (
                "new-insufficient",
                "user-1",
                "cold_start_v1",
                "observing",
                "insufficient_evidence",
            ),
        ] {
            insert_status_candidate(&pool, id, user, &conditions, status, evidence, source).await;
        }
        sqlx::query(
            "UPDATE preference_rule_candidates SET evidence_json=? WHERE id='stale-preferred'",
        )
        .bind(json!({"explicitLikeSnapshot":"outdated"}).to_string())
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("UPDATE preference_rule_candidates SET feature_kind='binary', unique_archive_count=3, informative_result_count=3, positive_support=2, lift=0.5 WHERE id='fresh-soft'")
            .execute(&pool).await.unwrap();
        let service = PreferenceDecisionService::new(pool.clone());
        let rules = service.list_rules("user-1").await.unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].impact, Soft);
        assert_eq!(rules[0].effective_action.as_deref(), Some("keep"));
        insert_status_candidate(
            &pool,
            "second-soft",
            "user-1",
            &conditions,
            "observing",
            "observing",
            "cold_start_v1",
        )
        .await;
        sqlx::query("UPDATE preference_rule_candidates SET feature_kind='binary', unique_archive_count=3, informative_result_count=3, negative_support=2, lift=-0.25 WHERE id='second-soft'").execute(&pool).await.unwrap();
        let combined = service.get_rule("user-1", "sample").await.unwrap().unwrap();
        let expected_lift = (1.0
            + super::super::learning::observing_soft_lift(3, 3, 2, 0, 0.5).unwrap())
            * (1.0 + super::super::learning::observing_soft_lift(3, 3, 0, 2, -0.25).unwrap())
            - 1.0;
        assert_eq!(combined.impact, Soft);
        assert!((combined.soft_lift.unwrap() - expected_lift).abs() < 1e-10);
        assert_eq!(combined.effective_action.as_deref(), Some("keep"));
        assert_eq!(service.list_rules("user-1").await.unwrap().len(), 1);
        sqlx::query("DELETE FROM preference_rule_candidates WHERE id='second-soft'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .get_rule("user-1", "sample")
                .await
                .unwrap()
                .unwrap()
                .impact,
            Soft
        );
        assert!(service.list_rules("user-2").await.unwrap().is_empty());
        sqlx::query("UPDATE preference_rule_candidates SET evidence_json=? WHERE id='fresh-soft'")
            .bind(json!({"explicitLikeSnapshot":"outdated"}).to_string())
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .get_rule("user-1", "sample")
                .await
                .unwrap()
                .unwrap()
                .impact,
            None
        );
        sqlx::query("UPDATE preference_rule_candidates SET evidence_json='{}', status='promoted', evidence_state='eligible' WHERE id='fresh-soft'")
            .execute(&pool).await.unwrap();
        assert_eq!(
            service
                .get_rule("user-1", "sample")
                .await
                .unwrap()
                .unwrap()
                .impact,
            Formal
        );
        sqlx::query("DELETE FROM preference_rule_candidates WHERE user_id='user-1' AND source='cold_start_v1'").execute(&pool).await.unwrap();
        assert_eq!(
            service
                .get_rule("user-1", "sample")
                .await
                .unwrap()
                .unwrap()
                .impact,
            None
        );
    }

    #[tokio::test]
    async fn rule_status_uses_current_evidence_not_enabled_alone() {
        use PreferenceRuleStatus::*;
        let pool = rule_status_test_pool().await;
        let cases = [
            (
                "active",
                true,
                false,
                Some(("promoted", "eligible")),
                Active,
            ),
            (
                "paused",
                false,
                false,
                Some(("promoted", "eligible")),
                Paused,
            ),
            (
                "observing-enabled",
                true,
                false,
                Some(("observing", "observing")),
                Observing,
            ),
            (
                "observing-disabled",
                false,
                false,
                Some(("observing", "observing")),
                Observing,
            ),
            (
                "insufficient",
                false,
                false,
                Some(("observing", "insufficient_evidence")),
                Observing,
            ),
            ("missing", true, false, None, Inactive),
            (
                "rejected",
                true,
                false,
                Some(("rejected", "eligible")),
                Inactive,
            ),
            (
                "retired",
                true,
                false,
                Some(("promoted", "retired")),
                Inactive,
            ),
            (
                "auto-paused",
                false,
                true,
                Some(("promoted", "eligible")),
                Inactive,
            ),
            (
                "inconsistent",
                true,
                false,
                Some(("observing", "eligible")),
                Inactive,
            ),
            (
                "canonical",
                true,
                false,
                Some(("promoted", "eligible")),
                Inactive,
            ),
        ];
        for (id, enabled, auto_paused, candidate, _) in cases {
            let conditions = insert_status_rule(
                &pool,
                id,
                "user-1",
                "learned_cold_start",
                enabled,
                auto_paused,
            )
            .await;
            if let Some((status, evidence)) = candidate {
                insert_status_candidate(
                    &pool,
                    id,
                    "user-1",
                    &conditions,
                    status,
                    evidence,
                    "cold_start_v1",
                )
                .await;
            }
        }
        sqlx::query("UPDATE preference_rule_candidates SET feature_kind='canonical_theme_observing' WHERE id='canonical'")
            .execute(&pool).await.unwrap();
        let service = PreferenceDecisionService::new(pool);
        let rules = service.list_rules("user-1").await.unwrap();
        assert_eq!(rules.len(), cases.len());
        for (id, _, _, _, expected) in cases {
            let listed = rules.iter().find(|rule| rule.id == id).unwrap();
            assert_eq!(listed.status, expected, "{id}");
            let fetched = service.get_rule("user-1", id).await.unwrap().unwrap();
            assert_eq!(fetched.status, expected, "get {id}");
            assert_eq!(
                serde_json::to_value(&fetched).unwrap()["status"],
                serde_json::to_value(expected).unwrap()
            );
        }
    }

    #[tokio::test]
    async fn rule_status_scopes_candidates_and_does_not_duplicate_rules() {
        use PreferenceRuleStatus::*;
        let pool = rule_status_test_pool().await;
        let conditions =
            insert_status_rule(&pool, "sample", "user-1", "learned_cold_start", true, false).await;
        insert_status_candidate(
            &pool,
            "other-user",
            "user-2",
            &conditions,
            "promoted",
            "eligible",
            "cold_start_v1",
        )
        .await;
        insert_status_candidate(
            &pool,
            "legacy",
            "user-1",
            &conditions,
            "promoted",
            "eligible",
            "legacy",
        )
        .await;
        let service = PreferenceDecisionService::new(pool.clone());
        assert_eq!(
            service
                .get_rule("user-1", "sample")
                .await
                .unwrap()
                .unwrap()
                .status,
            Inactive
        );
        assert!(service
            .get_rule("user-2", "sample")
            .await
            .unwrap()
            .is_none());
        insert_status_candidate(
            &pool,
            "current",
            "user-1",
            &conditions,
            "observing",
            "observing",
            "cold_start_v1",
        )
        .await;
        assert_eq!(
            service
                .get_rule("user-1", "sample")
                .await
                .unwrap()
                .unwrap()
                .status,
            Observing
        );
        insert_status_candidate(
            &pool,
            "eligible",
            "user-1",
            &conditions,
            "promoted",
            "eligible",
            "cold_start_v1",
        )
        .await;
        let rules = service.list_rules("user-1").await.unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0].status, Active);
        assert!(service.list_rules("user-2").await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn manual_and_legacy_statuses_and_write_responses_stay_coherent() {
        use PreferenceRuleStatus::*;
        let pool = rule_status_test_pool().await;
        for (id, source, enabled, auto_paused, expected) in [
            ("manual-active", "manual", true, false, Active),
            ("manual-paused", "manual", false, false, Paused),
            ("manual-auto", "manual", true, true, Inactive),
            ("legacy-active", "learned", true, false, Active),
            ("system", "manual", true, false, Active),
        ] {
            insert_status_rule(&pool, id, "user-1", source, enabled, auto_paused).await;
            let service = PreferenceDecisionService::new(pool.clone());
            let fetched = service.get_rule("user-1", id).await.unwrap().unwrap();
            assert_eq!(fetched.status, expected);
            assert_eq!(
                fetched.impact,
                if enabled && !auto_paused {
                    PreferenceRuleImpact::Formal
                } else {
                    PreferenceRuleImpact::Paused
                }
            );
            assert_eq!(
                fetched.effective_action.as_deref(),
                if enabled && !auto_paused {
                    Some("keep")
                } else {
                    None
                }
            );
        }
        sqlx::query("UPDATE preference_rules SET owner_role='system' WHERE id='system'")
            .execute(&pool)
            .await
            .unwrap();
        let service = PreferenceDecisionService::new(pool.clone());
        assert_eq!(service.list_rules("user-2").await.unwrap().len(), 1);
        sqlx::query("UPDATE preference_rules SET enabled=0 WHERE id='system'")
            .execute(&pool)
            .await
            .unwrap();
        assert_eq!(
            service
                .get_rule("user-2", "system")
                .await
                .unwrap()
                .unwrap()
                .status,
            Inactive
        );
        let input = PreferenceRuleInput {
            name: "Sample preference".into(),
            rule_version: "v1".into(),
            conditions: json!({"theme":"sample theme"}),
            exceptions: json!({}),
            action: "keep".into(),
            confidence_threshold: 0.85,
        };
        let created = service
            .create_rule("user-1", "user", input.clone())
            .await
            .unwrap();
        assert_eq!(created.status, Paused);
        service
            .set_enabled("user-1", "user", &created.id, true)
            .await
            .unwrap();
        let updated = service
            .update_rule("user-1", "user", &created.id, input)
            .await
            .unwrap();
        assert_eq!(updated.status, Active);
        assert_eq!(
            service
                .get_rule("user-1", &created.id)
                .await
                .unwrap()
                .unwrap()
                .status,
            Active
        );
    }

    #[test]
    fn evaluates_combinations() {
        let r = ContentAnalysisResult {
            themes: vec!["drama".into(), "betrayal".into()],
            selected_tags: vec![],
        };
        let (ok, p, _, c) =
            evaluate_condition(&json!({"all":[{"theme":"drama"},{"theme":"betrayal"}]}), &r)
                .unwrap();
        assert!(ok);
        assert!(p.is_empty());
        assert_eq!(c, 1.0);
    }
}
