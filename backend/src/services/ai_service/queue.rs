use super::*;
use sqlx::{Executor, QueryBuilder};

pub(crate) const MODEL_AVAILABILITY_WAIT_ERROR: &str = "waiting for AI model availability";
pub(crate) const TASK_QUALITY_WAIT_ERROR: &str = "waiting for AI task quality recovery";
pub(crate) const FORCED_MODEL_RETRY_ATTEMPTS: i64 = 3;

const RETIRED_THEME_JOB_ERROR: &str = "theme generation and canonicalization are retired";

fn is_retired_theme_job_type(job_type: &str) -> bool {
    matches!(
        job_type,
        CONTENT_ANALYSIS_SYNTHESIZE_JOB | CONTENT_ANALYSIS_CANONICALIZE_JOB
    )
}

/// What an enqueue request may change when the durable queue has already accepted the same
/// active work item. The unique active dedupe index remains the authority for coalescing.
#[derive(Debug, Clone, Copy)]
pub(crate) enum ActiveQueueConflict<'a> {
    Ignore,
    RaisePriority,
    RaisePriorityAndReplacePayload(&'a str),
}

/// Enqueues work through the common durable queue. An active task with the same dedupe key is
/// never duplicated; selected callers may only raise its urgency or upgrade its payload.
pub(crate) async fn enqueue_pipeline_job(
    pool: &Pool<Sqlite>,
    archive_id: Option<&str>,
    fingerprint: &str,
    job_type: &str,
    payload: &str,
    executor_lane: &str,
    profile_id: Option<&str>,
    priority: i32,
    dedupe_key: &str,
    on_active_conflict: ActiveQueueConflict<'_>,
) -> Result<bool> {
    if is_retired_theme_job_type(job_type) {
        return Ok(false);
    }
    let job_id = Uuid::new_v4().to_string();
    let mut transaction = pool.begin().await?;
    let (inserted, changed) = enqueue_pipeline_job_in_transaction(
        &mut transaction,
        &job_id,
        archive_id,
        fingerprint,
        job_type,
        payload,
        executor_lane,
        profile_id,
        priority,
        dedupe_key,
        on_active_conflict,
    )
    .await?;
    transaction.commit().await?;

    if changed {
        notify_ai_queue();
    }
    Ok(inserted)
}

/// Enqueues a job inside a caller-owned transaction. The caller commits and notifies workers.
pub(crate) async fn enqueue_pipeline_job_in_transaction(
    transaction: &mut sqlx::Transaction<'_, Sqlite>,
    job_id: &str,
    archive_id: Option<&str>,
    fingerprint: &str,
    job_type: &str,
    payload: &str,
    executor_lane: &str,
    profile_id: Option<&str>,
    priority: i32,
    dedupe_key: &str,
    on_active_conflict: ActiveQueueConflict<'_>,
) -> Result<(bool, bool)> {
    if is_retired_theme_job_type(job_type) {
        return Ok((false, false));
    }
    let inserted = sqlx::query(
        "INSERT OR IGNORE INTO ai_processing_queue \
         (id, archive_id, status, priority, attempts, job_type, payload, source_hash, dedupe_key, profile_id, executor_lane, created_at, next_run_at) \
         VALUES (?, ?, 'pending', ?, 0, ?, ?, ?, ?, ?, ?, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
    )
    .bind(job_id)
    .bind(archive_id)
    .bind(priority)
    .bind(job_type)
    .bind(payload)
    .bind(fingerprint)
    .bind(dedupe_key)
    .bind(profile_id)
    .bind(executor_lane)
    .execute(&mut **transaction)
    .await?;

    let mut changed = inserted.rows_affected() > 0;
    if inserted.rows_affected() == 0 {
        match on_active_conflict {
            ActiveQueueConflict::Ignore => {}
            ActiveQueueConflict::RaisePriority => {
                let updated = sqlx::query(
                    "UPDATE ai_processing_queue SET priority = MAX(priority, ?), \
                         status = CASE WHEN status = 'waiting_dependency' THEN 'pending' ELSE status END, \
                         started_at = CASE WHEN status = 'waiting_dependency' THEN NULL ELSE started_at END, \
                         lease_expires_at = CASE WHEN status = 'waiting_dependency' THEN NULL ELSE lease_expires_at END, \
                         next_run_at = CASE WHEN status = 'waiting_dependency' THEN CURRENT_TIMESTAMP ELSE next_run_at END, \
                         last_error = CASE WHEN status = 'waiting_dependency' THEN NULL ELSE last_error END \
                     WHERE job_type = ? AND dedupe_key = ? AND status IN ('pending', 'processing', 'waiting_dependency')",
                )
                .bind(priority)
                .bind(job_type)
                .bind(dedupe_key)
                .execute(&mut **transaction)
                .await?;
                changed = updated.rows_affected() > 0;
            }
            ActiveQueueConflict::RaisePriorityAndReplacePayload(payload) => {
                let updated = sqlx::query(
                    "UPDATE ai_processing_queue SET priority = MAX(priority, ?), payload = ?, \
                         status = CASE WHEN status = 'waiting_dependency' THEN 'pending' ELSE status END, \
                         started_at = CASE WHEN status = 'waiting_dependency' THEN NULL ELSE started_at END, \
                         lease_expires_at = CASE WHEN status = 'waiting_dependency' THEN NULL ELSE lease_expires_at END, \
                         next_run_at = CASE WHEN status = 'waiting_dependency' THEN CURRENT_TIMESTAMP ELSE next_run_at END, \
                         last_error = CASE WHEN status = 'waiting_dependency' THEN NULL ELSE last_error END \
                     WHERE job_type = ? AND dedupe_key = ? AND status IN ('pending', 'processing', 'waiting_dependency')",
                )
                .bind(priority)
                .bind(payload)
                .bind(job_type)
                .bind(dedupe_key)
                .execute(&mut **transaction)
                .await?;
                changed = updated.rows_affected() > 0;
            }
        }
    }
    Ok((inserted.rows_affected() > 0, changed))
}

// One cache is owned by one worker pool and owns its database handle. No global pool-identity
// registry is needed, so creating a pool during a settings save cannot miss invalidation.
struct AiWorkerSettingsCache {
    pool: Pool<Sqlite>,
    snapshot: tokio::sync::Mutex<Option<(u64, Arc<AISettings>)>>,
    #[cfg(test)]
    loads: std::sync::atomic::AtomicUsize,
}

impl AiWorkerSettingsCache {
    fn new(pool: Pool<Sqlite>) -> Self {
        Self {
            pool,
            snapshot: tokio::sync::Mutex::new(None),
            #[cfg(test)]
            loads: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    async fn get(&self, signal: &AiQueueSignal) -> Result<(u64, Arc<AISettings>)> {
        let mut snapshot = self.snapshot.lock().await;
        loop {
            let revision = signal.settings_revision();
            if let Some((cached_revision, settings)) = snapshot.as_ref() {
                if *cached_revision == revision {
                    return Ok((revision, Arc::clone(settings)));
                }
            }
            #[cfg(test)]
            self.loads
                .fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let settings = Arc::new(load_ai_settings(&self.pool).await?);
            if signal.settings_revision() != revision {
                continue;
            }
            *snapshot = Some((revision, Arc::clone(&settings)));
            return Ok((revision, settings));
        }
    }
}

/// Starts the durable project-wide worker pool. The historical table is retained as
/// `ai_processing_queue` for migration compatibility, but it now schedules LLM, OCR, plugin,
/// and orchestration work through one lease/retry state machine.
pub fn spawn_job_worker(pool: Pool<Sqlite>) {
    let signal = ai_queue_signal().clone();
    let reaper_pool = pool.clone();
    tokio::spawn(async move {
        match retire_theme_jobs(&reaper_pool).await {
            Ok(retired) if retired > 0 => {
                tracing::info!(retired, "retired queued theme jobs")
            }
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "theme job retirement on startup failed"),
        }
        match recover_waiting_dependency_jobs(&reaper_pool).await {
            Ok(recovered) if recovered > 0 => notify_ai_queue(),
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(%error, "AI dependency recovery on startup failed")
            }
        }
        run_ai_lease_reaper(reaper_pool).await;
    });

    let scheduler_pool = pool.clone();
    let scheduler_signal = signal.clone();
    tokio::spawn(async move {
        run_ai_retry_scheduler(scheduler_pool, scheduler_signal).await;
    });

    let settings_cache = Arc::new(AiWorkerSettingsCache::new(pool.clone()));
    for executor_lane in crate::models::AI_EXECUTOR_LANES {
        for slot in 0..MAX_AI_WORKERS_PER_LANE {
            let supervisor_pool = pool.clone();
            let supervisor_cache = Arc::clone(&settings_cache);
            let worker_signal = signal.clone();
            tokio::spawn(async move {
                loop {
                    let worker_pool = supervisor_pool.clone();
                    let cache = Arc::clone(&supervisor_cache);
                    let signal = worker_signal.clone();
                    match tokio::spawn(async move {
                        run_ai_worker(worker_pool, executor_lane, slot, signal, cache).await
                    })
                    .await
                    {
                        Ok(()) => warn!(
                            executor_lane,
                            slot, "AI worker stopped unexpectedly; restarting"
                        ),
                        Err(err) => {
                            tracing::error!(executor_lane, slot, error = %err, "AI worker panicked; restarting")
                        }
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            });
        }
    }
}

async fn run_ai_worker(
    pool: Pool<Sqlite>,
    executor_lane: &'static str,
    slot: usize,
    signal: Arc<AiQueueSignal>,
    settings_cache: Arc<AiWorkerSettingsCache>,
) {
    // Drain work that was persisted before this process started, then block until a producer or
    // the retry scheduler signals new work. The first pass is intentionally unconditional so a
    // restart never depends on an in-memory notification that no longer exists.
    loop {
        let notified = signal.work.notified();
        tokio::pin!(notified);
        // Register before querying SQLite so an enqueue racing with an empty claim cannot be lost.
        notified.as_mut().enable();

        let (settings_revision, settings) = match settings_cache.get(&signal).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                warn!("AI worker settings load failed: {error:#}");
                tokio::select! {
                    _ = notified => {}
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
                continue;
            }
        };
        let worker_limit = settings
            .execution
            .lanes
            .limit_for_lane(executor_lane)
            .expect("worker was started for a known executor lane")
            .clamp(1, MAX_AI_WORKERS_PER_LANE);
        if slot >= worker_limit {
            // Job arrivals must not wake disabled slots or make them query settings. A settings
            // save advances the revision and wakes them immediately, including a racing save.
            signal.settings_changed_since(settings_revision).await;
            continue;
        }

        match process_next_job_for_lane_with_settings(&pool, &settings, Some(executor_lane)).await {
            Ok(true) => continue,
            Ok(false) => notified.await,
            Err(err) => {
                if is_sqlite_lock_conflict(&err) {
                    // A queue notification is not evidence that a write lock was released.
                    // Do not let enqueue bursts bypass the minimum retry delay.
                    tracing::debug!(%err, executor_lane, slot, "AI queue writer busy; backing off");
                    tokio::time::sleep(Duration::from_millis(rand::random_range(50..=150))).await;
                } else {
                    warn!("AI worker iteration failed: {err:#}");
                    tokio::select! {
                        _ = notified => {}
                        _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                    }
                }
            }
        }
    }
}

fn is_sqlite_lock_conflict(error: &anyhow::Error) -> bool {
    error
        .downcast_ref::<sqlx::Error>()
        .and_then(sqlx::Error::as_database_error)
        .and_then(|error| error.code())
        .and_then(|code| code.parse::<i32>().ok())
        .is_some_and(|code| matches!(code & 0xff, 5 | 6))
}

/// Runs one job at most. Public to make the queue behavior testable without a background worker.
pub async fn process_next_job(pool: &Pool<Sqlite>) -> Result<bool> {
    let settings = load_ai_settings(pool).await?;
    process_next_job_with_settings(pool, &settings).await
}

async fn process_next_job_with_settings(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
) -> Result<bool> {
    process_next_job_for_lane_with_settings(pool, settings, None).await
}

async fn process_next_job_for_lane_with_settings(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    executor_lane: Option<&str>,
) -> Result<bool> {
    let Some(job) =
        claim_next_job_for_lane_excluding_with_settings(pool, executor_lane, None, settings)
            .await?
    else {
        return Ok(false);
    };
    let request_context = AIRequestContext::from_job(&job);
    enum QueueOutcome {
        Complete,
        Skipped(&'static str),
        WaitingDependency(crate::services::content_analysis::service::WorkflowDependency),
        Failed(TitleTranslationJobError),
    }

    let mut execution_settings = None;
    let outcome = match job.job_type.as_str() {
        TITLE_TRANSLATION_JOB | TITLE_LANGUAGE_DETECTION_JOB | TAG_LOCALIZATION_JOB => {
            if matches!(
                job.job_type.as_str(),
                TITLE_TRANSLATION_JOB | TITLE_LANGUAGE_DETECTION_JOB
            ) && !settings.features.title_translation.enabled
            {
                QueueOutcome::Failed(TitleTranslationJobError::permanent(
                    "Title translation is disabled",
                ))
            } else if job.job_type == TAG_LOCALIZATION_JOB
                && !settings.features.tag_localization.enabled
            {
                QueueOutcome::Failed(TitleTranslationJobError::permanent(
                    "Tag localization is disabled",
                ))
            } else {
                let Some(job_settings) = select_available_job_settings(
                    pool,
                    settings,
                    job.profile_id.as_deref(),
                    &job.job_type,
                )
                .await?
                else {
                    defer_job_type_for_unavailable_models(pool, settings, &job).await?;
                    return Ok(false);
                };
                let job_settings = apply_quality_retry_variant(job_settings, &job);
                if !update_job_profile(
                    pool,
                    &job.id,
                    &job.attempt_id,
                    &job_settings.active_profile_id,
                )
                .await?
                {
                    return Ok(true);
                }
                execution_settings = Some(job_settings.clone());
                if job.job_type == TITLE_TRANSLATION_JOB {
                    process_title_translation_job(pool, &job_settings, &job, &request_context)
                        .await
                        .map(|_| QueueOutcome::Complete)
                        .unwrap_or_else(QueueOutcome::Failed)
                } else if job.job_type == TITLE_LANGUAGE_DETECTION_JOB {
                    process_title_language_detection_job(
                        pool,
                        &job_settings,
                        &job,
                        &request_context,
                    )
                    .await
                    .map(|_| QueueOutcome::Complete)
                    .unwrap_or_else(QueueOutcome::Failed)
                } else {
                    process_tag_localization_job(pool, &job_settings, &job, &request_context)
                        .await
                        .map(|_| QueueOutcome::Complete)
                        .unwrap_or_else(QueueOutcome::Failed)
                }
            }
        }
        TAG_RELATION_JEV_JOB => {
            if !tag_relation_is_available(settings) {
                QueueOutcome::Failed(TitleTranslationJobError::permanent(
                    "JEV tag relation is disabled or unconfigured",
                ))
            } else {
                let prepared = match prepare_tag_relation_job(pool, settings, &job).await {
                    Ok(Some(batch)) => batch,
                    Ok(None) => {
                        settle_job(
                            pool,
                            &job.id,
                            &job.attempt_id,
                            "skipped",
                            Some(
                                "Scoring input or configuration changed; no provider request sent",
                            ),
                        )
                        .await?;
                        crate::services::recommendations::tag_cooccurrence::notify_tag_relation_reconciliation_worker();
                        return Ok(true);
                    }
                    Err(error) => {
                        let error = classify_workflow_error(&error);
                        fail_or_retry_job(
                            pool,
                            settings,
                            None,
                            &job.id,
                            &job.attempt_id,
                            &job.job_type,
                            None,
                            None,
                            &error,
                        )
                        .await?;
                        return Ok(true);
                    }
                };
                let Some(selected) =
                    select_available_tag_relation_job_settings(pool, settings, &job.job_type)
                        .await?
                else {
                    defer_job_type_for_unavailable_models(pool, settings, &job).await?;
                    return Ok(false);
                };
                let selected = apply_quality_retry_variant(selected, &job);
                let selected = settings_for_task_execution(&selected, AIWorkflowTask::TagRelation);
                execution_settings = Some(selected.clone());
                match process_tag_relation_jev_job(
                    pool,
                    &selected,
                    &job,
                    &request_context,
                    prepared,
                )
                .await
                {
                    Ok(TagRelationJobOutcome::Scored) => QueueOutcome::Complete,
                    Ok(TagRelationJobOutcome::Discarded) => {
                        if is_current_job_attempt(pool, &job.id, &job.attempt_id).await? {
                            clear_provider_cooldown_after_success_for_job(
                                pool,
                                &selected,
                                &job.job_type,
                            )
                            .await?;
                        }
                        QueueOutcome::Skipped("Scoring input changed before the result was saved")
                    }
                    Err(error) => QueueOutcome::Failed(classify_workflow_error(&error)),
                }
            }
        }
        CONTENT_ANALYSIS_RECONCILE_JOB
        | OCR_EXTRACT_JOB
        | METADATA_EXTRACT_JOB
        | AUTO_TAGGING_JOB => {
            let uses_provider = matches!(job.job_type.as_str(), AUTO_TAGGING_JOB);
            let job_settings = if uses_provider {
                let Some(selected) = select_available_job_settings(
                    pool,
                    settings,
                    job.profile_id.as_deref(),
                    &job.job_type,
                )
                .await?
                else {
                    defer_job_type_for_unavailable_models(pool, settings, &job).await?;
                    return Ok(false);
                };
                let selected = apply_quality_retry_variant(selected, &job);
                if !update_job_profile(pool, &job.id, &job.attempt_id, &selected.active_profile_id)
                    .await?
                {
                    return Ok(true);
                }
                execution_settings = Some(selected.clone());
                selected
            } else {
                settings.clone()
            };
            match job.archive_id.as_deref() {
                Some(archive_id) => {
                    match crate::services::content_analysis::service::process_workflow_job(
                        pool,
                        &job_settings,
                        &job.id,
                        archive_id,
                        job.source_hash.as_deref(),
                        &job.job_type,
                        &request_context,
                    )
                    .await
                    {
                        Ok(crate::services::content_analysis::service::WorkflowJobResult::Completed) => {
                            QueueOutcome::Complete
                        }
                        Ok(crate::services::content_analysis::service::WorkflowJobResult::WaitingDependency(
                            dependency,
                        )) => {
                            QueueOutcome::WaitingDependency(dependency)
                        }
                        Err(err) => QueueOutcome::Failed(classify_workflow_error(&err)),
                    }
                }
                None => QueueOutcome::Failed(TitleTranslationJobError::permanent(format!(
                    "archive-bound job `{}` has no archive id",
                    job.job_type
                ))),
            }
        }
        unexpected => QueueOutcome::Failed(TitleTranslationJobError::permanent(format!(
            "unsupported background job type `{unexpected}`"
        ))),
    };
    match outcome {
        QueueOutcome::Skipped(reason) => {
            settle_job(pool, &job.id, &job.attempt_id, "skipped", Some(reason)).await?;
        }
        QueueOutcome::Complete => {
            if let Some(execution_settings) = execution_settings.as_ref() {
                if is_current_job_attempt(pool, &job.id, &job.attempt_id).await? {
                    clear_provider_cooldown_after_success_for_job(
                        pool,
                        execution_settings,
                        &job.job_type,
                    )
                    .await?;
                }
            }
            complete_job(pool, &job.id, &job.attempt_id).await?;
            notify_downstream_after_queue_outcome(pool, &job).await?;
        }
        QueueOutcome::WaitingDependency(dependency) => {
            defer_job_for_dependency(pool, &job.id, &job.attempt_id, &dependency).await?;
        }
        QueueOutcome::Failed(err) => {
            // A non-provider failure means the selected model answered far enough for the
            // workflow to classify the result. Do not let a half-open probe remain reserved
            // when the task itself, rather than the model, needs a retry.
            if err.retry_policy != RetryPolicy::ProviderCooldown {
                if let Some(execution_settings) = execution_settings.as_ref() {
                    if is_current_job_attempt(pool, &job.id, &job.attempt_id).await? {
                        clear_provider_cooldown_after_success_for_job(
                            pool,
                            execution_settings,
                            &job.job_type,
                        )
                        .await?;
                    }
                }
            }
            fail_or_retry_job(
                pool,
                settings,
                execution_settings.as_ref(),
                &job.id,
                &job.attempt_id,
                &job.job_type,
                job.archive_id.as_deref(),
                job.source_hash.as_deref(),
                &err,
            )
            .await?;
            notify_downstream_after_queue_outcome(pool, &job).await?;
        }
    }
    if job.job_type == TAG_RELATION_JEV_JOB {
        let terminal =
            sqlx::query_scalar::<_, String>("SELECT status FROM ai_processing_queue WHERE id = ?")
                .bind(&job.id)
                .fetch_optional(pool)
                .await?
                .is_some_and(|status| {
                    matches!(status.as_str(), "completed" | "failed" | "skipped")
                });
        if terminal {
            crate::services::recommendations::tag_cooccurrence::
                notify_tag_relation_reconciliation_worker();
        }
    }
    Ok(true)
}

fn classify_workflow_error(error: &anyhow::Error) -> TitleTranslationJobError {
    if error
        .downcast_ref::<TagRelationJobValidationError>()
        .is_some()
    {
        return TitleTranslationJobError::permanent(error.to_string());
    }
    if let Some(provider_error) = error.downcast_ref::<ProviderRequestError>() {
        return TitleTranslationJobError::provider_unavailable(
            provider_error.to_string(),
            provider_error.retry_after_seconds(),
        );
    }
    if error
        .downcast_ref::<crate::services::content_analysis::service::InvalidWorkflowModelOutput>()
        .is_some()
    {
        return TitleTranslationJobError::limited(error.to_string());
    }
    TitleTranslationJobError::retryable(error.to_string())
}

fn workflow_task_for_job_type(job_type: &str) -> Option<AIWorkflowTask> {
    match job_type {
        TITLE_TRANSLATION_JOB | TITLE_LANGUAGE_DETECTION_JOB => {
            Some(AIWorkflowTask::TitleLocalization)
        }
        TAG_LOCALIZATION_JOB => Some(AIWorkflowTask::TagLocalization),
        AUTO_TAGGING_JOB => Some(AIWorkflowTask::TagGeneration),
        TAG_RELATION_JEV_JOB => Some(AIWorkflowTask::TagRelation),
        _ => None,
    }
}

fn apply_quality_retry_variant(settings: AISettings, job: &ClaimedJob) -> AISettings {
    workflow_task_for_job_type(&job.job_type)
        .map(|task| settings_for_task_quality_retry(&settings, task, job.quality_retry))
        .unwrap_or(settings)
}

/// The task's current profile is preferred so a retry stays with the fallback that was selected
/// for it. Other enabled profiles follow the configured list order.
fn enabled_profile_ids_in_failover_order(
    settings: &AISettings,
    preferred_profile_id: Option<&str>,
) -> Vec<String> {
    let preferred_profile_id = preferred_profile_id.unwrap_or(&settings.active_profile_id);
    let mut profile_ids = Vec::with_capacity(settings.profiles.len());
    if settings
        .profiles
        .iter()
        .any(|profile| profile.id == preferred_profile_id && profile.enabled)
    {
        profile_ids.push(preferred_profile_id.to_string());
    }
    profile_ids.extend(
        settings
            .profiles
            .iter()
            .filter(|profile| profile.enabled && profile.id != preferred_profile_id)
            .map(|profile| profile.id.clone()),
    );
    profile_ids
}

async fn select_available_job_settings(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    preferred_profile_id: Option<&str>,
    job_type: &str,
) -> Result<Option<AISettings>> {
    let profile_ids = enabled_profile_ids_in_failover_order(settings, preferred_profile_id);
    for profile_id in &profile_ids {
        let profile_settings = settings_for_profile(settings, Some(&profile_id))?;
        if provider_is_available(pool, &profile_settings).await? {
            clear_forced_model_attempt(pool, job_type).await?;
            return Ok(Some(profile_settings));
        }
    }
    // A forced continue is deliberately one probe only. It does not clear the model cooldown or
    // release the rest of the queue, so an operator cannot accidentally replay a whole backlog.
    if consume_forced_model_attempt(pool, job_type).await? {
        if let Some(profile_id) =
            earliest_recovering_profile_id(pool, settings, &profile_ids).await?
        {
            return settings_for_profile(settings, Some(&profile_id)).map(Some);
        }
    }
    Ok(None)
}

async fn select_available_tag_relation_job_settings(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    job_type: &str,
) -> Result<Option<AISettings>> {
    if !tag_relation_is_available(settings) {
        return Ok(None);
    }
    let selected = settings_for_task_execution(settings, AIWorkflowTask::TagRelation);
    if provider_is_available_for_job(pool, settings, job_type).await? {
        clear_forced_model_attempt(pool, job_type).await?;
        return Ok(Some(selected));
    }
    if consume_forced_model_attempt(pool, job_type).await? {
        return Ok(Some(selected));
    }
    Ok(None)
}

async fn update_job_profile(
    pool: &Pool<Sqlite>,
    job_id: &str,
    attempt_id: &str,
    profile_id: &str,
) -> Result<bool> {
    let updated = sqlx::query(
        "UPDATE ai_processing_queue SET profile_id = ? \
         WHERE id = ? AND status = 'processing' \
           AND EXISTS (SELECT 1 FROM ai_job_attempts attempt \
                       WHERE attempt.id = ? AND attempt.job_id = ai_processing_queue.id \
                         AND attempt.finished_at IS NULL)",
    )
    .bind(profile_id)
    .bind(job_id)
    .bind(attempt_id)
    .execute(pool)
    .await?;
    Ok(updated.rows_affected() == 1)
}

async fn defer_job_type_for_unavailable_models(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    job: &ClaimedJob,
) -> Result<()> {
    let available_at = if job.job_type == TAG_RELATION_JEV_JOB {
        earliest_jev_model_recheck_at(pool, settings).await?
    } else {
        earliest_model_recheck_at(pool, settings, job.profile_id.as_deref()).await?
    };
    let error = format!("{MODEL_AVAILABILITY_WAIT_ERROR} until {available_at}");
    let mut transaction = pool.begin().await?;
    let current = sqlx::query(
        "UPDATE ai_processing_queue SET status = 'pending', started_at = NULL, lease_expires_at = NULL, \
         next_run_at = ?, last_error = ? WHERE id = ? AND status = 'processing' \
           AND EXISTS (SELECT 1 FROM ai_job_attempts attempt \
                       WHERE attempt.id = ? AND attempt.job_id = ai_processing_queue.id \
                         AND attempt.finished_at IS NULL)",
    )
    .bind(available_at)
    .bind(&error)
    .bind(&job.id)
    .bind(&job.attempt_id)
    .execute(&mut *transaction)
    .await?;
    if current.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(());
    }
    // Do not let every worker claim and defer a different item from the same task type. All work
    // that is ready now waits together until a model can be tried again.
    sqlx::query(
        "UPDATE ai_processing_queue SET next_run_at = ?, last_error = ? \
         WHERE job_type = ? AND status = 'pending' \
           AND (next_run_at IS NULL OR julianday(next_run_at) <= julianday('now'))",
    )
    .bind(available_at)
    .bind(&error)
    .bind(&job.job_type)
    .execute(&mut *transaction)
    .await?;
    finish_job_attempt(
        &mut *transaction,
        &job.id,
        &job.attempt_id,
        "waiting_model",
        Some(&error),
    )
    .await?;
    transaction.commit().await?;
    ai_queue_signal().scheduler.notify_one();
    Ok(())
}

async fn defer_job_for_dependency(
    pool: &Pool<Sqlite>,
    job_id: &str,
    attempt_id: &str,
    dependency: &crate::services::content_analysis::service::WorkflowDependency,
) -> Result<()> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE ai_processing_queue SET status = 'waiting_dependency', attempts = CASE WHEN attempts > 0 THEN attempts - 1 ELSE 0 END, \
         started_at = NULL, lease_expires_at = NULL, next_run_at = NULL, last_error = 'waiting for dependency' \
         WHERE id = ? AND status = 'processing' \
           AND EXISTS (SELECT 1 FROM ai_job_attempts attempt \
                       WHERE attempt.id = ? AND attempt.job_id = ai_processing_queue.id \
                         AND attempt.finished_at IS NULL \
                         AND attempt.id = (SELECT active.id FROM ai_job_attempts active \
                                           WHERE active.job_id = ai_processing_queue.id \
                                             AND active.finished_at IS NULL \
                                           ORDER BY active.attempt_number DESC LIMIT 1))",
    )
    .bind(job_id)
    .bind(attempt_id)
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(());
    }

    let dependency_is_waiting =
        crate::services::content_analysis::service::workflow_dependency_is_waiting(
            &mut *transaction,
            dependency,
        )
        .await?;
    let status = if dependency_is_waiting {
        "waiting_dependency"
    } else {
        "pending"
    };
    let updated = sqlx::query(
        "UPDATE ai_processing_queue SET status = ?, started_at = NULL, lease_expires_at = NULL, \
         next_run_at = CASE WHEN ? = 'pending' THEN CURRENT_TIMESTAMP ELSE NULL END, \
         last_error = CASE WHEN ? = 'pending' THEN NULL ELSE 'waiting for dependency' END \
         WHERE id = ? AND status = 'waiting_dependency' \
           AND EXISTS (SELECT 1 FROM ai_job_attempts attempt \
                       WHERE attempt.id = ? AND attempt.job_id = ai_processing_queue.id \
                         AND attempt.finished_at IS NULL)",
    )
    .bind(status)
    .bind(status)
    .bind(status)
    .bind(job_id)
    .bind(attempt_id)
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(());
    }
    finish_job_attempt(
        &mut *transaction,
        job_id,
        attempt_id,
        "waiting_dependency",
        None,
    )
    .await?;
    transaction.commit().await?;
    if !dependency_is_waiting {
        notify_ai_queue();
    }
    Ok(())
}

fn dependency_archive_ids(job: &ClaimedJob) -> Vec<String> {
    let mut archive_ids = job.archive_id.iter().cloned().collect::<Vec<_>>();
    if job.job_type == TITLE_LANGUAGE_DETECTION_JOB {
        if let Some(items) = job
            .payload
            .as_deref()
            .and_then(|payload| serde_json::from_str::<Value>(payload).ok())
            .and_then(|payload| payload.get("items").cloned())
            .and_then(|items| items.as_array().cloned())
        {
            archive_ids.extend(items.iter().filter_map(|item| {
                item.get("archiveId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                    .map(str::to_string)
            }));
        }
    }
    archive_ids.sort();
    archive_ids.dedup();
    archive_ids
}

fn is_dependency_producer(job_type: &str) -> bool {
    matches!(
        job_type,
        TITLE_TRANSLATION_JOB
            | TITLE_LANGUAGE_DETECTION_JOB
            | METADATA_EXTRACT_JOB
            | OCR_EXTRACT_JOB
            | AUTO_TAGGING_JOB
    )
}

async fn wake_waiting_dependency_jobs(pool: &Pool<Sqlite>, archive_ids: &[String]) -> Result<u64> {
    if archive_ids.is_empty() {
        return Ok(0);
    }
    let mut query = QueryBuilder::<Sqlite>::new(
        "UPDATE ai_processing_queue SET status = 'pending', started_at = NULL, \
         lease_expires_at = NULL, next_run_at = CURRENT_TIMESTAMP, last_error = NULL \
         WHERE status = 'waiting_dependency' \
           AND job_type IN ('content_analysis_reconcile', 'auto_tagging') \
           AND archive_id IN (",
    );
    {
        let mut separated = query.separated(", ");
        for archive_id in archive_ids {
            separated.push_bind(archive_id);
        }
    }
    query.push(")");
    let updated = query.build().execute(pool).await?;
    Ok(updated.rows_affected())
}

async fn recover_waiting_dependency_jobs(pool: &Pool<Sqlite>) -> Result<u64> {
    let updated = sqlx::query(
        "UPDATE ai_processing_queue SET status = 'pending', started_at = NULL,
         lease_expires_at = NULL, next_run_at = CURRENT_TIMESTAMP, last_error = NULL
         WHERE status = 'waiting_dependency'
           AND job_type IN ('content_analysis_reconcile', 'auto_tagging')",
    )
    .execute(pool)
    .await?;
    Ok(updated.rows_affected())
}

async fn retire_theme_jobs(pool: &Pool<Sqlite>) -> Result<u64> {
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "UPDATE ai_job_attempts
         SET finished_at = CURRENT_TIMESTAMP, outcome = 'retired', error = ?
         WHERE finished_at IS NULL
           AND job_id IN (
               SELECT id FROM ai_processing_queue
               WHERE job_type IN (?, ?)
                 AND status IN ('pending', 'processing', 'waiting_dependency')
           )",
    )
    .bind(RETIRED_THEME_JOB_ERROR)
    .bind(CONTENT_ANALYSIS_SYNTHESIZE_JOB)
    .bind(CONTENT_ANALYSIS_CANONICALIZE_JOB)
    .execute(&mut *transaction)
    .await?;
    let retired = sqlx::query(
        "UPDATE ai_processing_queue
         SET status = 'failed', completed_at = CURRENT_TIMESTAMP,
             started_at = NULL, lease_expires_at = NULL, next_run_at = NULL,
             last_error = ?
         WHERE job_type IN (?, ?)
           AND status IN ('pending', 'processing', 'waiting_dependency')",
    )
    .bind(RETIRED_THEME_JOB_ERROR)
    .bind(CONTENT_ANALYSIS_SYNTHESIZE_JOB)
    .bind(CONTENT_ANALYSIS_CANONICALIZE_JOB)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    Ok(retired.rows_affected())
}

async fn notify_downstream_after_queue_outcome(
    pool: &Pool<Sqlite>,
    job: &ClaimedJob,
) -> Result<()> {
    if is_dependency_producer(&job.job_type) {
        let archive_ids = dependency_archive_ids(job);
        if wake_waiting_dependency_jobs(pool, &archive_ids).await? > 0 {
            notify_ai_queue();
        }
    }
    Ok(())
}

pub(crate) async fn release_expired_leases(pool: &Pool<Sqlite>) -> Result<u64> {
    // A process can disappear after the provider accepted a request. Keep the attempt audit
    // explicit and retry the idempotent work item once its lease expires.
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "UPDATE ai_job_attempts SET finished_at = CURRENT_TIMESTAMP, outcome = 'lease_expired', \
         error = 'worker lease expired before recording an outcome' \
         WHERE finished_at IS NULL AND job_id IN ( \
             SELECT queue.id FROM ai_processing_queue queue \
             WHERE queue.status = 'processing' AND ( \
                 (queue.lease_expires_at IS NOT NULL \
                     AND julianday(queue.lease_expires_at) < julianday('now')) \
                 OR (queue.lease_expires_at IS NULL \
                     AND (queue.started_at IS NULL \
                         OR julianday(queue.started_at) < julianday('now', '-10 minutes')) \
                     AND NOT EXISTS ( \
                     SELECT 1 FROM ai_job_attempts active \
                     WHERE active.job_id = queue.id AND active.finished_at IS NULL \
                 )) \
             ) \
         )",
    )
    .execute(&mut *transaction)
    .await?;
    let released = sqlx::query(
        "UPDATE ai_processing_queue SET status = 'pending', started_at = NULL, lease_expires_at = NULL \
         WHERE status = 'processing' AND ( \
             (lease_expires_at IS NOT NULL AND julianday(lease_expires_at) < julianday('now')) \
             OR (lease_expires_at IS NULL \
                 AND (started_at IS NULL OR julianday(started_at) < julianday('now', '-10 minutes')) \
                 AND NOT EXISTS ( \
                 SELECT 1 FROM ai_job_attempts active \
                 WHERE active.job_id = ai_processing_queue.id AND active.finished_at IS NULL \
             )) \
         )",
    )
    .execute(&mut *transaction)
    .await?;
    let released_count = released.rows_affected();
    transaction.commit().await?;
    Ok(released_count)
}

async fn run_ai_lease_reaper(pool: Pool<Sqlite>) {
    // Lease recovery is deliberately isolated from the worker hot path. It is a safety net for
    // crashed or stuck requests, not the mechanism used to notice ordinary new work.
    loop {
        match release_expired_leases(&pool).await {
            Ok(released) if released > 0 => notify_ai_queue(),
            Ok(_) => {}
            Err(error) => tracing::warn!(%error, "AI lease reaper iteration failed"),
        }
        tokio::time::sleep(Duration::from_secs(30)).await;
    }
}

async fn next_retry_delay(pool: &Pool<Sqlite>) -> Result<Option<Duration>> {
    let delay_seconds: Option<f64> = sqlx::query_scalar(
        "SELECT MIN(julianday(next_run_at) - julianday('now')) \
         FROM ai_processing_queue \
         WHERE status = 'pending' AND next_run_at IS NOT NULL \
           AND job_type NOT IN ('content_analysis_synthesize', 'content_analysis_canonicalize') \
           AND executor_lane IN ('llm', 'ocr', 'plugin', 'orchestration') \
           AND NOT EXISTS ( \
               SELECT 1 FROM ai_queue_controls control \
               WHERE control.job_type = ai_processing_queue.job_type \
                 AND control.manually_paused = 1 \
           )",
    )
    .fetch_one(pool)
    .await?;
    Ok(delay_seconds
        .map(|seconds| Duration::from_secs_f64((seconds.max(0.0) * 86_400.0).min(86_400.0))))
}

async fn run_ai_retry_scheduler(pool: Pool<Sqlite>, signal: Arc<AiQueueSignal>) {
    loop {
        let notified = signal.scheduler.notified();
        tokio::pin!(notified);
        // The scheduler can be woken by a newly scheduled retry while it is reading the current
        // minimum due time. Enable the future first so that update cannot be missed.
        notified.as_mut().enable();
        let delay = match next_retry_delay(&pool).await {
            Ok(delay) => delay,
            Err(error) => {
                tracing::warn!(%error, "AI retry scheduler query failed");
                Some(Duration::from_secs(30))
            }
        };
        match delay {
            Some(delay) if delay.is_zero() => {
                // Recheck shortly even if a notification is lost. A worker can claim the current
                // row between this query and the wakeup, exposing a different future retry that
                // needs a fresh timer.
                signal.work.notify_waiters();
                tokio::select! {
                    _ = notified => {}
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {}
                }
            }
            Some(delay) => {
                tokio::select! {
                    _ = notified => {}
                    _ = tokio::time::sleep(delay) => notify_ai_queue(),
                }
            }
            None => notified.await,
        }
    }
}

pub(crate) async fn claim_next_job(pool: &Pool<Sqlite>) -> Result<Option<ClaimedJob>> {
    claim_next_job_for_lane(pool, None).await
}

async fn claim_next_job_for_lane(
    pool: &Pool<Sqlite>,
    executor_lane: Option<&str>,
) -> Result<Option<ClaimedJob>> {
    claim_next_job_for_lane_excluding(pool, executor_lane, None).await
}

async fn claim_next_job_for_lane_excluding(
    pool: &Pool<Sqlite>,
    executor_lane: Option<&str>,
    excluded_job_type: Option<&str>,
) -> Result<Option<ClaimedJob>> {
    claim_next_job_for_lane_excluding_with_settings(
        pool,
        executor_lane,
        excluded_job_type,
        &AISettings::default(),
    )
    .await
}

async fn claim_next_job_for_lane_excluding_with_settings(
    pool: &Pool<Sqlite>,
    executor_lane: Option<&str>,
    excluded_job_type: Option<&str>,
    settings: &AISettings,
) -> Result<Option<ClaimedJob>> {
    let lease_seconds = max_ai_attempt_lease_seconds(settings).min(i64::MAX as u64) as i64;
    // SQLite cannot reliably upgrade a read snapshot to a writer when another worker
    // commits between the configuration check and the claim. Reserve the writer first.
    let mut transaction = pool.begin_with("BEGIN IMMEDIATE").await?;
    let lease_expires_at = Utc::now() + ChronoDuration::seconds(lease_seconds);
    let can_claim_jev = current_tag_relation_claim_permission(&mut transaction, settings).await?;
    let mut query = sqlx::QueryBuilder::<Sqlite>::new(
        "UPDATE ai_processing_queue SET status = 'processing', attempts = attempts + 1, started_at = CURRENT_TIMESTAMP, lease_expires_at = ",
    );
    query.push_bind(lease_expires_at).push(
        " WHERE id = ( \
         SELECT id FROM ai_processing_queue \
         WHERE status = 'pending' \
           AND (next_run_at IS NULL OR julianday(next_run_at) <= julianday('now')) \
           AND NOT EXISTS ( \
               SELECT 1 FROM ai_queue_controls control \
               WHERE control.job_type = ai_processing_queue.job_type \
                 AND control.manually_paused = 1 \
           )",
    );
    query
        .push(" AND job_type NOT IN (")
        .push_bind(CONTENT_ANALYSIS_SYNTHESIZE_JOB)
        .push(", ")
        .push_bind(CONTENT_ANALYSIS_CANONICALIZE_JOB)
        .push(")");
    if let Some(executor_lane) = executor_lane {
        query.push(" AND executor_lane = ").push_bind(executor_lane);
    }
    if let Some(excluded_job_type) = excluded_job_type {
        query.push(" AND job_type <> ").push_bind(excluded_job_type);
    }
    if !can_claim_jev {
        query
            .push(" AND job_type <> ")
            .push_bind(TAG_RELATION_JEV_JOB);
    }
    query
        .push(" ORDER BY CASE WHEN job_type = ")
        .push_bind(TITLE_LANGUAGE_DETECTION_JOB)
        .push(
            " AND EXISTS ( \
            SELECT 1 FROM ai_queue_scheduler_state \
            WHERE id = 'default' AND last_job_type = ",
        )
        .push_bind(TITLE_LANGUAGE_DETECTION_JOB)
        .push(
            ") THEN 1 ELSE 0 END, priority DESC, created_at ASC LIMIT 1 \
         ) AND status = 'pending' \
         RETURNING id, archive_id, source_hash, job_type, payload, profile_id",
        );
    let row = query.build().fetch_optional(&mut *transaction).await?;
    let Some(row) = row else {
        transaction.rollback().await?;
        return Ok(None);
    };
    let job_id = row.get::<String, _>("id");
    let attempt_id = Uuid::new_v4().to_string();
    let quality_retry = sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS (SELECT 1 FROM ai_job_attempts WHERE job_id = ? AND outcome = 'quality_retry_scheduled')",
    )
    .bind(&job_id)
    .fetch_one(&mut *transaction)
    .await?
        != 0;
    let job = ClaimedJob {
        id: job_id,
        attempt_id: attempt_id.clone(),
        archive_id: row.try_get("archive_id")?,
        source_hash: row.try_get("source_hash")?,
        job_type: row.get("job_type"),
        payload: row.try_get("payload")?,
        profile_id: row.try_get("profile_id")?,
        quality_retry,
    };
    sqlx::query(
        "INSERT INTO ai_job_attempts (id, job_id, attempt_number, started_at) \
         SELECT ?, id, COALESCE((SELECT MAX(attempt_number) FROM ai_job_attempts previous WHERE previous.job_id = ai_processing_queue.id), 0) + 1, CURRENT_TIMESTAMP \
         FROM ai_processing_queue WHERE id = ?",
    )
    .bind(&attempt_id)
    .bind(&job.id)
    .execute(&mut *transaction)
    .await?;
    sqlx::query(
        "UPDATE ai_queue_scheduler_state SET last_job_type = ?, updated_at = CURRENT_TIMESTAMP WHERE id = 'default'",
    )
    .bind(&job.job_type)
    .execute(&mut *transaction)
    .await?;
    transaction.commit().await?;
    ai_queue_signal().scheduler.notify_one();
    Ok(Some(job))
}

async fn current_tag_relation_claim_permission(
    transaction: &mut sqlx::Transaction<'_, Sqlite>,
    fallback_settings: &AISettings,
) -> Result<bool> {
    let has_settings_table = sqlx::query_scalar::<_, bool>(
        "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'settings')",
    )
    .fetch_one(&mut **transaction)
    .await?;
    if !has_settings_table {
        return Ok(tag_relation_is_available(fallback_settings));
    }

    let current_settings = load_tag_relation_settings_in_transaction(transaction).await?;
    Ok(tag_relation_is_available(&current_settings))
}

async fn complete_job(pool: &Pool<Sqlite>, job_id: &str, attempt_id: &str) -> Result<()> {
    settle_job(pool, job_id, attempt_id, "completed", None).await
}

async fn settle_job(
    pool: &Pool<Sqlite>,
    job_id: &str,
    attempt_id: &str,
    status: &str,
    skip_reason: Option<&str>,
) -> Result<()> {
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE ai_processing_queue SET status = ?, completed_at = CURRENT_TIMESTAMP, lease_expires_at = NULL, next_run_at = NULL, last_error = NULL \
         WHERE id = ? AND status = 'processing' \
           AND EXISTS (SELECT 1 FROM ai_job_attempts attempt \
                       WHERE attempt.id = ? AND attempt.job_id = ai_processing_queue.id \
                         AND attempt.finished_at IS NULL)",
    )
        .bind(status)
        .bind(job_id)
        .bind(attempt_id)
        .execute(&mut *transaction)
        .await?;
    if updated.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(());
    }
    finish_job_attempt(&mut *transaction, job_id, attempt_id, status, skip_reason).await?;
    transaction.commit().await?;
    Ok(())
}

async fn fail_or_retry_job(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    execution_settings: Option<&AISettings>,
    job_id: &str,
    attempt_id: &str,
    job_type: &str,
    archive_id: Option<&str>,
    source_hash: Option<&str>,
    error: &TitleTranslationJobError,
) -> Result<()> {
    if is_retired_theme_job_type(job_type) {
        retire_theme_jobs(pool).await?;
        return Ok(());
    }
    if !is_current_job_attempt(pool, job_id, attempt_id).await? {
        return Ok(());
    }
    let attempts: i64 = sqlx::query_scalar("SELECT attempts FROM ai_processing_queue WHERE id = ?")
        .bind(job_id)
        .fetch_one(pool)
        .await?;
    let quality_failures = if error.retry_policy == RetryPolicy::Limited {
        previous_quality_failure_count(pool, job_id).await?
    } else {
        0
    };
    // Short provider outages must not become terminal jobs merely because they last longer than
    // a few seconds. Only malformed work and repeatedly invalid model output enter the dead
    // letter state; transport/provider retries remain durable work items.
    let final_failure = error.retry_policy == RetryPolicy::Permanent
        || (error.retry_policy == RetryPolicy::Limited
            && quality_failures >= settings.execution.max_retries as i64);
    let status = if final_failure { "failed" } else { "pending" };
    let retry_delay = match error.retry_policy {
        RetryPolicy::ProviderCooldown => {
            let Some(execution_settings) = execution_settings else {
                return Err(anyhow!(
                    "provider failure did not include its execution profile"
                ));
            };
            provider_retry_delay_seconds_for_job(
                pool,
                execution_settings,
                job_type,
                error.retry_after_seconds,
            )
            .await?
        }
        RetryPolicy::Limited => task_quality_retry_delay_seconds(quality_failures + 1),
        _ => error
            .retry_after_seconds
            .unwrap_or_else(|| durable_retry_delay_seconds(attempts))
            .clamp(60, 86_400),
    };
    let retry_at = Utc::now() + ChronoDuration::seconds(retry_delay);
    let failover_profile_id = if error.retry_policy == RetryPolicy::ProviderCooldown {
        let Some(execution_settings) = execution_settings else {
            return Err(anyhow!(
                "provider failure did not include its execution profile"
            ));
        };
        block_provider_until_for_job(pool, execution_settings, job_type, retry_at, &error.message)
            .await?;
        if job_type == TAG_RELATION_JEV_JOB {
            None
        } else {
            select_available_job_settings(
                pool,
                settings,
                Some(&execution_settings.active_profile_id),
                job_type,
            )
            .await?
        }
        .map(|next| next.active_profile_id)
    } else {
        None
    };
    let next_run_at = if failover_profile_id.is_some() {
        Utc::now()
    } else {
        retry_at
    };
    let waiting_for_model = error.retry_policy == RetryPolicy::ProviderCooldown
        && failover_profile_id.is_none()
        && status == "pending";
    let waiting_for_quality = error.retry_policy == RetryPolicy::Limited && status == "pending";
    let queue_error = if waiting_for_model {
        format!(
            "{MODEL_AVAILABILITY_WAIT_ERROR} until {next_run_at}: {}",
            error.message
        )
    } else if waiting_for_quality {
        format!(
            "{TASK_QUALITY_WAIT_ERROR} until {next_run_at}: {}",
            error.message
        )
    } else {
        error.message.clone()
    };
    if !is_current_job_attempt(pool, job_id, attempt_id).await? {
        return Ok(());
    }
    let mut transaction = pool.begin().await?;
    let updated = sqlx::query(
        "UPDATE ai_processing_queue SET status = ?, profile_id = COALESCE(?, profile_id), last_error = ?, next_run_at = ?, completed_at = CASE WHEN ? = 'failed' THEN CURRENT_TIMESTAMP ELSE NULL END, lease_expires_at = NULL \
         WHERE id = ? AND status = 'processing' \
           AND EXISTS (SELECT 1 FROM ai_job_attempts attempt \
                       WHERE attempt.id = ? AND attempt.job_id = ai_processing_queue.id \
                         AND attempt.finished_at IS NULL)",
    )
    .bind(status)
    .bind(&failover_profile_id)
    .bind(&queue_error)
    .bind(next_run_at)
    .bind(status)
    .bind(job_id)
    .bind(attempt_id)
    .execute(&mut *transaction)
    .await?;
    if updated.rows_affected() != 1 {
        transaction.rollback().await?;
        return Ok(());
    }
    finish_job_attempt(
        &mut *transaction,
        job_id,
        attempt_id,
        if final_failure {
            "dead_letter"
        } else if failover_profile_id.is_some() {
            "failover"
        } else if waiting_for_model {
            "waiting_model"
        } else if waiting_for_quality {
            "quality_retry_scheduled"
        } else {
            "retry_scheduled"
        },
        Some(&error.message),
    )
    .await?;
    transaction.commit().await?;
    match job_type {
        CONTENT_ANALYSIS_RECONCILE_JOB => {
            if let Err(sync_error) =
                crate::services::content_analysis::service::mark_content_analysis_run_failure(
                    pool,
                    archive_id.unwrap_or_default(),
                    source_hash,
                    &error.message,
                    final_failure,
                )
                .await
            {
                tracing::warn!(
                    job_id,
                    job_type,
                    error = %sync_error,
                    "failed to synchronize content analysis run failure"
                );
            }
        }
        _ => {}
    }
    if final_failure && job_is_title_language_detection(pool, job_id).await? {
        mark_title_language_detection_batch_failed(pool, job_id, &error.message).await?;
    }
    if let (Some(archive_id), Some(source_hash), Ok(target_language)) = (
        archive_id,
        source_hash,
        title_translation_target_from_raw_job(pool, job_id).await,
    ) {
        sqlx::query(
            "UPDATE archive_title_translations SET status = ?, last_error = ?, updated_at = CURRENT_TIMESTAMP WHERE archive_id = ? AND source_hash = ? AND target_language = ?",
        )
        .bind(status)
        .bind(&error.message)
        .bind(archive_id)
        .bind(source_hash)
        .bind(target_language)
        .execute(pool)
        .await?;
    }
    if matches!(
        job_type,
        METADATA_EXTRACT_JOB | OCR_EXTRACT_JOB | AUTO_TAGGING_JOB
    ) {
        if let (Some(archive_id), Some(source_hash)) = (archive_id, source_hash) {
            if let Err(sync_error) =
                crate::services::content_analysis::service::mark_workflow_artifact_failure(
                    pool,
                    job_id,
                    archive_id,
                    Some(source_hash),
                    job_type,
                    &error.message,
                    final_failure,
                )
                .await
            {
                tracing::warn!(
                    job_id,
                    job_type,
                    error = %sync_error,
                    "failed to synchronize workflow artifact failure"
                );
            }
        }
    }
    if status == "pending" {
        if failover_profile_id.is_some() {
            notify_ai_queue();
        } else {
            ai_queue_signal().scheduler.notify_one();
        }
    }
    Ok(())
}

fn durable_retry_delay_seconds(attempts: i64) -> i64 {
    // The deterministic offset prevents workers from retrying every item at precisely the same
    // instant while making next_run_at explainable from the attempt count.
    let base = match attempts {
        1 => 60,
        2 => 5 * 60,
        3 => 30 * 60,
        4 => 2 * 60 * 60,
        5 => 12 * 60 * 60,
        _ => 24 * 60 * 60,
    };
    base + (attempts.rem_euclid(17) * 7)
}

fn task_quality_retry_delay_seconds(quality_failures: i64) -> i64 {
    let base = match quality_failures {
        1 => 60,
        2 => 10 * 60,
        3 => 30 * 60,
        _ => 2 * 60 * 60,
    };
    base + (quality_failures.rem_euclid(17) * 7)
}

async fn previous_quality_failure_count(pool: &Pool<Sqlite>, job_id: &str) -> Result<i64> {
    sqlx::query_scalar(
        "SELECT COUNT(*) FROM ai_job_attempts WHERE job_id = ? AND outcome = 'quality_retry_scheduled'",
    )
    .bind(job_id)
    .fetch_one(pool)
    .await
    .map_err(Into::into)
}

async fn provider_retry_delay_seconds(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    retry_after_seconds: Option<i64>,
) -> Result<i64> {
    provider_retry_delay_seconds_for_job(pool, settings, "", retry_after_seconds).await
}

async fn provider_retry_delay_seconds_for_job(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    job_type: &str,
    retry_after_seconds: Option<i64>,
) -> Result<i64> {
    if let Some(retry_after_seconds) = retry_after_seconds {
        return Ok(retry_after_seconds.clamp(1, 86_400));
    }
    let (provider, model) = provider_state_for_job(settings, job_type);
    let failures = sqlx::query_scalar::<_, i64>(
        "SELECT COALESCE(failure_count, 0) FROM ai_provider_states WHERE provider = ? AND model = ?",
    )
    .bind(provider)
    .bind(model)
    .fetch_optional(pool)
    .await?
    .unwrap_or_default();
    Ok(match (failures + 1).clamp(1, 6) {
        1 => 15,
        2 => 30,
        3 => 60,
        4 => 2 * 60,
        5 => 5 * 60,
        _ => 10 * 60,
    })
}

async fn finish_job_attempt<'e, E>(
    executor: E,
    job_id: &str,
    attempt_id: &str,
    outcome: &str,
    error: Option<&str>,
) -> Result<()>
where
    E: Executor<'e, Database = Sqlite>,
{
    let updated = sqlx::query(
        "UPDATE ai_job_attempts SET finished_at = CURRENT_TIMESTAMP, outcome = ?, error = ? \
         WHERE id = ? AND job_id = ? AND finished_at IS NULL",
    )
    .bind(outcome)
    .bind(error)
    .bind(attempt_id)
    .bind(job_id)
    .execute(executor)
    .await?;
    if updated.rows_affected() != 1 {
        return Err(anyhow!(
            "active AI job attempt disappeared before it could be finalized: job_id={job_id}, attempt_id={attempt_id}"
        ));
    }
    Ok(())
}

async fn is_current_job_attempt(
    pool: &Pool<Sqlite>,
    job_id: &str,
    attempt_id: &str,
) -> Result<bool> {
    Ok(sqlx::query_scalar::<_, i64>(
        "SELECT EXISTS (SELECT 1 FROM ai_processing_queue queue \
         JOIN ai_job_attempts attempt ON attempt.job_id = queue.id \
         WHERE queue.id = ? AND queue.status = 'processing' \
           AND attempt.id = ? AND attempt.finished_at IS NULL)",
    )
    .bind(job_id)
    .bind(attempt_id)
    .fetch_one(pool)
    .await?
        != 0)
}

async fn provider_is_available(pool: &Pool<Sqlite>, settings: &AISettings) -> Result<bool> {
    provider_is_available_for_job(pool, settings, "").await
}

async fn provider_is_available_for_job(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    job_type: &str,
) -> Result<bool> {
    let (provider, model) = provider_state_for_job(settings, job_type);
    // Reserve a manually-authorized retry before bypassing cooldown. The update is atomic so
    // concurrently running queue workers can collectively issue at most the configured probes.
    let force_reserved = sqlx::query(
        "UPDATE ai_provider_states SET force_attempts_remaining = force_attempts_remaining - 1, \
         updated_at = CURRENT_TIMESTAMP WHERE provider = ? AND model = ? \
           AND blocked_until IS NOT NULL AND julianday(blocked_until) > julianday('now') \
           AND force_attempts_remaining > 0",
    )
    .bind(&provider)
    .bind(&model)
    .execute(pool)
    .await?;
    if force_reserved.rows_affected() == 1 {
        return Ok(true);
    }
    let blocked_until = sqlx::query_scalar::<_, Option<chrono::DateTime<Utc>>>(
        "SELECT blocked_until FROM ai_provider_states WHERE provider = ? AND model = ?",
    )
    .bind(&provider)
    .bind(&model)
    .fetch_optional(pool)
    .await?
    .flatten();
    let Some(blocked_until) = blocked_until else {
        return Ok(true);
    };
    let now = Utc::now();
    if blocked_until > now {
        return Ok(false);
    }

    // Once the block expires, reserve one automatic HalfOpen probe. Other workers keep waiting
    // until that probe either clears the state or records another provider failure.
    let probe_reserved_until = sqlx::query_scalar::<_, Option<chrono::DateTime<Utc>>>(
        "SELECT probe_reserved_until FROM ai_provider_states WHERE provider = ? AND model = ?",
    )
    .bind(&provider)
    .bind(&model)
    .fetch_optional(pool)
    .await?
    .flatten();
    if probe_reserved_until.is_some_and(|reserved_until| reserved_until > now) {
        return Ok(false);
    }
    let probe_until = now + ChronoDuration::minutes(10);
    let reserved = sqlx::query(
        "UPDATE ai_provider_states SET probe_reserved_until = ?, updated_at = CURRENT_TIMESTAMP \
         WHERE provider = ? AND model = ? \
           AND blocked_until IS NOT NULL AND julianday(blocked_until) <= julianday('now') \
           AND (probe_reserved_until IS NULL OR julianday(probe_reserved_until) <= julianday('now'))",
    )
    .bind(probe_until)
    .bind(&provider)
    .bind(&model)
    .execute(pool)
    .await?;
    Ok(reserved.rows_affected() == 1)
}

async fn earliest_model_recheck_at(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    preferred_profile_id: Option<&str>,
) -> Result<chrono::DateTime<Utc>> {
    let mut earliest = None;
    for profile_id in enabled_profile_ids_in_failover_order(settings, preferred_profile_id) {
        let profile_settings = settings_for_profile(settings, Some(&profile_id))?;
        let blocked_until = sqlx::query_scalar::<_, Option<chrono::DateTime<Utc>>>(
            "SELECT blocked_until FROM ai_provider_states WHERE provider = ? AND model = ? \
             AND blocked_until IS NOT NULL AND julianday(blocked_until) > julianday('now')",
        )
        .bind(&profile_settings.connection.provider)
        .bind(provider_state_model(&profile_settings))
        .fetch_optional(pool)
        .await?
        .flatten();
        if let Some(blocked_until) = blocked_until {
            earliest = Some(match earliest {
                Some(current) if current <= blocked_until => current,
                _ => blocked_until,
            });
        }
    }
    // A disabled or newly misconfigured model has no provider-provided recovery time. Keep the
    // queue dormant briefly, while settings changes wake it immediately through notify_ai_queue.
    Ok(earliest.unwrap_or_else(|| Utc::now() + ChronoDuration::minutes(1)))
}

async fn earliest_jev_model_recheck_at(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
) -> Result<chrono::DateTime<Utc>> {
    let (provider, model) = provider_state_for_job(settings, TAG_RELATION_JEV_JOB);
    let blocked_until = sqlx::query_scalar::<_, Option<chrono::DateTime<Utc>>>(
        "SELECT blocked_until FROM ai_provider_states WHERE provider = ? AND model = ? \
         AND blocked_until IS NOT NULL AND julianday(blocked_until) > julianday('now')",
    )
    .bind(provider)
    .bind(model)
    .fetch_optional(pool)
    .await?
    .flatten();
    Ok(blocked_until.unwrap_or_else(|| Utc::now() + ChronoDuration::minutes(1)))
}

async fn earliest_recovering_profile_id(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    profile_ids: &[String],
) -> Result<Option<String>> {
    let mut earliest = None;
    for profile_id in profile_ids {
        let profile_settings = settings_for_profile(settings, Some(profile_id))?;
        let blocked_until = sqlx::query_scalar::<_, Option<chrono::DateTime<Utc>>>(
            "SELECT blocked_until FROM ai_provider_states WHERE provider = ? AND model = ? \
             AND blocked_until IS NOT NULL AND julianday(blocked_until) > julianday('now')",
        )
        .bind(&profile_settings.connection.provider)
        .bind(provider_state_model(&profile_settings))
        .fetch_optional(pool)
        .await?
        .flatten();
        match (earliest.as_ref(), blocked_until) {
            (None, Some(blocked_until)) => earliest = Some((blocked_until, profile_id.clone())),
            (Some((current, _)), Some(blocked_until)) if blocked_until < *current => {
                earliest = Some((blocked_until, profile_id.clone()))
            }
            _ => {}
        }
    }
    Ok(earliest
        .map(|(_, profile_id)| profile_id)
        .or_else(|| profile_ids.first().cloned()))
}

async fn clear_forced_model_attempt(pool: &Pool<Sqlite>, job_type: &str) -> Result<()> {
    sqlx::query(
        "UPDATE ai_queue_controls SET force_next_model_attempt = 0, updated_at = CURRENT_TIMESTAMP \
         WHERE job_type = ? AND force_next_model_attempt = 1",
    )
    .bind(job_type)
    .execute(pool)
    .await?;
    Ok(())
}

async fn consume_forced_model_attempt(pool: &Pool<Sqlite>, job_type: &str) -> Result<bool> {
    let result = sqlx::query(
        "UPDATE ai_queue_controls SET force_next_model_attempt = 0, updated_at = CURRENT_TIMESTAMP \
         WHERE job_type = ? AND force_next_model_attempt = 1",
    )
    .bind(job_type)
    .execute(pool)
    .await?;
    Ok(result.rows_affected() == 1)
}

async fn block_provider_until(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    blocked_until: chrono::DateTime<Utc>,
    error: &str,
) -> Result<()> {
    block_provider_until_for_job(pool, settings, "", blocked_until, error).await
}

async fn block_provider_until_for_job(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    job_type: &str,
    blocked_until: chrono::DateTime<Utc>,
    error: &str,
) -> Result<()> {
    let (provider, model) = provider_state_for_job(settings, job_type);
    sqlx::query(
        "INSERT INTO ai_provider_states (provider, model, blocked_until, last_error, failure_count, probe_reserved_until, updated_at) \
         VALUES (?, ?, ?, ?, 1, NULL, CURRENT_TIMESTAMP) \
         ON CONFLICT(provider, model) DO UPDATE SET \
             blocked_until = CASE WHEN ai_provider_states.blocked_until IS NULL \
                                       OR julianday(excluded.blocked_until) > julianday(ai_provider_states.blocked_until) \
                                  THEN excluded.blocked_until ELSE ai_provider_states.blocked_until END, \
             last_error = excluded.last_error, \
             failure_count = MIN(ai_provider_states.failure_count + 1, 100), \
             probe_reserved_until = NULL, updated_at = CURRENT_TIMESTAMP",
    )
    .bind(provider)
    .bind(model)
    .bind(blocked_until)
    .bind(error)
    .execute(pool)
    .await?;
    Ok(())
}

async fn clear_provider_cooldown_after_success(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
) -> Result<()> {
    clear_provider_cooldown_after_success_for_job(pool, settings, "").await
}

async fn clear_provider_cooldown_after_success_for_job(
    pool: &Pool<Sqlite>,
    settings: &AISettings,
    job_type: &str,
) -> Result<()> {
    let (provider, model) = provider_state_for_job(settings, job_type);
    sqlx::query(
        "UPDATE ai_provider_states SET blocked_until = NULL, last_error = NULL, \
         failure_count = 0, probe_reserved_until = NULL, force_attempts_remaining = 0, \
         updated_at = CURRENT_TIMESTAMP \
         WHERE provider = ? AND model = ?",
    )
    .bind(provider)
    .bind(model)
    .execute(pool)
    .await?;
    Ok(())
}

fn provider_state_for_job(settings: &AISettings, job_type: &str) -> (String, String) {
    if job_type == TAG_RELATION_JEV_JOB {
        (
            tag_relation_provider_identity(settings).to_string(),
            tag_relation_provider_state_model(settings),
        )
    } else {
        (
            settings.connection.provider.clone(),
            provider_state_model(settings),
        )
    }
}

async fn job_is_title_language_detection(pool: &Pool<Sqlite>, job_id: &str) -> Result<bool> {
    let job_type =
        sqlx::query_scalar::<_, String>("SELECT job_type FROM ai_processing_queue WHERE id = ?")
            .bind(job_id)
            .fetch_one(pool)
            .await?;
    Ok(job_type == TITLE_LANGUAGE_DETECTION_JOB)
}

async fn mark_title_language_detection_batch_failed(
    pool: &Pool<Sqlite>,
    job_id: &str,
    error: &str,
) -> Result<()> {
    let payload = sqlx::query_scalar::<_, Option<String>>(
        "SELECT payload FROM ai_processing_queue WHERE id = ?",
    )
    .bind(job_id)
    .fetch_one(pool)
    .await?;
    let Some(payload) = payload else {
        return Ok(());
    };
    let batch = parse_title_language_batch_payload(&payload).map_err(anyhow::Error::new)?;
    for item in batch.items {
        sqlx::query(
            "UPDATE archive_title_language_detections SET status = 'failed', last_error = ?, updated_at = CURRENT_TIMESTAMP \
             WHERE archive_id = ? AND source_hash = ? AND target_language = ? AND status = 'queued'",
        )
        .bind(error)
        .bind(item.archive_id)
        .bind(item.source_hash)
        .bind(&batch.target_language)
        .execute(pool)
        .await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqliteConnectOptions;

    async fn worker_settings_test_pool(max_pairs: usize) -> Pool<Sqlite> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        sqlx::query("INSERT INTO settings(key,value) VALUES('ai_settings',?)")
            .bind(json!({"features":{"recommendations":{"tagRelation":{"maxPairsPerTrigger":max_pairs}}}}).to_string())
            .execute(&pool).await.unwrap();
        pool
    }

    #[tokio::test]
    async fn worker_settings_snapshot_is_shared_by_slots_but_not_databases() {
        let cache = Arc::new(AiWorkerSettingsCache::new(
            worker_settings_test_pool(17).await,
        ));
        let signal = Arc::new(AiQueueSignal::default());
        let mut workers = tokio::task::JoinSet::new();
        for _ in 0..64 {
            let cache = Arc::clone(&cache);
            let signal = Arc::clone(&signal);
            workers.spawn(async move { cache.get(&signal).await.unwrap().1 });
        }
        let first = workers.join_next().await.unwrap().unwrap();
        while let Some(settings) = workers.join_next().await {
            assert!(Arc::ptr_eq(&first, &settings.unwrap()));
        }
        assert_eq!(
            first
                .features
                .recommendations
                .tag_relation
                .max_pairs_per_trigger,
            17
        );
        assert_eq!(cache.loads.load(std::sync::atomic::Ordering::Relaxed), 1);
        let other = AiWorkerSettingsCache::new(worker_settings_test_pool(23).await);
        assert_eq!(
            other
                .get(&signal)
                .await
                .unwrap()
                .1
                .features
                .recommendations
                .tag_relation
                .max_pairs_per_trigger,
            23
        );
        assert_eq!(
            cache
                .get(&signal)
                .await
                .unwrap()
                .1
                .features
                .recommendations
                .tag_relation
                .max_pairs_per_trigger,
            17
        );
    }

    #[tokio::test]
    async fn worker_settings_save_invalidates_an_inflight_first_load() {
        let pool = worker_settings_test_pool(17).await;
        let mut held = pool.acquire().await.unwrap();
        let cache = Arc::new(AiWorkerSettingsCache::new(pool));
        let signal = Arc::new(AiQueueSignal::default());
        let reader_cache = Arc::clone(&cache);
        let reader_signal = Arc::clone(&signal);
        let reader = tokio::spawn(async move { reader_cache.get(&reader_signal).await.unwrap() });
        tokio::time::timeout(Duration::from_secs(2), async {
            while cache.loads.load(std::sync::atomic::Ordering::Relaxed) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        sqlx::query("UPDATE settings SET value = ? WHERE key = 'ai_settings'")
            .bind(
                json!({"features":{"recommendations":{"tagRelation":{"maxPairsPerTrigger":32}}}})
                    .to_string(),
            )
            .execute(&mut *held)
            .await
            .unwrap();
        signal.settings_updated();
        drop(held);
        let (revision, settings) = tokio::time::timeout(Duration::from_secs(2), reader)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(revision, 1);
        assert_eq!(
            settings
                .features
                .recommendations
                .tag_relation
                .max_pairs_per_trigger,
            32
        );
        assert_eq!(cache.loads.load(std::sync::atomic::Ordering::Relaxed), 2);
    }

    #[tokio::test]
    async fn saving_settings_refreshes_an_existing_worker_snapshot() {
        let pool = worker_settings_test_pool(17).await;
        let cache = AiWorkerSettingsCache::new(pool.clone());
        let signal = ai_queue_signal();
        let (before, settings) = cache.get(signal).await.unwrap();
        let mut changed = (*settings).clone();
        changed
            .features
            .recommendations
            .tag_relation
            .max_pairs_per_trigger = 29;
        save_ai_settings(&pool, changed).await.unwrap();
        let (after, settings) = cache.get(signal).await.unwrap();
        assert!(after > before);
        assert_eq!(
            settings
                .features
                .recommendations
                .tag_relation
                .max_pairs_per_trigger,
            29
        );
    }

    #[tokio::test]
    async fn disabled_worker_settings_wait_ignores_work_and_cannot_miss_a_save() {
        let signal = AiQueueSignal::default();
        let changed = signal.settings_changed_since(0);
        tokio::pin!(changed);
        signal.work.notify_waiters();
        assert!(
            tokio::time::timeout(Duration::from_millis(10), &mut changed)
                .await
                .is_err()
        );
        signal.settings_updated();
        tokio::time::timeout(Duration::from_secs(1), &mut changed)
            .await
            .unwrap();
        // A save before the waiter is polled must also return without waiting for another save.
        tokio::time::timeout(Duration::from_secs(1), signal.settings_changed_since(0))
            .await
            .unwrap();
    }

    #[test]
    fn jev_provider_identity_is_independent_from_active_profile() {
        let mut settings = AISettings::default();
        settings.connection.provider = "ollama".to_string();
        settings.connection.base_url = "http://local-profile:11434".to_string();
        settings.connection.model = "local-model".to_string();
        settings.features.recommendations.tag_relation.endpoint =
            "https://jev.example.test/api/decisions/".to_string();
        settings.features.recommendations.tag_relation.model = "jev-v2".to_string();

        assert_eq!(
            provider_state_for_job(&settings, TAG_RELATION_JEV_JOB),
            (
                JEV_PROVIDER_IDENTITY.to_string(),
                "https://jev.example.test/api/decisions:jev-v2".to_string()
            )
        );
        assert_eq!(
            provider_state_for_job(&settings, TITLE_TRANSLATION_JOB),
            ("ollama".to_string(), provider_state_model(&settings))
        );
    }

    async fn dependency_queue_pool() -> Pool<Sqlite> {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, archive_id TEXT, source_hash TEXT, job_type TEXT NOT NULL, payload TEXT, status TEXT NOT NULL, attempts INTEGER NOT NULL, next_run_at DATETIME, started_at DATETIME, lease_expires_at DATETIME, last_error TEXT)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, started_at DATETIME, finished_at DATETIME, outcome TEXT, error TEXT)",
            "CREATE TABLE archive_artifacts (id TEXT PRIMARY KEY, archive_id TEXT NOT NULL, artifact_type TEXT NOT NULL, source TEXT NOT NULL, input_fingerprint TEXT NOT NULL, artifact_version TEXT NOT NULL, status TEXT NOT NULL, data_json TEXT NOT NULL DEFAULT '{}', updated_at DATETIME)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        pool
    }

    async fn insert_processing_dependency_job(
        pool: &Pool<Sqlite>,
        job_id: &str,
        archive_id: &str,
        fingerprint: &str,
        payload: &str,
        attempt_id: &str,
        attempt_number: i64,
    ) {
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, archive_id, source_hash, job_type, payload, status, attempts, started_at, lease_expires_at) VALUES (?, ?, ?, 'content_analysis_reconcile', ?, 'processing', 1, CURRENT_TIMESTAMP, datetime('now', '+10 minutes'))",
        )
        .bind(job_id)
        .bind(archive_id)
        .bind(fingerprint)
        .bind(payload)
        .execute(pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_job_attempts (id, job_id, attempt_number, started_at) VALUES (?, ?, ?, CURRENT_TIMESTAMP)",
        )
        .bind(attempt_id)
        .bind(job_id)
        .bind(attempt_number)
        .execute(pool)
        .await
        .unwrap();
    }

    fn ocr_dependency(
        archive_id: &str,
        fingerprint: &str,
        sample_pages: usize,
    ) -> crate::services::content_analysis::service::WorkflowDependency {
        crate::services::content_analysis::service::WorkflowDependency::ReconcileArtifact {
            archive_id: archive_id.to_string(),
            fingerprint: fingerprint.to_string(),
            artifact_type: "ocr",
            artifact_version: if sample_pages == 20 {
                "ocr-samples-v1".to_string()
            } else {
                format!("ocr-samples-v1-sample-{sample_pages}")
            },
        }
    }

    async fn insert_ocr_artifact(
        pool: &Pool<Sqlite>,
        archive_id: &str,
        fingerprint: &str,
        sample_pages: usize,
        status: &str,
    ) {
        let version = if sample_pages == 20 {
            "ocr-samples-v1".to_string()
        } else {
            format!("ocr-samples-v1-sample-{sample_pages}")
        };
        sqlx::query(
            "INSERT INTO archive_artifacts (id, archive_id, artifact_type, source, input_fingerprint, artifact_version, status, updated_at) VALUES (?, ?, 'ocr', 'local_ocr', ?, ?, ?, CURRENT_TIMESTAMP)",
        )
        .bind(Uuid::new_v4().to_string())
        .bind(archive_id)
        .bind(fingerprint)
        .bind(version)
        .bind(status)
        .execute(pool)
        .await
        .unwrap();
    }

    #[tokio::test]
    async fn dependency_completion_before_defer_is_rechecked_and_pending() {
        let pool = dependency_queue_pool().await;
        insert_processing_dependency_job(
            &pool,
            "reconcile-before",
            "archive-a",
            "fingerprint-a",
            r#"{"autoTagging":false}"#,
            "attempt-before",
            1,
        )
        .await;
        insert_ocr_artifact(&pool, "archive-a", "fingerprint-a", 20, "ready").await;
        defer_job_for_dependency(
            &pool,
            "reconcile-before",
            "attempt-before",
            &ocr_dependency("archive-a", "fingerprint-a", 20),
        )
        .await
        .unwrap();

        let queue: (String, i64, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT status, attempts, next_run_at, last_error FROM ai_processing_queue WHERE id = 'reconcile-before'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(queue.0, "pending");
        assert_eq!(queue.1, 0);
        assert!(queue.2.is_some());
        assert_eq!(queue.3, None);
        let outcome: String =
            sqlx::query_scalar("SELECT outcome FROM ai_job_attempts WHERE id = 'attempt-before'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(outcome, "waiting_dependency");
    }

    #[tokio::test]
    async fn dependency_defer_then_producer_completion_wakes_waiter() {
        let pool = dependency_queue_pool().await;
        insert_processing_dependency_job(
            &pool,
            "reconcile-after",
            "archive-a",
            "fingerprint-a",
            r#"{"autoTagging":false}"#,
            "attempt-after",
            1,
        )
        .await;
        insert_ocr_artifact(&pool, "archive-a", "fingerprint-a", 20, "pending").await;
        let dependency = ocr_dependency("archive-a", "fingerprint-a", 20);

        defer_job_for_dependency(&pool, "reconcile-after", "attempt-after", &dependency)
            .await
            .unwrap();
        let waiting: (String, i64) = sqlx::query_as(
            "SELECT status, attempts FROM ai_processing_queue WHERE id = 'reconcile-after'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(waiting, ("waiting_dependency".to_string(), 0));

        sqlx::query(
            "UPDATE archive_artifacts SET status = 'ready' WHERE archive_id = 'archive-a' AND input_fingerprint = 'fingerprint-a'",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert_eq!(
            wake_waiting_dependency_jobs(&pool, &["archive-a".to_string()])
                .await
                .unwrap(),
            1
        );
        let state: (String, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT status, next_run_at, last_error FROM ai_processing_queue WHERE id = 'reconcile-after'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state.0, "pending");
        assert!(state.1.is_some());
        assert_eq!(state.2, None);
    }

    #[tokio::test]
    async fn pending_and_retryable_dependencies_remain_waiting_without_wake() {
        for status in ["pending", "retryable"] {
            let pool = dependency_queue_pool().await;
            insert_processing_dependency_job(
                &pool,
                "reconcile-not-ready",
                "archive-a",
                "fingerprint-a",
                r#"{"autoTagging":false}"#,
                "attempt-not-ready",
                1,
            )
            .await;
            insert_ocr_artifact(&pool, "archive-a", "fingerprint-a", 20, status).await;
            let dependency = ocr_dependency("archive-a", "fingerprint-a", 20);

            defer_job_for_dependency(
                &pool,
                "reconcile-not-ready",
                "attempt-not-ready",
                &dependency,
            )
            .await
            .unwrap();
            let state: (String, i64) = sqlx::query_as(
                "SELECT status, attempts FROM ai_processing_queue WHERE id = 'reconcile-not-ready'",
            )
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(state, ("waiting_dependency".to_string(), 0));
        }
    }

    #[tokio::test]
    async fn dependency_transaction_rolls_back_on_recheck_or_finish_error() {
        let pool = dependency_queue_pool().await;
        insert_processing_dependency_job(
            &pool,
            "recheck-error",
            "archive-a",
            "fingerprint-a",
            r#"{"autoTagging":false}"#,
            "attempt-recheck",
            1,
        )
        .await;
        sqlx::query("DROP TABLE archive_artifacts")
            .execute(&pool)
            .await
            .unwrap();
        let error = defer_job_for_dependency(
            &pool,
            "recheck-error",
            "attempt-recheck",
            &ocr_dependency("archive-a", "fingerprint-a", 20),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("archive_artifacts"));
        let state: (String, i64) = sqlx::query_as(
            "SELECT status, attempts FROM ai_processing_queue WHERE id = 'recheck-error'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, ("processing".to_string(), 1));
        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ai_job_attempts WHERE id = 'attempt-recheck' AND finished_at IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active, 1);

        let pool = dependency_queue_pool().await;
        insert_processing_dependency_job(
            &pool,
            "finish-error",
            "archive-a",
            "fingerprint-a",
            r#"{"autoTagging":false}"#,
            "attempt-finish",
            1,
        )
        .await;
        insert_ocr_artifact(&pool, "archive-a", "fingerprint-a", 20, "pending").await;
        sqlx::query(
            "CREATE TRIGGER reject_attempt_finish BEFORE UPDATE OF finished_at ON ai_job_attempts BEGIN SELECT RAISE(ABORT, 'finish failed'); END",
        )
        .execute(&pool)
        .await
        .unwrap();
        let error = defer_job_for_dependency(
            &pool,
            "finish-error",
            "attempt-finish",
            &ocr_dependency("archive-a", "fingerprint-a", 20),
        )
        .await
        .unwrap_err();
        assert!(error.to_string().contains("finish failed"));
        let state: (String, i64) = sqlx::query_as(
            "SELECT status, attempts FROM ai_processing_queue WHERE id = 'finish-error'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state, ("processing".to_string(), 1));
        let active: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ai_job_attempts WHERE id = 'attempt-finish' AND finished_at IS NULL",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active, 1);
    }

    #[tokio::test]
    async fn retry_timer_ignores_paused_and_unknown_lane_rows() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE ai_processing_queue (status TEXT NOT NULL, job_type TEXT NOT NULL, executor_lane TEXT NOT NULL, next_run_at DATETIME)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "CREATE TABLE ai_queue_controls (job_type TEXT PRIMARY KEY, manually_paused INTEGER NOT NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_queue_controls (job_type, manually_paused) VALUES ('paused', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_processing_queue (status, job_type, executor_lane, next_run_at) VALUES \
             ('pending', 'paused', 'llm', datetime('now', '-1 minute')), \
             ('pending', 'unknown', 'invalid', datetime('now', '-1 minute')), \
             ('pending', 'content_analysis_synthesize', 'llm', datetime('now', '+1 second')), \
             ('pending', 'content_analysis_canonicalize', 'llm', datetime('now', '+2 seconds')), \
             ('pending', 'ocr_extract', 'ocr', datetime('now', '+10 seconds'))",
        )
        .execute(&pool)
        .await
        .unwrap();

        let delay = next_retry_delay(&pool).await.unwrap().unwrap();
        assert!(delay >= Duration::from_secs(8));
        assert!(delay <= Duration::from_secs(10));
    }

    #[tokio::test]
    async fn retired_theme_jobs_are_rejected_before_queue_access() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();

        for job_type in [
            CONTENT_ANALYSIS_SYNTHESIZE_JOB,
            CONTENT_ANALYSIS_CANONICALIZE_JOB,
        ] {
            assert!(
                !enqueue_pipeline_job(
                    &pool,
                    Some("archive"),
                    "fingerprint",
                    job_type,
                    "{}",
                    "llm",
                    None,
                    0,
                    "retired-theme-job",
                    ActiveQueueConflict::Ignore,
                )
                .await
                .unwrap(),
                "retired job type {job_type} must be ignored"
            );
            let mut transaction = pool.begin().await.unwrap();
            assert_eq!(
                enqueue_pipeline_job_in_transaction(
                    &mut transaction,
                    "synthetic-retired-job",
                    Some("archive"),
                    "fingerprint",
                    job_type,
                    "{}",
                    "llm",
                    None,
                    0,
                    "retired-theme-job",
                    ActiveQueueConflict::RaisePriorityAndReplacePayload("{}"),
                )
                .await
                .unwrap(),
                (false, false)
            );
            transaction.rollback().await.unwrap();
        }
    }

    #[tokio::test]
    async fn retired_attempt_cannot_schedule_a_per_job_retry() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        for job_type in [
            CONTENT_ANALYSIS_SYNTHESIZE_JOB,
            CONTENT_ANALYSIS_CANONICALIZE_JOB,
        ] {
            sqlx::query(
                "INSERT INTO ai_processing_queue (id, job_type, status, executor_lane, attempts, lease_expires_at)
                 VALUES (?, ?, 'processing', 'llm', 1, datetime('now', '+1 hour'))",
            ).bind(job_type).bind(job_type).execute(&pool).await.unwrap();
            sqlx::query(
                "INSERT INTO ai_job_attempts (id, job_id, attempt_number) VALUES (?, ?, 1)",
            )
            .bind(format!("attempt-{job_type}"))
            .bind(job_type)
            .execute(&pool)
            .await
            .unwrap();
        }
        for job_type in [
            CONTENT_ANALYSIS_SYNTHESIZE_JOB,
            CONTENT_ANALYSIS_CANONICALIZE_JOB,
        ] {
            fail_or_retry_job(
                &pool,
                &AISettings::default(),
                None,
                job_type,
                &format!("attempt-{job_type}"),
                job_type,
                None,
                None,
                &TitleTranslationJobError::retryable("synthetic late provider result"),
            )
            .await
            .unwrap();
            let state: (String, Option<String>, i64) = sqlx::query_as(
                "SELECT status, next_run_at, attempts FROM ai_processing_queue WHERE id = ?",
            )
            .bind(job_type)
            .fetch_one(&pool)
            .await
            .unwrap();
            assert_eq!(state, ("failed".to_string(), None, 1));
            let attempt: (String, Option<String>) =
                sqlx::query_as("SELECT outcome, finished_at FROM ai_job_attempts WHERE job_id = ?")
                    .bind(job_type)
                    .fetch_one(&pool)
                    .await
                    .unwrap();
            assert_eq!(attempt.0, "retired");
            assert!(attempt.1.is_some());
        }
        assert!(next_retry_delay(&pool).await.unwrap().is_none());
        assert!(claim_next_job(&pool).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn startup_retirement_finishes_old_theme_jobs_and_leaves_other_work_untouched() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, status TEXT NOT NULL, job_type TEXT NOT NULL, completed_at DATETIME, started_at DATETIME, lease_expires_at DATETIME, next_run_at DATETIME, last_error TEXT)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, finished_at DATETIME, outcome TEXT, error TEXT)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO ai_processing_queue
             (id, status, job_type, started_at, lease_expires_at, next_run_at)
             VALUES
                ('synthesis-pending', 'pending', 'content_analysis_synthesize', CURRENT_TIMESTAMP, datetime('now', '+1 hour'), datetime('now', '+1 hour')),
                ('canonical-processing', 'processing', 'content_analysis_canonicalize', CURRENT_TIMESTAMP, datetime('now', '+1 hour'), datetime('now', '+1 hour')),
                ('synthesis-waiting', 'waiting_dependency', 'content_analysis_synthesize', CURRENT_TIMESTAMP, NULL, NULL),
                ('canonical-completed', 'completed', 'content_analysis_canonicalize', CURRENT_TIMESTAMP, NULL, NULL),
                ('ordinary-pending', 'pending', 'auto_tagging', CURRENT_TIMESTAMP, NULL, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_job_attempts (id, job_id, finished_at, outcome, error)
             VALUES ('canonical-attempt', 'canonical-processing', NULL, NULL, NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert_eq!(retire_theme_jobs(&pool).await.unwrap(), 3);

        let retired: Vec<(
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            String,
        )> = sqlx::query_as(
            "SELECT id, status, started_at, lease_expires_at, next_run_at, last_error
                 FROM ai_processing_queue
                 WHERE id IN ('synthesis-pending', 'canonical-processing', 'synthesis-waiting')
                 ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            retired,
            vec![
                (
                    "canonical-processing".to_string(),
                    "failed".to_string(),
                    None,
                    None,
                    None,
                    RETIRED_THEME_JOB_ERROR.to_string(),
                ),
                (
                    "synthesis-pending".to_string(),
                    "failed".to_string(),
                    None,
                    None,
                    None,
                    RETIRED_THEME_JOB_ERROR.to_string(),
                ),
                (
                    "synthesis-waiting".to_string(),
                    "failed".to_string(),
                    None,
                    None,
                    None,
                    RETIRED_THEME_JOB_ERROR.to_string(),
                ),
            ]
        );
        let attempt: (Option<String>, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT finished_at, outcome, error FROM ai_job_attempts WHERE id = 'canonical-attempt'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert!(attempt.0.is_some());
        assert_eq!(attempt.1, Some("retired".to_string()));
        assert_eq!(attempt.2, Some(RETIRED_THEME_JOB_ERROR.to_string()));

        let untouched: Vec<(String, String)> = sqlx::query_as(
            "SELECT id, status FROM ai_processing_queue
             WHERE id IN ('canonical-completed', 'ordinary-pending') ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            untouched,
            vec![
                ("canonical-completed".to_string(), "completed".to_string()),
                ("ordinary-pending".to_string(), "pending".to_string()),
            ]
        );
        assert_eq!(retire_theme_jobs(&pool).await.unwrap(), 0);
    }

    #[tokio::test]
    async fn dependency_deferrals_keep_attempt_history_unique_without_consuming_retry_budget() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, archive_id TEXT, source_hash TEXT, job_type TEXT NOT NULL, payload TEXT, profile_id TEXT, status TEXT NOT NULL, attempts INTEGER NOT NULL, next_run_at DATETIME, started_at DATETIME, lease_expires_at DATETIME, priority INTEGER NOT NULL, created_at DATETIME NOT NULL, last_error TEXT)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, started_at DATETIME, finished_at DATETIME, outcome TEXT, error TEXT, UNIQUE(job_id, attempt_number))",
            "CREATE TABLE archive_artifacts (archive_id TEXT NOT NULL, artifact_type TEXT NOT NULL, input_fingerprint TEXT NOT NULL, artifact_version TEXT NOT NULL, status TEXT NOT NULL, updated_at DATETIME)",
            "CREATE TABLE ai_queue_controls (job_type TEXT PRIMARY KEY, manually_paused INTEGER NOT NULL DEFAULT 0)",
            "CREATE TABLE ai_queue_scheduler_state (id TEXT PRIMARY KEY, last_job_type TEXT, updated_at DATETIME)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO ai_queue_scheduler_state (id, last_job_type) VALUES ('default', NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, archive_id, source_hash, job_type, payload, status, attempts, priority, created_at, next_run_at) VALUES ('dependency-job', 'archive', 'fingerprint', 'content_analysis_reconcile', '{\"autoTagging\":false}', 'pending', 0, 0, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO archive_artifacts (archive_id, artifact_type, input_fingerprint, artifact_version, status, updated_at) VALUES ('archive', 'ocr', 'fingerprint', 'ocr-samples-v1', 'pending', CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let dependency =
            crate::services::content_analysis::service::WorkflowDependency::ReconcileArtifact {
                archive_id: "archive".to_string(),
                fingerprint: "fingerprint".to_string(),
                artifact_type: "ocr",
                artifact_version: "ocr-samples-v1".to_string(),
            };

        for (index, expected_attempt) in [1_i64, 2].into_iter().enumerate() {
            let job = claim_next_job_for_lane(&pool, None)
                .await
                .unwrap()
                .expect("dependency job should be claimable");
            assert_eq!(
                sqlx::query_scalar::<_, i64>(
                    "SELECT attempt_number FROM ai_job_attempts WHERE job_id = ? AND finished_at IS NULL",
                )
                .bind(&job.id)
                .fetch_one(&pool)
                .await
                .unwrap(),
                expected_attempt
            );
            defer_job_for_dependency(&pool, &job.id, &job.attempt_id, &dependency)
                .await
                .unwrap();
            assert_eq!(
                sqlx::query_scalar::<_, String>(
                    "SELECT status FROM ai_processing_queue WHERE id = ?",
                )
                .bind(&job.id)
                .fetch_one(&pool)
                .await
                .unwrap(),
                "waiting_dependency"
            );
            if index == 0 {
                sqlx::query(
                    "UPDATE archive_artifacts SET status = 'ready' WHERE archive_id = 'archive' AND artifact_type = 'ocr' AND input_fingerprint = 'fingerprint'",
                )
                .execute(&pool)
                .await
                .unwrap();
                assert_eq!(
                    wake_waiting_dependency_jobs(&pool, &["archive".to_string()])
                        .await
                        .unwrap(),
                    1
                );
                sqlx::query(
                    "UPDATE archive_artifacts SET status = 'pending' WHERE archive_id = 'archive' AND artifact_type = 'ocr' AND input_fingerprint = 'fingerprint'",
                )
                .execute(&pool)
                .await
                .unwrap();
            }
        }

        let attempts: Vec<(i64, String)> = sqlx::query_as(
            "SELECT attempt_number, outcome FROM ai_job_attempts WHERE job_id = 'dependency-job' ORDER BY attempt_number",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            attempts,
            vec![
                (1, "waiting_dependency".to_string()),
                (2, "waiting_dependency".to_string())
            ]
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>(
                "SELECT attempts FROM ai_processing_queue WHERE id = 'dependency-job'",
            )
            .fetch_one(&pool)
            .await
            .unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn dependency_completion_wakes_only_matching_archive_jobs() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE ai_processing_queue (
                id TEXT PRIMARY KEY,
                archive_id TEXT,
                job_type TEXT NOT NULL,
                status TEXT NOT NULL,
                next_run_at DATETIME,
                started_at DATETIME,
                lease_expires_at DATETIME,
                last_error TEXT
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_processing_queue
             (id, archive_id, job_type, status, last_error)
             VALUES
                ('reconcile-a', 'archive-a', 'content_analysis_reconcile', 'waiting_dependency', 'waiting for dependency'),
                ('tag-a', 'archive-a', 'auto_tagging', 'waiting_dependency', 'waiting for dependency'),
                ('reconcile-b', 'archive-b', 'content_analysis_reconcile', 'waiting_dependency', 'waiting for dependency'),
                ('translation-a', 'archive-a', 'title_translation', 'waiting_dependency', 'waiting for dependency')",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert_eq!(
            wake_waiting_dependency_jobs(&pool, &["archive-a".to_string()])
                .await
                .unwrap(),
            2
        );
        let states: Vec<(String, String, Option<String>)> =
            sqlx::query_as("SELECT id, status, last_error FROM ai_processing_queue ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            states,
            vec![
                ("reconcile-a".to_string(), "pending".to_string(), None),
                (
                    "reconcile-b".to_string(),
                    "waiting_dependency".to_string(),
                    Some("waiting for dependency".to_string())
                ),
                ("tag-a".to_string(), "pending".to_string(), None),
                (
                    "translation-a".to_string(),
                    "waiting_dependency".to_string(),
                    Some("waiting for dependency".to_string())
                ),
            ]
        );

        for job_type in [
            TITLE_TRANSLATION_JOB,
            METADATA_EXTRACT_JOB,
            TITLE_LANGUAGE_DETECTION_JOB,
            OCR_EXTRACT_JOB,
            AUTO_TAGGING_JOB,
        ] {
            sqlx::query("UPDATE ai_processing_queue SET status = 'waiting_dependency'")
                .execute(&pool)
                .await
                .unwrap();
            let producer = ClaimedJob {
                id: "producer".to_string(),
                attempt_id: "producer-attempt".to_string(),
                archive_id: Some("archive-a".to_string()),
                source_hash: None,
                job_type: job_type.to_string(),
                payload: Some(r#"{"items":[{"archiveId":"archive-b"}]}"#.to_string()),
                profile_id: None,
                quality_retry: false,
            };
            notify_downstream_after_queue_outcome(&pool, &producer)
                .await
                .unwrap();
            let pending: Vec<String> = sqlx::query_scalar(
                "SELECT id FROM ai_processing_queue WHERE status = 'pending' ORDER BY id",
            )
            .fetch_all(&pool)
            .await
            .unwrap();
            let expected = if job_type == TITLE_LANGUAGE_DETECTION_JOB {
                vec!["reconcile-a", "reconcile-b", "tag-a"]
            } else {
                vec!["reconcile-a", "tag-a"]
            };
            assert_eq!(pending, expected, "{job_type}");
        }
    }

    #[test]
    fn batched_language_detection_dependencies_include_every_archive() {
        let job = ClaimedJob {
            id: "language-batch".to_string(),
            attempt_id: "attempt".to_string(),
            archive_id: Some("archive-a".to_string()),
            source_hash: None,
            job_type: TITLE_LANGUAGE_DETECTION_JOB.to_string(),
            payload: Some(
                r#"{"items":[{"archiveId":"archive-b"},{"archiveId":"archive-a"},{"archiveId":"archive-c"}]}"#
                    .to_string(),
            ),
            profile_id: None,
            quality_retry: false,
        };

        assert_eq!(
            dependency_archive_ids(&job),
            vec![
                "archive-a".to_string(),
                "archive-b".to_string(),
                "archive-c".to_string()
            ]
        );
    }

    #[tokio::test]
    async fn startup_recovery_requeues_persisted_dependency_waiters() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE ai_processing_queue (
                id TEXT PRIMARY KEY,
                archive_id TEXT,
                job_type TEXT NOT NULL,
                status TEXT NOT NULL,
                next_run_at DATETIME,
                started_at DATETIME,
                lease_expires_at DATETIME,
                last_error TEXT
            )",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_processing_queue
             (id, archive_id, job_type, status, next_run_at, last_error)
             VALUES ('stale-waiter', 'archive-a', 'content_analysis_reconcile',
                     'waiting_dependency', NULL, 'waiting for dependency')",
        )
        .execute(&pool)
        .await
        .unwrap();

        assert_eq!(recover_waiting_dependency_jobs(&pool).await.unwrap(), 1);
        let state: (String, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT status, next_run_at, last_error FROM ai_processing_queue WHERE id = 'stale-waiter'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(state.0, "pending");
        assert!(state.1.is_some());
        assert_eq!(state.2, None);
    }

    #[test]
    fn workflow_model_output_errors_use_limited_retries() {
        let invalid = anyhow::Error::new(
            crate::services::content_analysis::service::InvalidWorkflowModelOutput::new(
                "invalid structured output",
            ),
        );
        let classified = classify_workflow_error(&invalid);
        assert_eq!(classified.retry_policy, RetryPolicy::Limited);

        let operational = anyhow!("database temporarily unavailable");
        let classified = classify_workflow_error(&operational);
        assert_eq!(classified.retry_policy, RetryPolicy::Indefinite);
    }

    #[tokio::test]
    async fn limited_workflow_error_dead_letters_after_max_retries() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, attempts INTEGER NOT NULL, status TEXT NOT NULL, job_type TEXT NOT NULL, profile_id TEXT, payload TEXT, last_error TEXT, next_run_at DATETIME, completed_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, finished_at DATETIME, outcome TEXT, error TEXT)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, attempts, status, job_type) VALUES ('retry', 3, 'processing', 'auto_tagging'), ('dead', 4, 'processing', 'auto_tagging')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_job_attempts (id, job_id, finished_at, outcome) VALUES \
             ('retry-quality-1', 'retry', CURRENT_TIMESTAMP, 'quality_retry_scheduled'), \
             ('retry-quality-2', 'retry', CURRENT_TIMESTAMP, 'quality_retry_scheduled'), \
             ('retry-current', 'retry', NULL, NULL), \
             ('dead-quality-1', 'dead', CURRENT_TIMESTAMP, 'quality_retry_scheduled'), \
             ('dead-quality-2', 'dead', CURRENT_TIMESTAMP, 'quality_retry_scheduled'), \
             ('dead-quality-3', 'dead', CURRENT_TIMESTAMP, 'quality_retry_scheduled'), \
             ('dead-current', 'dead', NULL, NULL)",
        )
        .execute(&pool)
        .await
        .unwrap();
        let settings = AISettings::default();
        let error = TitleTranslationJobError::limited("invalid structured output");

        for (job_id, attempt_id) in [("retry", "retry-current"), ("dead", "dead-current")] {
            fail_or_retry_job(
                &pool,
                &settings,
                None,
                job_id,
                attempt_id,
                AUTO_TAGGING_JOB,
                None,
                None,
                &error,
            )
            .await
            .unwrap();
        }

        let retry: (String, String) = sqlx::query_as(
            "SELECT q.status, a.outcome FROM ai_processing_queue q JOIN ai_job_attempts a ON a.job_id = q.id WHERE q.id = 'retry' AND a.id = 'retry-current'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        let dead: (String, String) = sqlx::query_as(
            "SELECT q.status, a.outcome FROM ai_processing_queue q JOIN ai_job_attempts a ON a.job_id = q.id WHERE q.id = 'dead' AND a.id = 'dead-current'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            retry,
            ("pending".to_string(), "quality_retry_scheduled".to_string())
        );
        assert_eq!(dead, ("failed".to_string(), "dead_letter".to_string()));
    }

    #[tokio::test]
    async fn quality_retry_cools_only_the_failed_job_instance() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, attempts INTEGER NOT NULL, status TEXT NOT NULL, job_type TEXT NOT NULL, profile_id TEXT, payload TEXT, last_error TEXT, next_run_at DATETIME, completed_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, finished_at DATETIME, outcome TEXT, error TEXT)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, attempts, status, job_type) VALUES \
             ('failed-instance', 1, 'processing', 'auto_tagging'), \
             ('same-type-sibling', 0, 'pending', 'auto_tagging')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_job_attempts (id, job_id) VALUES ('failed-attempt', 'failed-instance')",
        )
        .execute(&pool)
        .await
        .unwrap();

        fail_or_retry_job(
            &pool,
            &AISettings::default(),
            None,
            "failed-instance",
            "failed-attempt",
            AUTO_TAGGING_JOB,
            None,
            None,
            &TitleTranslationJobError::limited("invalid structured output"),
        )
        .await
        .unwrap();

        let failed: (String, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT status, last_error, next_run_at FROM ai_processing_queue WHERE id = 'failed-instance'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(failed.0, "pending");
        assert!(failed
            .1
            .as_deref()
            .is_some_and(|error| error.starts_with(TASK_QUALITY_WAIT_ERROR)));
        assert!(failed.2.is_some());

        let sibling: (String, Option<String>, Option<String>) = sqlx::query_as(
            "SELECT status, last_error, next_run_at FROM ai_processing_queue WHERE id = 'same-type-sibling'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(sibling, ("pending".to_string(), None, None));
    }

    #[tokio::test]
    async fn retry_updates_the_existing_queue_row_without_replacing_job_data() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, attempts INTEGER NOT NULL, status TEXT NOT NULL, job_type TEXT NOT NULL, profile_id TEXT, payload TEXT, source_hash TEXT, last_error TEXT, next_run_at DATETIME, completed_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, finished_at DATETIME, outcome TEXT, error TEXT)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, attempts, status, job_type, profile_id, payload, source_hash, lease_expires_at) VALUES (?, 1, 'processing', ?, ?, ?, ?, datetime('now', '+10 minutes'))",
        )
        .bind("durable-job")
        .bind(CONTENT_ANALYSIS_RECONCILE_JOB)
        .bind("profile-a")
        .bind(r#"{"analysisId":"analysis-a"}"#)
        .bind("fingerprint-a")
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO ai_job_attempts (id, job_id) VALUES ('attempt-a', 'durable-job')")
            .execute(&pool)
            .await
            .unwrap();

        fail_or_retry_job(
            &pool,
            &AISettings::default(),
            None,
            "durable-job",
            "attempt-a",
            CONTENT_ANALYSIS_RECONCILE_JOB,
            None,
            Some("fingerprint-a"),
            &TitleTranslationJobError::retryable("database is locked"),
        )
        .await
        .unwrap();

        let row: (String, String, String, String, String) = sqlx::query_as(
            "SELECT id, status, payload, source_hash, profile_id FROM ai_processing_queue",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(
            row,
            (
                "durable-job".to_string(),
                "pending".to_string(),
                r#"{"analysisId":"analysis-a"}"#.to_string(),
                "fingerprint-a".to_string(),
                "profile-a".to_string(),
            )
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ai_processing_queue")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(count, 1);
    }

    #[tokio::test]
    async fn stale_attempt_cannot_complete_or_retry_a_reclaimed_job() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, attempts INTEGER NOT NULL, status TEXT NOT NULL, profile_id TEXT, last_error TEXT, next_run_at DATETIME, completed_at DATETIME, started_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, finished_at DATETIME, outcome TEXT, error TEXT)",
            "INSERT INTO ai_processing_queue (id, attempts, status) VALUES ('reclaimed-job', 2, 'processing')",
            "INSERT INTO ai_job_attempts (id, job_id, attempt_number, finished_at, outcome) VALUES ('stale-attempt', 'reclaimed-job', 1, CURRENT_TIMESTAMP, 'lease_expired'), ('current-attempt', 'reclaimed-job', 2, NULL, NULL)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }

        defer_job_for_dependency(
            &pool,
            "reclaimed-job",
            "stale-attempt",
            &ocr_dependency("archive-a", "fingerprint-a", 20),
        )
        .await
        .unwrap();
        complete_job(&pool, "reclaimed-job", "stale-attempt")
            .await
            .unwrap();
        fail_or_retry_job(
            &pool,
            &AISettings::default(),
            None,
            "reclaimed-job",
            "stale-attempt",
            AUTO_TAGGING_JOB,
            None,
            None,
            &TitleTranslationJobError::retryable("late worker response"),
        )
        .await
        .unwrap();

        let queue: (String, i64, Option<String>) = sqlx::query_as(
            "SELECT status, attempts, completed_at FROM ai_processing_queue WHERE id = 'reclaimed-job'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(queue, ("processing".to_string(), 2, None));
        let attempts: Vec<(String, Option<String>)> = sqlx::query_as(
            "SELECT id, outcome FROM ai_job_attempts WHERE job_id = 'reclaimed-job' ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(
            attempts,
            vec![
                ("current-attempt".to_string(), None),
                (
                    "stale-attempt".to_string(),
                    Some("lease_expired".to_string())
                ),
            ]
        );
    }

    #[tokio::test]
    async fn concurrent_sqlite_claims_settle_each_job_exactly_once() {
        let path = std::env::temp_dir().join(format!("otamoryx-claims-{}.sqlite", Uuid::new_v4()));
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(5)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(&path)
                    .create_if_missing(true)
                    .journal_mode(sqlx::sqlite::SqliteJournalMode::Wal)
                    .busy_timeout(Duration::from_secs(5)),
            )
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        sqlx::query("WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 60)
            INSERT INTO ai_processing_queue (id, job_type) SELECT 'test-job-' || i, 'tag_localization' FROM n")
            .execute(&pool).await.unwrap();
        let mut workers = tokio::task::JoinSet::new();
        for _ in 0..5 {
            let pool = pool.clone();
            workers.spawn(async move {
                let mut count = 0;
                while let Some(job) = claim_next_job(&pool).await.unwrap() {
                    complete_job(&pool, &job.id, &job.attempt_id).await.unwrap();
                    count += 1;
                }
                count
            });
        }
        let mut processed = 0;
        while let Some(result) = workers.join_next().await {
            processed += result.unwrap();
        }
        assert_eq!(processed, 60);
        let (completed, attempts, distinct_jobs): (i64, i64, i64) = sqlx::query_as(
            "SELECT (SELECT count(*) FROM ai_processing_queue WHERE status = 'completed' AND attempts = 1),
             count(*), count(DISTINCT job_id) FROM ai_job_attempts WHERE outcome = 'completed' AND finished_at IS NOT NULL",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!((completed, attempts, distinct_jobs), (60, 60, 60));
        pool.close().await;
        std::fs::remove_file(path).unwrap();
    }

    #[tokio::test]
    async fn completion_rolls_back_when_writing_attempt_outcome_fails() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        sqlx::query("INSERT INTO ai_processing_queue (id, job_type) VALUES ('test-job', 'tag_localization')")
            .execute(&pool).await.unwrap();
        let job = claim_next_job(&pool).await.unwrap().unwrap();
        sqlx::query(
            "CREATE TRIGGER reject_attempt_outcome BEFORE UPDATE OF finished_at ON ai_job_attempts
             BEGIN SELECT RAISE(ABORT, 'test write failure'); END",
        )
        .execute(&pool)
        .await
        .unwrap();
        assert!(complete_job(&pool, &job.id, &job.attempt_id).await.is_err());
        let state: (String, Option<String>) = sqlx::query_as(
            "SELECT q.status, a.finished_at FROM ai_processing_queue q JOIN ai_job_attempts a ON q.id = a.job_id",
        ).fetch_one(&pool).await.unwrap();
        assert_eq!(state, ("processing".into(), None));
    }

    #[tokio::test]
    async fn expired_lease_recovers_the_same_job_after_locked_failure_update() {
        let database_path =
            std::env::temp_dir().join(format!("otamoryx-ai-queue-lock-{}.sqlite", Uuid::new_v4()));
        let options = SqliteConnectOptions::new()
            .filename(&database_path)
            .create_if_missing(true)
            .busy_timeout(Duration::ZERO);
        let lock_pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options.clone())
            .await
            .unwrap();
        let worker_pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect_with(options)
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, attempts INTEGER NOT NULL, status TEXT NOT NULL, job_type TEXT NOT NULL, profile_id TEXT, payload TEXT, source_hash TEXT, last_error TEXT, next_run_at DATETIME, completed_at DATETIME, started_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, finished_at DATETIME, outcome TEXT, error TEXT)",
            "CREATE TABLE lock_guard (value INTEGER NOT NULL)",
            "INSERT INTO lock_guard (value) VALUES (0)",
        ] {
            sqlx::query(statement).execute(&lock_pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, attempts, status, job_type, profile_id, payload, source_hash, started_at, lease_expires_at) VALUES (?, 1, 'processing', ?, ?, ?, ?, datetime('now', '-11 minutes'), datetime('now', '-1 minute'))",
        )
        .bind("locked-job")
        .bind(CONTENT_ANALYSIS_RECONCILE_JOB)
        .bind("profile-b")
        .bind(r#"{"analysisId":"analysis-b"}"#)
        .bind("fingerprint-b")
        .execute(&lock_pool)
        .await
        .unwrap();
        sqlx::query("INSERT INTO ai_job_attempts (id, job_id) VALUES ('attempt-b', 'locked-job')")
            .execute(&lock_pool)
            .await
            .unwrap();

        let mut write_lock = lock_pool.begin().await.unwrap();
        sqlx::query("UPDATE lock_guard SET value = value + 1")
            .execute(&mut *write_lock)
            .await
            .unwrap();
        let update_error = fail_or_retry_job(
            &worker_pool,
            &AISettings::default(),
            None,
            "locked-job",
            "attempt-b",
            CONTENT_ANALYSIS_RECONCILE_JOB,
            None,
            Some("fingerprint-b"),
            &TitleTranslationJobError::retryable("database is locked"),
        )
        .await
        .unwrap_err();
        assert!(update_error.to_string().contains("database is locked"));

        let before_recovery: (String, String, String, String, String) = sqlx::query_as(
            "SELECT id, status, payload, source_hash, profile_id FROM ai_processing_queue",
        )
        .fetch_one(&worker_pool)
        .await
        .unwrap();
        assert_eq!(before_recovery.1, "processing");
        write_lock.rollback().await.unwrap();

        assert_eq!(release_expired_leases(&worker_pool).await.unwrap(), 1);
        let after_recovery: (String, String, String, String, String) = sqlx::query_as(
            "SELECT id, status, payload, source_hash, profile_id FROM ai_processing_queue",
        )
        .fetch_one(&worker_pool)
        .await
        .unwrap();
        assert_eq!(
            after_recovery,
            (
                "locked-job".to_string(),
                "pending".to_string(),
                r#"{"analysisId":"analysis-b"}"#.to_string(),
                "fingerprint-b".to_string(),
                "profile-b".to_string(),
            )
        );
        let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM ai_processing_queue")
            .fetch_one(&worker_pool)
            .await
            .unwrap();
        assert_eq!(count, 1);

        worker_pool.close().await;
        lock_pool.close().await;
        std::fs::remove_file(database_path).unwrap();
    }

    #[test]
    fn enabled_profiles_use_the_job_profile_then_configured_order() {
        let mut settings = AISettings::default();
        let mut primary = AIConnectionProfile::default_profile();
        primary.id = "primary".to_string();
        let mut disabled = AIConnectionProfile::default_profile();
        disabled.id = "disabled".to_string();
        disabled.enabled = false;
        let mut fallback = AIConnectionProfile::default_profile();
        fallback.id = "fallback".to_string();
        settings.profiles = vec![primary, disabled, fallback];
        settings.active_profile_id = "primary".to_string();

        assert_eq!(
            enabled_profile_ids_in_failover_order(&settings, None),
            vec!["primary", "fallback"]
        );
        assert_eq!(
            enabled_profile_ids_in_failover_order(&settings, Some("fallback")),
            vec!["fallback", "primary"]
        );
    }

    #[tokio::test]
    async fn unavailable_provider_moves_job_to_next_enabled_profile() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, attempts INTEGER NOT NULL, status TEXT NOT NULL, profile_id TEXT, last_error TEXT, next_run_at DATETIME, completed_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_provider_states (provider TEXT NOT NULL, model TEXT NOT NULL, blocked_until DATETIME, last_error TEXT, force_attempts_remaining INTEGER NOT NULL DEFAULT 0, failure_count INTEGER NOT NULL DEFAULT 0, probe_reserved_until DATETIME, updated_at DATETIME, PRIMARY KEY (provider, model))",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, started_at DATETIME, finished_at DATETIME, outcome TEXT, error TEXT)",
            "CREATE TABLE ai_queue_controls (job_type TEXT PRIMARY KEY, manually_paused INTEGER NOT NULL DEFAULT 0, force_next_model_attempt INTEGER NOT NULL DEFAULT 0, updated_at DATETIME)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, attempts, status, profile_id) VALUES ('job', 1, 'processing', 'primary')",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_job_attempts (id, job_id, attempt_number) VALUES ('primary-attempt', 'job', 1)",
        )
            .execute(&pool)
            .await
            .unwrap();

        let mut settings = AISettings::default();
        let mut primary = AIConnectionProfile::default_profile();
        primary.id = "primary".to_string();
        let mut fallback = AIConnectionProfile::default_profile();
        fallback.id = "fallback".to_string();
        fallback.connection.base_url = "http://fallback.example/v1".to_string();
        settings.profiles = vec![primary, fallback];
        settings.active_profile_id = "primary".to_string();
        let primary_settings = settings_for_profile(&settings, Some("primary")).unwrap();

        fail_or_retry_job(
            &pool,
            &settings,
            Some(&primary_settings),
            "job",
            "primary-attempt",
            TITLE_TRANSLATION_JOB,
            Some("archive"),
            None,
            &TitleTranslationJobError::provider_unavailable("primary unavailable", Some(120)),
        )
        .await
        .unwrap();

        let profile_id: String =
            sqlx::query_scalar("SELECT profile_id FROM ai_processing_queue WHERE id = 'job'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(profile_id, "fallback");
        let blocked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ai_provider_states WHERE provider = ? AND model = ?",
        )
        .bind(&primary_settings.connection.provider)
        .bind(provider_state_model(&primary_settings))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(blocked, 1);

        sqlx::query(
            "UPDATE ai_processing_queue SET status = 'processing', attempts = 2 WHERE id = 'job'",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_job_attempts (id, job_id, attempt_number) VALUES ('fallback-attempt', 'job', 2)",
        )
            .execute(&pool)
            .await
            .unwrap();
        let fallback_settings = settings_for_profile(&settings, Some("fallback")).unwrap();
        fail_or_retry_job(
            &pool,
            &settings,
            Some(&fallback_settings),
            "job",
            "fallback-attempt",
            TITLE_TRANSLATION_JOB,
            Some("archive"),
            None,
            &TitleTranslationJobError::provider_unavailable("fallback unavailable", Some(120)),
        )
        .await
        .unwrap();

        let (status, last_error): (String, String) =
            sqlx::query_as("SELECT status, last_error FROM ai_processing_queue WHERE id = 'job'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(status, "pending");
        assert!(last_error.starts_with(MODEL_AVAILABILITY_WAIT_ERROR));
        assert!(last_error.contains("fallback unavailable"));
    }

    #[tokio::test]
    async fn forced_model_continue_recools_after_the_configured_number_of_failed_probes() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE ai_provider_states (provider TEXT NOT NULL, model TEXT NOT NULL, blocked_until DATETIME, last_error TEXT, force_attempts_remaining INTEGER NOT NULL DEFAULT 0, failure_count INTEGER NOT NULL DEFAULT 0, probe_reserved_until DATETIME, updated_at DATETIME, PRIMARY KEY (provider, model))",
        )
        .execute(&pool)
        .await
        .unwrap();
        let settings = AISettings::default();
        block_provider_until(
            &pool,
            &settings,
            Utc::now() + ChronoDuration::minutes(5),
            "AI provider returned HTTP 429: rate limit",
        )
        .await
        .unwrap();
        sqlx::query(
            "UPDATE ai_provider_states SET force_attempts_remaining = ? WHERE provider = ? AND model = ?",
        )
        .bind(FORCED_MODEL_RETRY_ATTEMPTS)
        .bind(&settings.connection.provider)
        .bind(provider_state_model(&settings))
        .execute(&pool)
        .await
        .unwrap();

        for _ in 0..FORCED_MODEL_RETRY_ATTEMPTS {
            assert!(provider_is_available(&pool, &settings).await.unwrap());
            block_provider_until(
                &pool,
                &settings,
                Utc::now() + ChronoDuration::minutes(5),
                "AI provider returned HTTP 429: rate limit",
            )
            .await
            .unwrap();
        }
        assert!(!provider_is_available(&pool, &settings).await.unwrap());
        let remaining: i64 = sqlx::query_scalar(
            "SELECT force_attempts_remaining FROM ai_provider_states WHERE provider = ? AND model = ?",
        )
        .bind(&settings.connection.provider)
        .bind(provider_state_model(&settings))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(remaining, 0);
        let still_blocked: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ai_provider_states WHERE provider = ? AND model = ? \
             AND blocked_until IS NOT NULL AND julianday(blocked_until) > julianday('now')",
        )
        .bind(&settings.connection.provider)
        .bind(provider_state_model(&settings))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(still_blocked, 1);
    }

    #[tokio::test]
    async fn half_open_provider_allows_only_one_automatic_probe() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE ai_provider_states (provider TEXT NOT NULL, model TEXT NOT NULL, blocked_until DATETIME, last_error TEXT, force_attempts_remaining INTEGER NOT NULL DEFAULT 0, failure_count INTEGER NOT NULL DEFAULT 0, probe_reserved_until DATETIME, updated_at DATETIME, PRIMARY KEY (provider, model))",
        )
        .execute(&pool)
        .await
        .unwrap();
        let settings = AISettings::default();
        sqlx::query(
            "INSERT INTO ai_provider_states (provider, model, blocked_until, last_error) VALUES (?, ?, ?, ?)",
        )
        .bind(&settings.connection.provider)
        .bind(provider_state_model(&settings))
        .bind(Utc::now() - ChronoDuration::minutes(1))
        .bind("provider outage")
        .execute(&pool)
        .await
        .unwrap();

        assert!(provider_is_available(&pool, &settings).await.unwrap());
        assert!(!provider_is_available(&pool, &settings).await.unwrap());
        let reserved: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM ai_provider_states WHERE provider = ? AND model = ? AND probe_reserved_until IS NOT NULL",
        )
        .bind(&settings.connection.provider)
        .bind(provider_state_model(&settings))
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(reserved, 1);

        clear_provider_cooldown_after_success(&pool, &settings)
            .await
            .unwrap();
        assert!(provider_is_available(&pool, &settings).await.unwrap());
    }

    #[tokio::test]
    async fn provider_retry_backoff_is_exponential_and_honors_retry_after() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        sqlx::query(
            "CREATE TABLE ai_provider_states (provider TEXT NOT NULL, model TEXT NOT NULL, blocked_until DATETIME, last_error TEXT, force_attempts_remaining INTEGER NOT NULL DEFAULT 0, failure_count INTEGER NOT NULL DEFAULT 0, probe_reserved_until DATETIME, updated_at DATETIME, PRIMARY KEY (provider, model))",
        )
        .execute(&pool)
        .await
        .unwrap();
        let settings = AISettings::default();
        assert_eq!(
            provider_retry_delay_seconds(&pool, &settings, None)
                .await
                .unwrap(),
            15
        );
        block_provider_until(
            &pool,
            &settings,
            Utc::now() + ChronoDuration::seconds(15),
            "provider outage",
        )
        .await
        .unwrap();
        assert_eq!(
            provider_retry_delay_seconds(&pool, &settings, None)
                .await
                .unwrap(),
            30
        );
        block_provider_until(
            &pool,
            &settings,
            Utc::now() + ChronoDuration::seconds(30),
            "provider outage",
        )
        .await
        .unwrap();
        assert_eq!(
            provider_retry_delay_seconds(&pool, &settings, None)
                .await
                .unwrap(),
            60
        );
        assert_eq!(
            provider_retry_delay_seconds(&pool, &settings, Some(120))
                .await
                .unwrap(),
            120
        );
        assert_eq!(
            provider_retry_delay_seconds(&pool, &settings, Some(0))
                .await
                .unwrap(),
            1
        );
        assert_eq!(
            provider_retry_delay_seconds(&pool, &settings, Some(100_000))
                .await
                .unwrap(),
            86_400
        );
    }

    #[tokio::test]
    async fn unavailable_models_defer_only_the_affected_task_queue() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, archive_id TEXT NOT NULL, status TEXT NOT NULL, priority INTEGER NOT NULL, attempts INTEGER NOT NULL, job_type TEXT NOT NULL, source_hash TEXT, payload TEXT, profile_id TEXT, last_error TEXT, next_run_at DATETIME, started_at DATETIME, lease_expires_at DATETIME, created_at DATETIME)",
            "CREATE TABLE ai_provider_states (provider TEXT NOT NULL, model TEXT NOT NULL, blocked_until DATETIME, last_error TEXT, force_attempts_remaining INTEGER NOT NULL DEFAULT 0, failure_count INTEGER NOT NULL DEFAULT 0, probe_reserved_until DATETIME, updated_at DATETIME, PRIMARY KEY (provider, model))",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, started_at DATETIME, finished_at DATETIME, outcome TEXT, error TEXT)",
            "CREATE TABLE ai_queue_controls (job_type TEXT PRIMARY KEY, manually_paused INTEGER NOT NULL DEFAULT 0, force_next_model_attempt INTEGER NOT NULL DEFAULT 0, updated_at DATETIME)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }

        let settings = AISettings::default();
        block_provider_until(
            &pool,
            &settings,
            Utc::now() + ChronoDuration::minutes(5),
            "AI provider returned HTTP 429: rate limit",
        )
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, archive_id, status, priority, attempts, job_type, next_run_at, created_at) VALUES \
             ('claimed', 'archive-a', 'processing', 0, 1, 'title_translation', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP), \
             ('same-task', 'archive-b', 'pending', 0, 0, 'title_translation', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP), \
             ('other-task', 'archive-c', 'pending', 0, 0, 'ocr_extract', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .unwrap();
        sqlx::query(
            "INSERT INTO ai_job_attempts (id, job_id, attempt_number) VALUES ('claimed-attempt', 'claimed', 1)",
        )
        .execute(&pool)
        .await
        .unwrap();

        defer_job_type_for_unavailable_models(
            &pool,
            &settings,
            &ClaimedJob {
                id: "claimed".to_string(),
                attempt_id: "claimed-attempt".to_string(),
                archive_id: Some("archive-a".to_string()),
                source_hash: None,
                job_type: TITLE_TRANSLATION_JOB.to_string(),
                payload: None,
                profile_id: None,
                quality_retry: false,
            },
        )
        .await
        .unwrap();

        let deferred: Vec<(String, String, Option<String>)> = sqlx::query_as(
            "SELECT id, status, last_error FROM ai_processing_queue WHERE id IN ('claimed', 'same-task') ORDER BY id",
        )
        .fetch_all(&pool)
        .await
        .unwrap();
        assert_eq!(deferred.len(), 2);
        assert!(deferred.iter().all(|(_, status, error)| {
            status == "pending"
                && error
                    .as_deref()
                    .is_some_and(|message| message.starts_with(MODEL_AVAILABILITY_WAIT_ERROR))
        }));
        let other_task: (String, Option<String>) = sqlx::query_as(
            "SELECT status, last_error FROM ai_processing_queue WHERE id = 'other-task'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(other_task, ("pending".to_string(), None));
    }

    #[tokio::test]
    async fn lane_worker_only_claims_its_own_executor_lane_and_skips_retired_theme_jobs() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, archive_id TEXT NOT NULL, status TEXT NOT NULL, priority INTEGER NOT NULL, attempts INTEGER NOT NULL, job_type TEXT NOT NULL, payload TEXT, source_hash TEXT, profile_id TEXT, executor_lane TEXT NOT NULL, created_at DATETIME NOT NULL, next_run_at DATETIME, started_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_queue_controls (job_type TEXT PRIMARY KEY, manually_paused INTEGER NOT NULL DEFAULT 0, force_next_model_attempt INTEGER NOT NULL DEFAULT 0, updated_at DATETIME)",
            "CREATE TABLE ai_queue_scheduler_state (id TEXT PRIMARY KEY, last_job_type TEXT, updated_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, started_at DATETIME, finished_at DATETIME, outcome TEXT, error TEXT)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }
        sqlx::query("INSERT INTO ai_queue_scheduler_state (id) VALUES ('default')")
            .execute(&pool)
            .await
            .unwrap();
        sqlx::query(
            "INSERT INTO ai_processing_queue (id, archive_id, status, priority, attempts, job_type, executor_lane, created_at, next_run_at) VALUES \
             ('llm-first', 'archive-a', 'pending', 100, 0, 'title_translation', 'llm', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP), \
             ('ocr-work', 'archive-b', 'pending', 1, 0, 'ocr_extract', 'ocr', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP), \
             ('canonical-work', 'archive-c', 'pending', 1000, 0, 'content_analysis_canonicalize', 'llm', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .unwrap();

        let ocr_job = claim_next_job_for_lane(&pool, Some("ocr"))
            .await
            .unwrap()
            .expect("OCR worker should claim its own queued work");
        assert_eq!(ocr_job.id, "ocr-work");

        let llm_job = claim_next_job_for_lane_excluding(
            &pool,
            Some("llm"),
            Some(CONTENT_ANALYSIS_CANONICALIZE_JOB),
        )
        .await
        .unwrap()
        .expect("LLM worker should still claim its own queued work");
        assert_eq!(llm_job.id, "llm-first");

        assert!(
            claim_next_job_for_lane(&pool, Some("llm"))
                .await
                .unwrap()
                .is_none(),
            "retired theme work must not be claimed"
        );
    }

    #[tokio::test]
    async fn claim_rolls_back_queue_state_when_attempt_insert_fails() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, archive_id TEXT, status TEXT NOT NULL, priority INTEGER NOT NULL, attempts INTEGER NOT NULL, job_type TEXT NOT NULL, payload TEXT, source_hash TEXT, profile_id TEXT, executor_lane TEXT NOT NULL, created_at DATETIME NOT NULL, next_run_at DATETIME, started_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_queue_scheduler_state (id TEXT PRIMARY KEY, last_job_type TEXT, updated_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, attempt_number INTEGER NOT NULL, started_at DATETIME, finished_at DATETIME, outcome TEXT, error TEXT, UNIQUE(job_id, attempt_number))",
            "INSERT INTO ai_queue_scheduler_state (id) VALUES ('default')",
            "INSERT INTO ai_processing_queue (id, archive_id, status, priority, attempts, job_type, executor_lane, created_at, next_run_at) VALUES ('job', 'archive', 'pending', 0, 0, 'title_translation', 'llm', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
            "INSERT INTO ai_job_attempts (id, job_id, attempt_number, started_at, finished_at, outcome) VALUES ('existing', 'job', 1, CURRENT_TIMESTAMP, CURRENT_TIMESTAMP, 'retry_scheduled')",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }

        assert!(claim_next_job(&pool).await.is_err());

        let queue: (String, i64) =
            sqlx::query_as("SELECT status, attempts FROM ai_processing_queue WHERE id = 'job'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(queue, ("pending".to_string(), 0));
        let scheduler: Option<String> = sqlx::query_scalar(
            "SELECT last_job_type FROM ai_queue_scheduler_state WHERE id = 'default'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(scheduler, None);
        let attempt_count: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM ai_job_attempts WHERE job_id = 'job'")
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_eq!(attempt_count, 1);
    }

    #[tokio::test]
    async fn releases_stale_lease_less_processing_rows_without_active_attempts() {
        let pool = sqlx::sqlite::SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        for statement in [
            "CREATE TABLE ai_processing_queue (id TEXT PRIMARY KEY, status TEXT NOT NULL, started_at DATETIME, lease_expires_at DATETIME)",
            "CREATE TABLE ai_job_attempts (id TEXT PRIMARY KEY, job_id TEXT NOT NULL, finished_at DATETIME, outcome TEXT, error TEXT)",
            "INSERT INTO ai_processing_queue (id, status, started_at, lease_expires_at) VALUES ('orphan', 'processing', datetime('now', '-11 minutes'), NULL), ('active', 'processing', CURRENT_TIMESTAMP, NULL)",
            "INSERT INTO ai_job_attempts (id, job_id, finished_at, outcome) VALUES ('active-attempt', 'active', NULL, NULL)",
        ] {
            sqlx::query(statement).execute(&pool).await.unwrap();
        }

        assert_eq!(release_expired_leases(&pool).await.unwrap(), 1);

        let statuses: Vec<(String, String)> =
            sqlx::query_as("SELECT id, status FROM ai_processing_queue ORDER BY id")
                .fetch_all(&pool)
                .await
                .unwrap();
        assert_eq!(
            statuses,
            vec![
                ("active".to_string(), "processing".to_string()),
                ("orphan".to_string(), "pending".to_string()),
            ]
        );
        let active_attempt: (Option<String>, Option<String>) = sqlx::query_as(
            "SELECT finished_at, outcome FROM ai_job_attempts WHERE id = 'active-attempt'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(active_attempt, (None, None));
    }
}
