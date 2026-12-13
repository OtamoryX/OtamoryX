use crate::middleware::auth::AuthInfo;
use crate::middleware::path_permission;
use crate::models::{Archive, TagModel};
use crate::services::{
    is_system_managed_theme_namespace, ArchiveCacheService, ArchiveDeleteTarget,
    ArchiveDeletionService, ArchiveService, CurationService, TrashService,
};
use axum::{
    body::Body,
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::Response,
    Json,
};
use serde::Deserialize;
use sqlx::{Pool, Row, Sqlite};
use std::sync::Arc;

// 缓存服务现在通过扩展传递，不再需要全局静态变量

pub async fn get_archive(
    State(pool): State<Pool<Sqlite>>,
    Path(id): Path<String>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
) -> Result<Json<Archive>, StatusCode> {
    // 从数据库获取档案信息
    let row = sqlx::query(
        "SELECT id, title, subtitle, subtitle_language, path, file_hash, file_size, page_count, created_at, updated_at
         FROM archives
         WHERE id = ?",
    )
    .bind(&id)
    .fetch_optional(&pool)
    .await
    .map_err(|e| {
        tracing::error!("Database error getting archive: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let archive_data = row.ok_or(StatusCode::NOT_FOUND)?;

    // 检查用户是否有访问此路径的权限
    let archive_path: String = archive_data.get("path");
    if !path_permission::has_path_permission(&pool, &auth, &archive_path).await? {
        tracing::warn!(
            "User {} denied access to path {}",
            auth.user_id,
            archive_path
        );
        return Err(StatusCode::FORBIDDEN);
    }

    // 获取档案的标签
    let tag_rows = sqlx::query(
        "SELECT t.id, t.name, t.namespace, l.name AS localized_name
         FROM tags t 
         INNER JOIN archive_tags at ON t.id = at.tag_id 
         LEFT JOIN tag_localizations l ON l.tag_id = t.id AND l.locale = 'zh-Hans' AND l.status = 'completed'
         WHERE at.archive_id = ?",
    )
    .bind(&id)
    .fetch_all(&pool)
    .await
    .map_err(|e| {
        tracing::error!("Database error getting archive tags: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    let tags = tag_rows
        .into_iter()
        .map(|tag| TagModel {
            id: tag.get("id"),
            name: tag.get("name"),
            namespace: tag.get("namespace"),
            localized_name: tag.get("localized_name"),
        })
        .collect();

    let mut archive = Archive {
        id: archive_data.get("id"),
        title: archive_data.get("title"),
        subtitle: archive_data.get("subtitle"),
        subtitle_language: archive_data.get("subtitle_language"),
        path: archive_path,
        file_size: archive_data.get("file_size"),
        page_count: archive_data.get("page_count"),
        hash: archive_data.get("file_hash"),
        created_at: archive_data.get("created_at"),
        updated_at: archive_data.get("updated_at"),
        tags,
    };

    crate::services::personal_state::hydrate_archive_tags(
        &pool,
        &auth.user_id,
        std::slice::from_mut(&mut archive),
    )
    .await
    .map_err(|error| {
        tracing::error!(%error, "personal state hydration failed");
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    Ok(Json(archive))
}

pub async fn set_archive_like(
    State(pool): State<Pool<Sqlite>>,
    Path(archive_id): Path<String>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
    Json(request): Json<crate::services::personal_state::SetLikeRequest>,
) -> Result<Json<crate::services::personal_state::LikeState>, StatusCode> {
    path_permission::authorize_archive_access(&pool, &auth, &archive_id).await?;
    crate::services::personal_state::set_liked(&pool, &auth.user_id, &archive_id, &request)
        .await
        .map(Json)
        .map_err(|error| match error {
            crate::services::personal_state::SetLikeError::Conflict => StatusCode::CONFLICT,
            error => {
                tracing::error!(%error, "like mutation failed");
                StatusCode::INTERNAL_SERVER_ERROR
            }
        })
}

pub async fn get_archive_page(
    State(pool): State<Pool<Sqlite>>,
    Path((id, page)): Path<(String, u32)>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
    axum::extract::Extension(archive_cache): axum::extract::Extension<Arc<ArchiveCacheService>>,
) -> Result<Response<Body>, StatusCode> {
    tracing::info!("Requesting page {} of archive {}", page, id);

    if page == 0 {
        tracing::warn!("Invalid page number 0 requested for archive {}", id);
        return Err(StatusCode::BAD_REQUEST);
    }

    let archive_path = path_permission::authorize_archive_access(&pool, &auth, &id).await?;

    // 使用缓存服务获取页面
    match archive_cache.get_page(&id, &archive_path, page).await {
        Ok(cached_page) => {
            let mut response_builder = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, cached_page.content_type)
                .header(header::ETAG, format!("\"{}\"", id));

            // 只有当数据不为空时才设置缓存
            if !cached_page.data.is_empty() {
                response_builder =
                    response_builder.header(header::CACHE_CONTROL, "public, max-age=3600");
            } else {
                // 数据为空时，不设置缓存或设置不缓存
                response_builder = response_builder
                    .header(header::CACHE_CONTROL, "no-cache, no-store, must-revalidate");
                tracing::warn!(
                    "Page {} of archive {} returned empty data, not caching",
                    page,
                    id
                );
            }

            let response = response_builder
                .body(Body::from(cached_page.data))
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

            Ok(response)
        }
        Err(e) => {
            tracing::error!("Failed to get page {} from archive {}: {}", page, id, e);

            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// 构建图片响应的辅助函数，消除重复的响应构建代码
fn build_image_response(
    data: Vec<u8>,
    content_type: &str,
    max_age: u32,
) -> Result<Response<Body>, StatusCode> {
    let cache_control = if !data.is_empty() {
        format!("public, max-age={}", max_age)
    } else {
        "no-cache, no-store, must-revalidate".to_string()
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, content_type)
        .header(header::CACHE_CONTROL, cache_control)
        .body(Body::from(data))
        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
}

// 获取漫画封面缩略图
pub async fn get_archive_thumbnail(
    State(pool): State<Pool<Sqlite>>,
    Path(id): Path<String>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
) -> Result<Response<Body>, StatusCode> {
    tracing::info!("Requesting thumbnail for archive {}", id);

    let archive_path = path_permission::authorize_archive_access(&pool, &auth, &id).await?;

    // 尝试读取封面文件（统一从 cache/covers 读取）
    let cache_path = ArchiveService::get_image_cache_path(&pool).await;
    let cover_path = ArchiveService::get_cover_file_path(&cache_path, &id);

    match tokio::fs::read(&cover_path).await {
        Ok(cover_data) => {
            if cover_data.is_empty() {
                tracing::warn!("Cover for archive {} is empty, not caching", id);
            }
            build_image_response(cover_data, "image/jpeg", 86400)
        }
        Err(_) => {
            // 如果没有封面文件，先尝试重新生成
            tracing::debug!(
                "Cover file not found: {}, attempting to generate",
                cover_path.display()
            );
            let cover_quality = ArchiveService::get_cover_quality(&pool).await;

            match ArchiveService::generate_cover_file_for_archive(
                &archive_path,
                cover_path.clone(),
                cover_quality,
            )
            .await
            {
                Ok(_) => {
                    // 重新尝试读取生成的封面文件
                    match tokio::fs::read(&cover_path).await {
                        Ok(cover_data) => {
                            if cover_data.is_empty() {
                                tracing::warn!(
                                    "Generated cover for archive {} is empty, not caching",
                                    id
                                );
                            }
                            build_image_response(cover_data, "image/jpeg", 86400)
                        }
                        Err(_) => {
                            // 生成后仍然无法读取，使用占位符
                            tracing::warn!(
                                "Failed to read generated cover file: {}",
                                cover_path.display()
                            );
                            let placeholder_data =
                                ArchiveService::create_placeholder_thumbnail(&id)
                                    .await
                                    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

                            if placeholder_data.is_empty() {
                                tracing::warn!(
                                    "Placeholder thumbnail for archive {} is empty, not caching",
                                    id
                                );
                            }
                            build_image_response(placeholder_data, "image/jpeg", 60)
                        }
                    }
                }
                Err(e) => {
                    // 生成失败，使用占位符
                    tracing::warn!("Failed to generate cover file for {}: {}", archive_path, e);
                    let placeholder_data = ArchiveService::create_placeholder_thumbnail(&id)
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;

                    if placeholder_data.is_empty() {
                        tracing::warn!(
                            "Fallback placeholder thumbnail for archive {} is empty, not caching",
                            id
                        );
                    }
                    build_image_response(placeholder_data, "image/jpeg", 60)
                }
            }
        }
    }
}

/// GET /api/v1/archives/random - 获取随机漫画
#[axum::debug_handler]
pub async fn get_random_archives(
    State(pool): State<Pool<Sqlite>>,
    Query(params): Query<crate::services::RandomArchiveParams>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
) -> Result<Json<Vec<Archive>>, StatusCode> {
    if let Err(error) = params.exploration_ratio() {
        tracing::warn!(user_id = %auth.user_id, %error, "invalid random archive parameters");
        return Err(StatusCode::BAD_REQUEST);
    }
    let random_service = crate::services::RandomService::new(pool);

    match random_service
        .get_random_archives_for_user(params, &auth.user_id, &auth.role)
        .await
    {
        Ok(archives) => Ok(Json(archives)),
        Err(e) => {
            tracing::error!("Failed to get random archives: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// GET /api/v1/archives/random/session - random archives with auditable attribution session
#[axum::debug_handler]
pub async fn get_random_archive_session(
    State(pool): State<Pool<Sqlite>>,
    Query(params): Query<crate::services::RandomArchiveParams>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
) -> Result<Json<crate::services::RandomRecommendationSession>, StatusCode> {
    if params.exploration_ratio().is_err() {
        return Err(StatusCode::BAD_REQUEST);
    }
    crate::services::RandomService::new(pool)
        .get_random_archive_session_for_user(params, &auth.user_id, &auth.role)
        .await
        .map(Json)
        .map_err(|error| {
            tracing::error!(%error, "Failed to get random recommendation session");
            StatusCode::INTERNAL_SERVER_ERROR
        })
}

/// POST /api/v1/archives/random/session/:id/impressions - record cards that entered the viewport
#[derive(Debug, Deserialize)]
pub struct RecommendationImpressionsRequest {
    #[serde(default)]
    pub positions: Vec<u32>,
}

#[axum::debug_handler]
pub async fn record_random_recommendation_impressions(
    State(pool): State<Pool<Sqlite>>,
    Path(id): Path<String>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
    Json(payload): Json<RecommendationImpressionsRequest>,
) -> Result<StatusCode, StatusCode> {
    if payload.positions.len() > 200 {
        return Err(StatusCode::BAD_REQUEST);
    }
    match crate::services::RandomService::new(pool)
        .record_visible_positions(&auth.user_id, &id, &payload.positions)
        .await
    {
        Ok(Some(_)) => Ok(StatusCode::NO_CONTENT),
        Ok(None) => Err(StatusCode::NOT_FOUND),
        Err(error) => {
            tracing::error!(%error, "Failed to record random recommendation impressions");
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// GET /api/v1/archives/random/by-tag/:tag - 根据标签获取随机漫画
pub async fn get_random_archive_by_tag(
    State(pool): State<Pool<Sqlite>>,
    Path(tag): Path<String>,
) -> Result<Json<Option<Archive>>, StatusCode> {
    let random_service = crate::services::RandomService::new(pool);

    match random_service.get_random_archive_by_tag(&tag).await {
        Ok(archive) => Ok(Json(archive)),
        Err(e) => {
            tracing::error!("Failed to get random archive by tag: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// GET /api/v1/archives/random/unread - 获取随机未读漫画
#[derive(Deserialize)]
pub struct UnreadRandomQuery {
    pub count: Option<u32>,
}

pub async fn get_unread_random_archives(
    State(pool): State<Pool<Sqlite>>,
    Query(params): Query<UnreadRandomQuery>,
) -> Result<Json<Vec<Archive>>, StatusCode> {
    let random_service = crate::services::RandomService::new(pool);

    match random_service
        .get_unread_random_archives(params.count)
        .await
    {
        Ok(archives) => Ok(Json(archives)),
        Err(e) => {
            tracing::error!("Failed to get unread random archives: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// GET /api/v1/archives/random/by-date - 根据日期范围获取随机漫画
#[derive(Deserialize)]
pub struct DateRangeRandomQuery {
    pub start_date: String,
    pub end_date: String,
    pub count: Option<u32>,
}

pub async fn get_random_archives_by_date(
    State(pool): State<Pool<Sqlite>>,
    Query(params): Query<DateRangeRandomQuery>,
) -> Result<Json<Vec<Archive>>, StatusCode> {
    let random_service = crate::services::RandomService::new(pool);

    match random_service
        .get_random_archives_by_date_range(&params.start_date, &params.end_date, params.count)
        .await
    {
        Ok(archives) => Ok(Json(archives)),
        Err(e) => {
            tracing::error!("Failed to get random archives by date: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// GET /api/v1/archives/random/min-pages/:pages - 获取至少指定页数的随机漫画
pub async fn get_random_archives_with_min_pages(
    State(pool): State<Pool<Sqlite>>,
    Path(min_pages): Path<i32>,
    Query(params): Query<UnreadRandomQuery>,
) -> Result<Json<Vec<Archive>>, StatusCode> {
    let random_service = crate::services::RandomService::new(pool);

    match random_service
        .get_random_archives_with_minimum_pages(min_pages, params.count)
        .await
    {
        Ok(archives) => Ok(Json(archives)),
        Err(e) => {
            tracing::error!("Failed to get random archives with min pages: {}", e);
            Err(StatusCode::INTERNAL_SERVER_ERROR)
        }
    }
}

/// DELETE /api/v1/archives/batch-delete - 批量删除漫画
#[derive(Deserialize)]
pub struct BatchDeleteRequest {
    #[serde(alias = "archiveIds")]
    pub archive_ids: Vec<String>,
}

#[derive(Debug, Default, Deserialize)]
pub struct DeleteArchiveQuery {
    #[serde(alias = "recommendationSessionId")]
    pub recommendation_session_id: Option<String>,
    #[serde(alias = "recommendationPosition")]
    pub recommendation_position: Option<i64>,
}

pub async fn batch_delete_archives(
    State(pool): State<Pool<Sqlite>>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
    axum::extract::Extension(archive_cache): axum::extract::Extension<Arc<ArchiveCacheService>>,
    Json(request): Json<BatchDeleteRequest>,
) -> Result<StatusCode, StatusCode> {
    if request.archive_ids.is_empty() {
        return Ok(StatusCode::OK);
    }

    let mut targets = Vec::new();

    for archive_id in &request.archive_ids {
        let archive = sqlx::query!("SELECT path FROM archives WHERE id = ?", archive_id)
            .fetch_optional(&pool)
            .await
            .map_err(|e| {
                tracing::error!("Failed to query archive {}: {}", archive_id, e);
                StatusCode::INTERNAL_SERVER_ERROR
            })?;

        if let Some(archive) = archive {
            targets.push(ArchiveDeleteTarget {
                id: archive_id.clone(),
                path: archive.path,
            });
        }
    }

    let summary = ArchiveDeletionService::new(pool, archive_cache)
        .delete_targets(
            &auth.user_id,
            targets,
            "user initiated batch archive deletion",
            "archive_batch_delete",
        )
        .await
        .map_err(|e| {
            tracing::error!("Batch archive deletion failed: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?;

    tracing::info!("Batch deleted {} archives", summary.deleted);

    if summary.failed > 0 {
        return Err(StatusCode::INTERNAL_SERVER_ERROR);
    }

    Ok(StatusCode::OK)
}

#[derive(Deserialize)]
pub struct AddTagRequest {
    pub tag_id: String,
}

/// POST /api/v1/archives/:id/tags - 为存档添加标签
pub async fn add_tag_to_archive(
    State(pool): State<Pool<Sqlite>>,
    Path(archive_id): Path<String>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
    Json(request): Json<AddTagRequest>,
) -> Result<StatusCode, StatusCode> {
    tracing::info!("Adding tag {} to archive {}", request.tag_id, archive_id);

    let _archive_path =
        path_permission::authorize_archive_access(&pool, &auth, &archive_id).await?;

    // Canonical themes have their own content-analysis relation and cannot be ordinary archive
    // tags. Keep the lookup after archive authorization so this route does not leak tag state.
    if request.tag_id.starts_with("personal-") {
        return Err(StatusCode::BAD_REQUEST);
    }
    let tag_identity = sqlx::query("SELECT namespace, name FROM tags WHERE id = ?")
        .bind(&request.tag_id)
        .fetch_optional(&pool)
        .await
        .map_err(|e| {
            tracing::error!("Database error: {}", e);
            StatusCode::INTERNAL_SERVER_ERROR
        })?
        .ok_or(StatusCode::NOT_FOUND)?;
    if is_system_managed_theme_namespace(tag_identity.get("namespace"))
        || crate::services::personal_state::is_personal_content_tag(
            tag_identity.get("namespace"),
            tag_identity.get("name"),
        )
    {
        return Err(StatusCode::BAD_REQUEST);
    }

    // 添加标签关联（如果不存在）
    let result = sqlx::query!(
        "INSERT OR IGNORE INTO archive_tags (archive_id, tag_id) VALUES (?, ?)",
        archive_id,
        request.tag_id
    )
    .execute(&pool)
    .await
    .map_err(|e| {
        tracing::error!("Database error adding tag to archive: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;
    if result.rows_affected() > 0 {
        if let Err(error) = crate::services::ContentProfileService::new(pool.clone())
            .enqueue_for_tag_change(&archive_id)
            .await
        {
            tracing::warn!(
                %error,
                archive_id,
                "failed to queue content profile after manual tag addition"
            );
        }
        crate::services::recommendations::tag_cooccurrence::notify_tag_cooccurrence_rebuild();
    }

    Ok(StatusCode::OK)
}

/// DELETE /api/v1/archives/:id/tags/:tag_id - 从存档移除标签
pub async fn remove_tag_from_archive(
    State(pool): State<Pool<Sqlite>>,
    Path((archive_id, tag_id)): Path<(String, String)>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
) -> Result<StatusCode, StatusCode> {
    tracing::info!("Removing tag {} from archive {}", tag_id, archive_id);

    let _archive_path =
        path_permission::authorize_archive_access(&pool, &auth, &archive_id).await?;

    match tag_id.as_str() {
        crate::services::personal_state::NEW_TAG_ID => {
            crate::services::personal_state::clear_new(&pool, &auth.user_id, &archive_id)
                .await
                .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return Ok(StatusCode::OK);
        }
        crate::services::personal_state::LIKED_TAG_ID => {
            crate::services::personal_state::set_liked(
                &pool,
                &auth.user_id,
                &archive_id,
                &crate::services::personal_state::SetLikeRequest {
                    liked: false,
                    expected_version: None,
                },
            )
            .await
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
            return Ok(StatusCode::OK);
        }
        _ => {}
    }
    // 移除标签关联
    let result = sqlx::query!(
        "DELETE FROM archive_tags WHERE archive_id = ? AND tag_id = ?",
        archive_id,
        tag_id
    )
    .execute(&pool)
    .await
    .map_err(|e| {
        tracing::error!("Database error removing tag from archive: {}", e);
        StatusCode::INTERNAL_SERVER_ERROR
    })?;

    if result.rows_affected() == 0 {
        tracing::debug!("Tag {} already removed from archive {}", tag_id, archive_id);
    } else {
        if let Err(error) = crate::services::ContentProfileService::new(pool.clone())
            .enqueue_for_tag_change(&archive_id)
            .await
        {
            tracing::warn!(
                %error,
                archive_id,
                "failed to queue content profile after manual tag removal"
            );
        }
        crate::services::recommendations::tag_cooccurrence::notify_tag_cooccurrence_rebuild();
    }

    Ok(StatusCode::OK)
}

/// DELETE /api/v1/archives/:id - 删除单个档案
pub async fn delete_archive(
    State(pool): State<Pool<Sqlite>>,
    Path(archive_id): Path<String>,
    Query(query): Query<DeleteArchiveQuery>,
    axum::extract::Extension(auth): axum::extract::Extension<AuthInfo>,
    axum::extract::Extension(archive_cache): axum::extract::Extension<Arc<ArchiveCacheService>>,
) -> Result<StatusCode, (StatusCode, Json<serde_json::Value>)> {
    path_permission::authorize_archive_access(&pool, &auth, &archive_id)
        .await
        .map_err(|status| {
            let message = match status {
                StatusCode::FORBIDDEN => "没有删除权限",
                StatusCode::NOT_FOUND => "漫画不存在",
                _ => "删除失败，请稍后重试",
            };
            (status, Json(serde_json::json!({ "error": message })))
        })?;

    let trash_entry = TrashService::new(pool.clone())
        .move_archive_to_trash(
            &auth.user_id,
            &archive_id,
            Some("user initiated archive deletion"),
            "user",
        )
        .await
        .map_err(|error| {
            let io_error = error.downcast_ref::<std::io::Error>();
            tracing::error!(
                %archive_id,
                error = %format!("{error:#}"),
                io_error_kind = ?io_error.map(std::io::Error::kind),
                os_error = ?io_error.and_then(std::io::Error::raw_os_error),
                "Failed to move archive to trash"
            );
            archive_deletion_error_response(&error)
        })?;

    archive_cache.clear_archive_cache(&archive_id).await;

    if let Err(error) = CurationService::new(pool.clone())
        .record_manual_delete_feedback_with_context(
            &auth.user_id,
            &archive_id,
            &trash_entry.id,
            Some("user initiated archive deletion"),
            "user",
            query.recommendation_session_id.as_deref(),
            query.recommendation_position,
        )
        .await
    {
        tracing::warn!(
            "Failed to record delete disposition for archive {}: {}",
            archive_id,
            error
        );
    }

    tracing::info!("Deleted archive: {}", archive_id);
    Ok(StatusCode::NO_CONTENT)
}

fn archive_deletion_error_response(error: &anyhow::Error) -> (StatusCode, Json<serde_json::Value>) {
    let (status, message) = if error.to_string().starts_with("archive not found:") {
        (StatusCode::NOT_FOUND, "漫画不存在")
    } else {
        let message = match error
            .downcast_ref::<std::io::Error>()
            .map(std::io::Error::kind)
        {
            Some(std::io::ErrorKind::PermissionDenied) => "删除失败，服务器没有文件操作权限",
            Some(std::io::ErrorKind::NotFound) => "删除失败，漫画文件不存在",
            _ => "删除失败，请稍后重试",
        };
        (StatusCode::INTERNAL_SERVER_ERROR, message)
    };
    (status, Json(serde_json::json!({ "error": message })))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    #[test]
    fn archive_deletion_errors_return_safe_messages() {
        for (error, expected_status, expected_message) in [
            (
                anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                    .context("failed to move archive /private/book.zip to trash /private/.otamoryx-trash/entry.zip"),
                StatusCode::INTERNAL_SERVER_ERROR,
                "删除失败，服务器没有文件操作权限",
            ),
            (
                anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::NotFound))
                    .context("failed to move archive /private/book.zip to trash /private/.otamoryx-trash/entry.zip"),
                StatusCode::INTERNAL_SERVER_ERROR,
                "删除失败，漫画文件不存在",
            ),
            (
                anyhow::anyhow!("database failure for /private/book.zip"),
                StatusCode::INTERNAL_SERVER_ERROR,
                "删除失败，请稍后重试",
            ),
            (
                anyhow::anyhow!("archive not found: archive-1"),
                StatusCode::NOT_FOUND,
                "漫画不存在",
            ),
        ] {
            let (status, Json(body)) = archive_deletion_error_response(&error);
            assert_eq!(status, expected_status);
            assert_eq!(body, serde_json::json!({ "error": expected_message }));
        }
    }

    #[tokio::test]
    async fn add_tag_to_archive_rejects_canonical_theme_tags() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("create sqlite pool");
        for statement in [
            "CREATE TABLE archives (id TEXT PRIMARY KEY, path TEXT NOT NULL)",
            "CREATE TABLE tags (id TEXT PRIMARY KEY, name TEXT NOT NULL, namespace TEXT NOT NULL)",
            "CREATE TABLE archive_tags (archive_id TEXT NOT NULL, tag_id TEXT NOT NULL, PRIMARY KEY (archive_id, tag_id))",
        ] {
            sqlx::query(statement)
                .execute(&pool)
                .await
                .expect("create archive tag test schema");
        }
        sqlx::query("INSERT INTO archives (id, path) VALUES ('archive-1', '/tmp/archive.cbz')")
            .execute(&pool)
            .await
            .expect("insert archive");
        sqlx::query(
            "INSERT INTO tags (id, name, namespace) VALUES ('theme-1', 'Space Opera', 'theme')",
        )
        .execute(&pool)
        .await
        .expect("insert theme tag");

        let result = add_tag_to_archive(
            State(pool.clone()),
            Path("archive-1".to_string()),
            axum::extract::Extension(AuthInfo {
                user_id: "admin".to_string(),
                role: "admin".to_string(),
            }),
            Json(AddTagRequest {
                tag_id: "theme-1".to_string(),
            }),
        )
        .await;

        assert_eq!(result, Err(StatusCode::BAD_REQUEST));
        let relation_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM archive_tags")
            .fetch_one(&pool)
            .await
            .expect("count archive tag relations");
        assert_eq!(relation_count, 0);
    }

    #[tokio::test]
    async fn manual_tag_changes_enqueue_content_profile_refresh() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("create sqlite pool");
        crate::database::run_sqlite_migrations(&pool)
            .await
            .expect("run archive tag migrations");
        sqlx::query(
            "INSERT INTO archives (id, title, path, file_hash, file_size, page_count)
             VALUES ('archive-1', 'Archive 1', '/tmp/archive.cbz', 'hash-1', 1, 1)",
        )
        .execute(&pool)
        .await
        .expect("insert archive");
        sqlx::query("INSERT INTO tags (id, name, namespace) VALUES ('tag-1', 'Sample', 'general')")
            .execute(&pool)
            .await
            .expect("insert ordinary tag");
        let auth = axum::extract::Extension(AuthInfo {
            user_id: "admin".to_string(),
            role: "admin".to_string(),
        });

        let added = add_tag_to_archive(
            State(pool.clone()),
            Path("archive-1".to_string()),
            auth.clone(),
            Json(AddTagRequest {
                tag_id: "tag-1".to_string(),
            }),
        )
        .await;
        assert_eq!(added, Ok(StatusCode::OK));
        let queued: (String, String, String) = sqlx::query_as(
            "SELECT status, trigger_source, content_fingerprint
             FROM content_profile_jobs WHERE archive_id = 'archive-1'",
        )
        .fetch_one(&pool)
        .await
        .expect("manual add should queue a profile job");
        assert_eq!(
            queued,
            (
                "pending".to_string(),
                "tag_change".to_string(),
                "hash-1".to_string()
            )
        );

        sqlx::query("DELETE FROM content_profile_jobs WHERE archive_id = 'archive-1'")
            .execute(&pool)
            .await
            .expect("clear profile job before remove assertion");
        let removed = remove_tag_from_archive(
            State(pool.clone()),
            Path(("archive-1".to_string(), "tag-1".to_string())),
            auth,
        )
        .await;
        assert_eq!(removed, Ok(StatusCode::OK));
        let queued_after_remove: (String, String) = sqlx::query_as(
            "SELECT status, trigger_source
             FROM content_profile_jobs WHERE archive_id = 'archive-1'",
        )
        .fetch_one(&pool)
        .await
        .expect("manual remove should queue a profile job");
        assert_eq!(
            queued_after_remove,
            ("pending".to_string(), "tag_change".to_string())
        );
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM archive_tags")
                .fetch_one(&pool)
                .await
                .expect("count archive tag relations"),
            0
        );
    }
}
