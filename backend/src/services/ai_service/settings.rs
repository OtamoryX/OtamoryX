use super::*;
use crate::models::{
    AITagRelationSettings, AITaskExecutionSettings, AIWorkflowTask, AI_SETTINGS_VERSION,
};

pub async fn load_ai_settings(pool: &Pool<Sqlite>) -> Result<AISettings> {
    // Read the configuration and its separately stored credentials from one database snapshot.
    let rows = sqlx::query(
        "SELECT key, value FROM settings WHERE key IN (?, ?) OR key LIKE 'ai_connection_api_key:%'",
    )
    .bind(SETTINGS_KEY)
    .bind(JEV_API_KEY_SETTINGS_KEY)
    .fetch_all(pool)
    .await?;
    let mut stored_values = rows
        .into_iter()
        .map(|row| (row.get::<String, _>("key"), row.get::<String, _>("value")))
        .collect::<std::collections::HashMap<_, _>>();
    let stored_raw = stored_values.remove(SETTINGS_KEY);
    let mut settings: AISettings = stored_raw
        .as_deref()
        .map(deserialize_stored_settings)
        .unwrap_or_default();

    settings.settings_version = AI_SETTINGS_VERSION;
    normalize_execution_settings(&mut settings);
    normalize_profiles(&mut settings)?;
    for profile in &mut settings.profiles {
        profile.connection.api_key = stored_values
            .get(&profile_api_key_settings_key(&profile.id))
            .cloned();
        profile.connection.api_key_configured =
            configured_api_key_for_connection(&profile.connection).is_some();
    }
    let mut jev_api_key = stored_values.get(JEV_API_KEY_SETTINGS_KEY).cloned();
    // The old lane borrowed a selected profile key. Copy it once into the independent JEV key
    // so existing installations keep working after profileId is removed from the contract.
    if jev_api_key.is_none() {
        if let Some(profile_id) = stored_raw.as_deref().and_then(legacy_relation_profile_id) {
            let legacy_key = stored_values
                .get(&profile_api_key_settings_key(&profile_id))
                .cloned()
                .filter(|key| !key.trim().is_empty());
            if let Some(legacy_key) = legacy_key {
                sqlx::query(
                    "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, CURRENT_TIMESTAMP) \
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                )
                .bind(JEV_API_KEY_SETTINGS_KEY)
                .bind(&legacy_key)
                .execute(pool)
                .await?;
                jev_api_key = Some(legacy_key);
            }
        }
    }
    settings.features.recommendations.tag_relation.api_key = jev_api_key;
    settings
        .features
        .recommendations
        .tag_relation
        .api_key_configured = settings
        .features
        .recommendations
        .tag_relation
        .api_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty());
    sync_active_connection(&mut settings)?;
    Ok(settings)
}

pub(crate) fn deserialize_stored_settings(raw: &str) -> AISettings {
    let mut settings = serde_json::from_str(raw).unwrap_or_default();
    normalize_tag_relation_settings(&mut settings);
    settings
}

/// Read the scoring configuration from the same snapshot as a claim, reservation, or result.
pub(crate) async fn load_tag_relation_settings_in_transaction(
    transaction: &mut sqlx::Transaction<'_, Sqlite>,
) -> Result<AISettings> {
    let rows = sqlx::query("SELECT key, value FROM settings WHERE key IN (?, ?)")
        .bind(SETTINGS_KEY)
        .bind(JEV_API_KEY_SETTINGS_KEY)
        .fetch_all(&mut **transaction)
        .await?;
    let mut settings = AISettings::default();
    let mut key = None;
    for row in rows {
        match row.get::<&str, _>("key") {
            SETTINGS_KEY => settings = deserialize_stored_settings(row.get("value")),
            JEV_API_KEY_SETTINGS_KEY => key = Some(row.get("value")),
            _ => unreachable!("only the two scoring settings were selected"),
        }
    }
    settings.features.recommendations.tag_relation.api_key = key;
    Ok(settings)
}

pub async fn save_ai_settings(pool: &Pool<Sqlite>, mut settings: AISettings) -> Result<()> {
    settings.settings_version = AI_SETTINGS_VERSION;
    normalize_execution_settings(&mut settings);
    normalize_tag_relation_settings(&mut settings);
    normalize_profiles(&mut settings)?;
    let stored = load_ai_settings(pool).await?;
    let submitted_jev_key = settings
        .features
        .recommendations
        .tag_relation
        .api_key
        .take()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty());
    let effective_jev_key =
        submitted_jev_key.or_else(|| stored.features.recommendations.tag_relation.api_key.clone());
    settings.features.recommendations.tag_relation.api_key = effective_jev_key.clone();
    settings
        .features
        .recommendations
        .tag_relation
        .api_key_configured = effective_jev_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty());
    let prior_relation = &stored.features.recommendations.tag_relation;
    let next_relation = &settings.features.recommendations.tag_relation;
    let relation_scan_requested = stored.features.recommendations.tag_graph_enabled
        != settings.features.recommendations.tag_graph_enabled
        || prior_relation.candidate_algorithm_version != next_relation.candidate_algorithm_version
        || crate::services::ai_service::tag_relation_scorer_version(prior_relation, false)
            != crate::services::ai_service::tag_relation_scorer_version(next_relation, false)
        || crate::services::ai_service::tag_relation_is_available(&stored)
            != crate::services::ai_service::tag_relation_is_available(&settings);
    let relation_worker_wake = relation_scan_requested
        || prior_relation.max_pairs_per_trigger != next_relation.max_pairs_per_trigger;
    validate_settings(&settings)?;
    let submitted_keys: Vec<(String, String)> = settings
        .profiles
        .iter_mut()
        .filter_map(|profile| {
            profile
                .connection
                .api_key
                .take()
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty())
                .map(|key| (profile.id.clone(), key))
        })
        .collect();
    sync_active_connection(&mut settings)?;

    let stored_json = serde_json::to_string(&settings)?;
    let should_resume_jev_queue =
        !tag_relation_is_available(&stored) && tag_relation_is_available(&settings);
    let mut transaction = pool.begin().await?;
    sqlx::query(
        "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, CURRENT_TIMESTAMP) \
         ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
    )
    .bind(SETTINGS_KEY)
    .bind(stored_json)
    .execute(&mut *transaction)
    .await?;

    // Persist API keys independently so ordinary settings reads and responses cannot expose them.
    for (profile_id, api_key) in submitted_keys {
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, CURRENT_TIMESTAMP) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(profile_api_key_settings_key(&profile_id))
        .bind(api_key)
        .execute(&mut *transaction)
        .await?;
    }
    if let Some(api_key) = effective_jev_key {
        sqlx::query(
            "INSERT INTO settings (key, value, updated_at) VALUES (?, ?, CURRENT_TIMESTAMP) \
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
        )
        .bind(JEV_API_KEY_SETTINGS_KEY)
        .bind(api_key)
        .execute(&mut *transaction)
        .await?;
    }

    let active_profile_ids: HashSet<&str> = settings
        .profiles
        .iter()
        .map(|profile| profile.id.as_str())
        .collect();
    let stored_key_names = sqlx::query_scalar::<_, String>(
        "SELECT key FROM settings WHERE key LIKE 'ai_connection_api_key:%'",
    )
    .fetch_all(&mut *transaction)
    .await?;
    for key_name in stored_key_names {
        let profile_id = key_name
            .strip_prefix(PROFILE_API_KEY_PREFIX)
            .unwrap_or_default();
        if !active_profile_ids.contains(profile_id) {
            sqlx::query("DELETE FROM settings WHERE key = ?")
                .bind(key_name)
                .execute(&mut *transaction)
                .await?;
        }
    }
    if should_resume_jev_queue {
        sqlx::query(
            "INSERT INTO ai_queue_controls (job_type, manually_paused, force_next_model_attempt, updated_at) \
             VALUES (?, 0, 0, CURRENT_TIMESTAMP) \
             ON CONFLICT(job_type) DO UPDATE SET manually_paused = 0, force_next_model_attempt = 0, updated_at = CURRENT_TIMESTAMP",
        )
        .bind(TAG_RELATION_JEV_JOB)
        .execute(&mut *transaction)
        .await?;
    }
    transaction.commit().await?;
    // Wake the in-process scheduler and workers after the durable settings update. This also
    // allows a queue that was waiting on a disabled profile to resume immediately.
    // Publish invalidation only after commit. In-flight snapshot loads check this revision before
    // caching their result; disabled slots listen to settings changes, not ordinary job wakeups.
    ai_queue_signal().settings_updated();
    notify_ai_queue();
    if relation_scan_requested {
        crate::services::recommendations::tag_cooccurrence::request_tag_relation_reconciliation();
    } else if relation_worker_wake {
        crate::services::recommendations::tag_cooccurrence::notify_tag_relation_reconciliation_worker();
    }
    Ok(())
}

pub(super) fn normalize_execution_settings(settings: &mut AISettings) {
    let global_image_limit = settings.execution.max_images_per_task.max(1);
    for execution in [
        &mut settings.features.content_understanding.execution,
        &mut settings.features.auto_tagging.execution,
    ] {
        if let Some(limit) = execution.max_images_per_request.as_mut() {
            *limit = (*limit).min(global_image_limit);
        }
    }
}

pub(super) fn normalize_tag_relation_settings(settings: &mut AISettings) {
    let defaults = AITagRelationSettings::default();
    let tag_relation = &mut settings.features.recommendations.tag_relation;
    if tag_relation.transport.trim().is_empty() {
        tag_relation.transport = defaults.transport;
    }
    if tag_relation.endpoint.trim().is_empty() {
        tag_relation.endpoint = defaults.endpoint;
    }
    if tag_relation.gpu_gate_endpoint.trim().is_empty() {
        tag_relation.gpu_gate_endpoint = defaults.gpu_gate_endpoint;
    }
    if tag_relation.ollama_endpoint.trim().is_empty() {
        tag_relation.ollama_endpoint = defaults.ollama_endpoint;
    }
    if tag_relation.model.trim().is_empty() {
        tag_relation.model = defaults.model;
    }
    if tag_relation.prompt_version == "jev-tag-relation-choice-alpha-v1" {
        tag_relation.prompt_version = defaults.prompt_version;
    }
    if tag_relation.schema_version == "jev-alpha-choice-relation-v1" {
        tag_relation.schema_version = defaults.schema_version;
    }
}

pub fn settings_for_response(mut settings: AISettings) -> AISettings {
    for profile in &mut settings.profiles {
        profile.connection.api_key_configured =
            configured_api_key_for_connection(&profile.connection).is_some();
        profile.connection.api_key = None;
    }
    settings
        .features
        .recommendations
        .tag_relation
        .api_key_configured = settings
        .features
        .recommendations
        .tag_relation
        .api_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty());
    settings.features.recommendations.tag_relation.api_key = None;
    let _ = sync_active_connection(&mut settings);
    settings.connection.api_key = None;
    settings
}

pub fn settings_for_connection_test(
    stored: &AISettings,
    mut provided: AISettings,
) -> Result<AISettings> {
    normalize_execution_settings(&mut provided);
    normalize_profiles(&mut provided)?;
    for profile in &mut provided.profiles {
        if profile.connection.api_key.is_none() {
            if let Some(stored_profile) = stored.profiles.iter().find(|item| item.id == profile.id)
            {
                profile.connection.api_key = stored_profile.connection.api_key.clone();
                profile.connection.api_key_configured =
                    stored_profile.connection.api_key_configured;
            }
        }
    }
    if provided
        .features
        .recommendations
        .tag_relation
        .api_key
        .is_none()
    {
        provided.features.recommendations.tag_relation.api_key =
            stored.features.recommendations.tag_relation.api_key.clone();
    }
    provided
        .features
        .recommendations
        .tag_relation
        .api_key_configured = provided
        .features
        .recommendations
        .tag_relation
        .api_key
        .as_deref()
        .is_some_and(|key| !key.trim().is_empty());
    sync_active_connection(&mut provided)?;
    validate_settings(&provided)?;
    Ok(provided)
}

pub fn provider_state_model(settings: &AISettings) -> String {
    format!(
        "{}:{}",
        settings.connection.base_url.trim_end_matches('/'),
        settings.connection.model
    )
}

fn profile_api_key_settings_key(profile_id: &str) -> String {
    format!("{PROFILE_API_KEY_PREFIX}{profile_id}")
}

fn legacy_relation_profile_id(raw: &str) -> Option<String> {
    let profile_id = serde_json::from_str::<serde_json::Value>(raw)
        .ok()?
        .pointer("/features/recommendations/tagRelation/profileId")?
        .as_str()?
        .trim()
        .to_string();
    (!profile_id.is_empty() && profile_id != "auto").then_some(profile_id)
}

fn normalize_profiles(settings: &mut AISettings) -> Result<()> {
    if settings.profiles.is_empty() {
        settings.profiles.push(AIConnectionProfile {
            id: "default".to_string(),
            name: "Default".to_string(),
            enabled: true,
            connection: settings.connection.clone(),
        });
    }
    for profile in &mut settings.profiles {
        if profile.connection.provider == "ollama" && profile.connection.ollama_max_num_ctx == 0 {
            // Older profiles treated zero as "do not send num_ctx". Native Ollama now always
            // receives the configured context window, so migrate those profiles to the visual
            // model recommendation instead of making existing installations unsaveable.
            profile.connection.ollama_max_num_ctx = 16_384;
        }
        if profile.connection.context_window_tokens == 0 {
            profile.connection.context_window_tokens =
                profile.connection.ollama_max_num_ctx.max(16_384);
        }
        if profile.connection.vision_capable {
            profile.connection.context_window_tokens =
                profile.connection.context_window_tokens.max(16_384);
        }
    }
    if settings.active_profile_id.trim().is_empty()
        || !settings
            .profiles
            .iter()
            .any(|profile| profile.id == settings.active_profile_id)
    {
        settings.active_profile_id = settings.profiles[0].id.clone();
    }
    sync_active_connection(settings)
}

fn sync_active_connection(settings: &mut AISettings) -> Result<()> {
    let profile = settings
        .profiles
        .iter()
        .find(|profile| profile.id == settings.active_profile_id)
        .ok_or_else(|| anyhow!("Active AI profile does not exist"))?;
    settings.connection = profile.connection.clone();
    Ok(())
}

pub fn settings_for_profile(settings: &AISettings, profile_id: Option<&str>) -> Result<AISettings> {
    let mut selected = settings.clone();
    if let Some(profile_id) = profile_id {
        selected.active_profile_id = profile_id.to_string();
    }
    sync_active_connection(&mut selected)?;
    Ok(selected)
}

pub fn settings_for_task_profile(
    settings: &AISettings,
    task: AIWorkflowTask,
    require_vision: bool,
) -> Result<AISettings> {
    if settings.profiles.is_empty() {
        return Ok(settings.clone());
    }
    let profile_id = select_enabled_profile_id_for_task(settings, task, require_vision)
        .ok_or_else(|| anyhow!("No enabled AI profile is available for this task"))?;
    settings_for_profile(settings, Some(&profile_id))
}

/// Prefer the active profile when it satisfies the requested capability, then fall back to an
/// enabled profile. Vision work can deliberately fall back to a text profile when no vision
/// model is configured; callers then omit image input and use metadata/OCR context only.
pub fn select_enabled_profile_id(settings: &AISettings, require_vision: bool) -> Option<String> {
    let matches = |profile: &AIConnectionProfile| {
        profile.enabled && (!require_vision || profile.connection.vision_capable)
    };
    settings
        .profiles
        .iter()
        .find(|profile| profile.id == settings.active_profile_id && matches(profile))
        .or_else(|| settings.profiles.iter().find(|profile| matches(*profile)))
        .map(|profile| profile.id.clone())
}

pub fn task_execution_settings(
    settings: &AISettings,
    task: AIWorkflowTask,
) -> &AITaskExecutionSettings {
    match task {
        AIWorkflowTask::TitleLocalization => &settings.features.title_translation.execution,
        AIWorkflowTask::TagLocalization => &settings.features.tag_localization.execution,
        AIWorkflowTask::ContentUnderstanding => &settings.features.content_understanding.execution,
        AIWorkflowTask::TagGeneration => &settings.features.auto_tagging.execution,
        AIWorkflowTask::TagRelation => &settings.features.recommendations.tag_relation.execution,
    }
}

/// The quality retry variant is deliberately narrower than a task override. It changes only
/// sampling temperature for a failed durable task and leaves the selected profile, thinking
/// policy, budgets, timeouts, and prompt settings untouched.
pub const QUALITY_RETRY_TEMPERATURE_DELTA: f64 = 0.1;

pub fn settings_for_task_quality_retry(
    settings: &AISettings,
    task: AIWorkflowTask,
    enabled: bool,
) -> AISettings {
    if !enabled {
        return settings.clone();
    }
    let mut retry = settings.clone();
    let execution = match task {
        AIWorkflowTask::TitleLocalization => &mut retry.features.title_translation.execution,
        AIWorkflowTask::TagLocalization => &mut retry.features.tag_localization.execution,
        AIWorkflowTask::ContentUnderstanding => &mut retry.features.content_understanding.execution,
        AIWorkflowTask::TagGeneration => &mut retry.features.auto_tagging.execution,
        AIWorkflowTask::TagRelation => &mut retry.features.recommendations.tag_relation.execution,
    };
    execution.temperature = (execution.temperature + QUALITY_RETRY_TEMPERATURE_DELTA).min(2.0);
    retry
}

/// Resolves the preferred profile for a business workflow. `auto` preserves the existing active
/// profile and capability fallback behavior, while a selected profile pins the initial queue
/// attempt without disabling the queue's provider-failure fallback.
pub fn select_enabled_profile_id_for_task(
    settings: &AISettings,
    task: AIWorkflowTask,
    require_vision: bool,
) -> Option<String> {
    let preferred = task_execution_settings(settings, task).profile_id.trim();
    if !preferred.is_empty() && preferred != "auto" {
        return settings
            .profiles
            .iter()
            .find(|profile| {
                profile.id == preferred
                    && profile.enabled
                    && (!require_vision || profile.connection.vision_capable)
            })
            .map(|profile| profile.id.clone());
    }
    select_enabled_profile_id(settings, require_vision)
}

/// Applies a task's execution overrides after the queue has chosen its active profile. Keeping
/// this separate from profile selection lets task configuration remain stable while provider
/// failover still works normally.
pub fn settings_for_task_execution(settings: &AISettings, task: AIWorkflowTask) -> AISettings {
    let execution = task_execution_settings(settings, task);
    let mut effective = settings.clone();
    let timeout = execution
        .timeout_seconds
        .unwrap_or(settings.execution.timeout_seconds);
    effective.connection.timeout_seconds = timeout;
    let mut first_token_timeout =
        if task == AIWorkflowTask::ContentUnderstanding || task == AIWorkflowTask::TagGeneration {
            90
        } else {
            effective.connection.first_token_timeout_seconds
        };
    if let Some(task_first_token) = execution.first_token_timeout_seconds {
        first_token_timeout = task_first_token;
    }
    effective.connection.first_token_timeout_seconds = first_token_timeout.min(timeout).max(1);
    match execution.thinking_mode.as_str() {
        "enabled" => effective.connection.ollama_thinking = true,
        "disabled" => effective.connection.ollama_thinking = false,
        _ => {}
    }
    let native_ollama_thinking =
        effective.connection.provider == "ollama" && effective.connection.ollama_thinking;
    if native_ollama_thinking {
        if let Some(context_window_tokens) = execution.thinking_context_window_tokens {
            effective.connection.ollama_max_num_ctx = context_window_tokens;
            effective.connection.context_window_tokens = context_window_tokens;
        }
    }
    effective.execution.resolved_output_token_limit = Some(if native_ollama_thinking {
        execution
            .thinking_output_token_limit
            .unwrap_or(settings.execution.thinking_output_token_limit)
    } else {
        execution
            .output_token_limit
            .unwrap_or(settings.execution.output_token_limit)
    });
    effective.execution.resolved_temperature = Some(execution.temperature);
    if let Some(max_images) = execution.max_images_per_request {
        effective.execution.max_images_per_task =
            effective.execution.max_images_per_task.min(max_images);
    }
    effective
}

pub fn task_system_prompt(settings: &AISettings, task: AIWorkflowTask, base: &str) -> String {
    if task == AIWorkflowTask::TagLocalization {
        return base.to_string();
    }
    let instructions = task_execution_settings(settings, task)
        .additional_instructions
        .trim();
    if instructions.is_empty() {
        return base.to_string();
    }
    format!(
        "{base}\n\nAdditional administrator guidance: {instructions}\nKeep the required JSON output, application-owned schema, and input-data boundary unchanged."
    )
}
