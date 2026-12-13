//! Read-only qualification shared by recommendation scoring and its preference explanation.
use std::collections::HashSet;

use serde_json::Value;
use sqlx::Row;

use super::learning::{condition_is_ordinary_tag, observing_soft_lift};
use crate::services::recommendations::tag_seeds::evidence_is_current;

pub(crate) fn current_observing_soft_lift(
    candidate: &sqlx::sqlite::SqliteRow,
    condition: &Value,
    metadata_namespaces: &HashSet<String>,
    snapshot: &Value,
) -> Option<f64> {
    if !evidence_is_current(
        candidate
            .get::<Option<String>, _>("evidence_json")
            .as_deref(),
        snapshot,
    ) || candidate
        .get::<Option<String>, _>("feature_kind")
        .as_deref()
        != Some("binary")
        || !condition_is_ordinary_tag(condition, metadata_namespaces)
    {
        return None;
    }
    observing_soft_lift(
        candidate.get("unique_archive_count"),
        candidate.get("informative_result_count"),
        candidate.get("positive_support"),
        candidate.get("negative_support"),
        candidate.get("lift"),
    )
}
