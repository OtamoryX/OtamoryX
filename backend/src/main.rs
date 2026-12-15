use axum::{
    http::Request,
    middleware::{self as axum_middleware, Next},
    routing::{delete, get, post, put},
    Router,
};
use database::DatabasePool;
use infrastructure::filesystem::monitor::FileMonitorService;
use plugins::application::PluginHandler;
use plugins::runtime::bootstrap::bootstrap_seed_plugins;
use services::{
    init_jwt_secret, notify_tag_cooccurrence_rebuild, spawn_content_profile_worker,
    spawn_job_worker, spawn_preference_decision_worker, spawn_preference_learning_worker,
    spawn_random_recommendation_cleanup, spawn_tag_cooccurrence_worker,
    spawn_trash_expiration_cleanup, ArchiveCacheConfig, ArchiveCacheService,
    ArchiveProcessingService, CacheStrategy,
};
use std::path::Path;
use std::sync::Arc;
use tower_http::cors::{AllowOrigin, CorsLayer};
use tracing::info;
use utils::environment;

// 应用状态结构
#[derive(Clone)]
pub struct AppState {
    pub db: DatabasePool,
    pub file_monitor: Arc<FileMonitorService>,
    pub archive_cache: Arc<ArchiveCacheService>,
}

mod config;
mod database;
mod handlers;
mod infrastructure;
mod middleware;
mod models;
mod plugins;
mod services;
mod utils;

use handlers::{
    ai, ai_tags, archives, auth, behavior, cache, categories, collections, content_analysis,
    embedding, filesystem, health, ocr, opds, preference_rules, progress, random_metrics,
    recommendation_graph, search, settings, tags, trash, users,
};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // 初始化日志
    let log_filter = environment::var("RUST_LOG").unwrap_or_else(|_| "info".to_string());
    tracing_subscriber::fmt()
        .with_target(true)
        .with_env_filter(tracing_subscriber::EnvFilter::new(log_filter))
        .init();

    // 初始化 JWT 密钥（若环境未配置则为本进程自动生成）
    let _ = init_jwt_secret();

    info!("Starting Vunori server v{}", env!("CARGO_PKG_VERSION"));

    // 初始化数据库连接池
    let database_url = environment::var("DATABASE_URL")
        .unwrap_or_else(|_| "sqlite:./data/otamoryx.db".to_string());
    let pool = database::create_database_pool(&database_url).await?;
    let sqlite_pool = get_sqlite_pool(&pool)?;
    let seeded_count = bootstrap_seed_plugins(&sqlite_pool).await?;
    info!(
        "Plugin bootstrap completed on startup: {} seed plugins ensured",
        seeded_count
    );
    services::init_ocr_manager();
    spawn_job_worker(sqlite_pool.clone());
    spawn_content_profile_worker(sqlite_pool.clone());
    spawn_preference_decision_worker(sqlite_pool.clone());
    spawn_preference_learning_worker(sqlite_pool.clone());
    spawn_trash_expiration_cleanup(sqlite_pool.clone());
    spawn_random_recommendation_cleanup(sqlite_pool.clone());
    spawn_tag_cooccurrence_worker(sqlite_pool.clone());
    // Populate the graph once after migrations so existing archives are available for recall.
    notify_tag_cooccurrence_rebuild();

    // 初始化缓存服务（从数据库读取配置）
    let cache_strategy = CacheStrategy::Balanced; // 可以从配置文件或环境变量读取
    let cache_config =
        ArchiveCacheConfig::from_strategy_with_db(cache_strategy, &sqlite_pool).await;
    let archive_cache = Arc::new(ArchiveCacheService::new(cache_config));

    // 初始化文件监控服务
    let file_monitor = Arc::new(FileMonitorService::new(
        sqlite_pool.clone(),
        archive_cache.clone(),
    ));

    // 初始化登录限流器
    let rate_limiter = Arc::new(middleware::rate_limiter::LoginRateLimiter::new());
    rate_limiter.start_cleanup_task();

    // 启动文件监控（如果启用）
    if let Ok(settings) = handlers::settings::get_current_settings(&sqlite_pool).await {
        if settings.scan_settings.realtime_monitoring {
            info!("Starting file system monitoring on startup");
            if let Err(e) = file_monitor
                .start_monitoring(&settings.comics_path, settings.scan_settings)
                .await
            {
                tracing::warn!("Failed to start file monitoring: {}", e);
            }
        }

        if settings.scan_on_startup {
            let startup_scan_path = settings.comics_path.clone();
            if Path::new(&startup_scan_path).exists() && Path::new(&startup_scan_path).is_dir() {
                info!(
                    "scan_on_startup enabled, starting background library scan: {}",
                    startup_scan_path
                );
                let scan_pool = sqlite_pool.clone();
                tokio::spawn(async move {
                    let service = ArchiveProcessingService::new(scan_pool);
                    match service.scan_directory(&startup_scan_path).await {
                        Ok(new_archives) => {
                            info!(
                                "Startup scan completed: {} new archives discovered",
                                new_archives.len()
                            );
                        }
                        Err(e) => {
                            tracing::warn!("Startup scan failed: {}", e);
                        }
                    }
                });
            } else {
                tracing::warn!(
                    "scan_on_startup is enabled but comics path is invalid: {}",
                    startup_scan_path
                );
            }
        }
    }

    // 为了简化路由，我们将继续使用pool作为State，并将file_monitor作为扩展

    // 公开路由（不需要认证）
    let open_routes = Router::new()
        // 健康检查
        .route("/health", get(health::health_check))
        // 系统初始化
        .route("/api/v1/system/status", get(auth::get_system_status))
        .route("/api/v1/system/health", get(health::system_health))
        .route("/api/v1/system/initialize", post(auth::initialize_system))
        // 认证相关
        .route("/api/v1/auth/login", post(auth::login))
        .route("/api/v1/auth/logout", post(auth::logout));

    // 需要认证的路由（普通用户权限）
    let protected_routes = Router::new()
        .route(
            "/api/v1/collections",
            get(collections::list_collections).post(collections::create_collection),
        )
        .route(
            "/api/v1/version-groups",
            get(collections::list_version_groups),
        )
        .route(
            "/api/v1/collections/reviews",
            get(collections::list_review_items),
        )
        .route(
            "/api/v1/collections/reviews/{id}",
            post(collections::apply_review),
        )
        .route(
            "/api/v1/collections/{id}",
            get(collections::get_collection).put(collections::update_collection),
        )
        .route(
            "/api/v1/collections/{id}/members",
            post(collections::add_member),
        )
        .route(
            "/api/v1/collections/members/{archive_id}",
            delete(collections::remove_member),
        )
        // 注册新用户（需要认证）
        .route("/api/v1/auth/register", post(auth::register))
        .route(
            "/api/v1/archives/{id}/thumbnail",
            get(archives::get_archive_thumbnail),
        )
        .route(
            "/api/v1/archives/random",
            get(archives::get_random_archives),
        )
        .route(
            "/api/v1/archives/random/session",
            get(archives::get_random_archive_session),
        )
        .route(
            "/api/v1/archives/random/session/{id}/impressions",
            post(archives::record_random_recommendation_impressions),
        )
        .route(
            "/api/v1/archives/{id}",
            get(archives::get_archive)
                .delete(archives::delete_archive)
                .post(ai::AIHandler::retry_archive_title_translation),
        )
        .route(
            "/api/v1/archives/{id}/like",
            put(archives::set_archive_like),
        )
        .route(
            "/api/v1/archives/{id}/content-analysis",
            get(content_analysis::get_content_analysis),
        )
        .route(
            "/api/v1/archives/{id}/ai-tags",
            post(ai_tags::enqueue_archive_tagging),
        )
        .route(
            "/api/v1/preference-rules",
            get(preference_rules::list_rules).post(preference_rules::create_rule),
        )
        .route(
            "/api/v1/preference-candidates",
            get(preference_rules::list_candidates),
        )
        .route(
            "/api/v1/preference-rules/{id}",
            put(preference_rules::update_rule),
        )
        .route(
            "/api/v1/preference-rules/{id}/enable",
            post(preference_rules::enable_rule),
        )
        .route(
            "/api/v1/preference-rules/{id}/disable",
            post(preference_rules::disable_rule),
        )
        .route(
            "/api/v1/archives/{id}/preference-evaluations",
            get(preference_rules::list_evaluations),
        )
        .route(
            "/api/v1/curation/random-metrics",
            get(random_metrics::get_random_metrics),
        )
        .route(
            "/api/v1/archives/{id}/pages/{page}",
            get(archives::get_archive_page),
        )
        .route(
            "/api/v1/archives/{id}/tags",
            post(archives::add_tag_to_archive),
        )
        .route(
            "/api/v1/archives/{id}/tags/{tag_id}",
            delete(archives::remove_tag_from_archive),
        )
        .route(
            "/api/v1/archives/{id}/categories",
            get(categories::get_archive_categories),
        )
        // 阅读进度
        .route(
            "/api/v1/archives/{id}/progress",
            get(progress::get_progress),
        )
        .route(
            "/api/v1/archives/{id}/progress",
            post(progress::update_progress),
        )
        .route("/api/v1/progress", get(progress::list_progress))
        .route("/api/v1/progress/batch", post(progress::get_batch_progress))
        .route(
            "/api/v1/behavior-events",
            get(behavior::list_behavior_events).post(behavior::record_behavior_event),
        )
        .route("/api/v1/trash", get(trash::list_trash_entries))
        .route(
            "/api/v1/trash/operations/{id}/purge",
            post(trash::purge_trash_operation),
        )
        .route(
            "/api/v1/trash/operations/{id}/restore",
            post(trash::restore_trash_operation),
        )
        .route(
            "/api/v1/trash/{id}/pages/{page}",
            get(trash::get_trash_entry_page),
        )
        .route("/api/v1/trash/{id}/purge", post(trash::purge_trash_entry))
        .route(
            "/api/v1/trash/{id}/restore",
            post(trash::restore_trash_entry),
        )
        // 搜索和标签
        .route("/api/v1/search", get(search::search_archives))
        .route("/api/v1/tags/directory", get(tags::get_tag_directory))
        .route("/api/v1/tags/{id}/graph", get(tags::get_tag_graph))
        .route("/api/v1/tags", get(tags::list_tags).post(tags::create_tag))
        // 分类管理
        .route("/api/v1/categories", get(categories::get_categories))
        .route(
            "/api/v1/categories/{id}/archives",
            get(categories::get_category_archives),
        )
        // 系统设置（只读）
        .route("/api/v1/settings", get(settings::get_settings))
        .route(
            "/api/v1/settings/title-display",
            get(ai::AIHandler::get_title_display_preference),
        )
        // 缓存状态查看
        .route("/api/v1/cache/status", get(cache::get_cache_status))
        // 用户权限查看
        .route(
            "/api/v1/users/me/permissions",
            get(users::UserHandler::get_my_permissions),
        )
        // OPDS feeds (require authentication for metadata protection)
        .route("/opds", get(opds::opds_root))
        .route("/opds/archives", get(opds::opds_archives))
        .route("/opds/search", get(opds::opds_search))
        .layer(axum_middleware::from_fn(middleware::auth::auth_middleware));

    // 需要管理员权限的路由
    let admin_routes = Router::new()
        .route(
            "/api/v1/collections/rebuild",
            post(collections::rebuild_collections),
        )
        .route(
            "/api/v1/collections/rebuild/preview",
            get(collections::preview_collection_rebuild),
        )
        .route(
            "/api/v1/collections/{id}/with-members",
            delete(collections::delete_collection_with_members),
        )
        // 用户管理（管理员专用）
        .route("/api/v1/users", get(users::UserHandler::list_users))
        .route("/api/v1/users", post(users::UserHandler::create_user))
        .route(
            "/api/v1/users/batch-delete",
            delete(users::UserHandler::batch_delete_users),
        )
        .route(
            "/api/v1/users/admins",
            get(users::UserHandler::get_admin_users),
        )
        .route("/api/v1/users/{id}", get(users::UserHandler::get_user))
        .route("/api/v1/users/{id}", put(users::UserHandler::update_user))
        .route(
            "/api/v1/users/{id}",
            delete(users::UserHandler::delete_user),
        )
        .route(
            "/api/v1/users/{id}/promote",
            put(users::UserHandler::promote_to_admin),
        )
        .route(
            "/api/v1/users/{id}/demote",
            put(users::UserHandler::demote_from_admin),
        )
        .route(
            "/api/v1/users/{id}/paths",
            get(users::UserHandler::get_user_paths),
        )
        .route(
            "/api/v1/users/{id}/paths",
            put(users::UserHandler::update_user_paths),
        )
        // 系统统计（管理员专用）
        .route(
            "/api/v1/system/stats",
            get(users::UserHandler::get_system_stats),
        )
        // 系统管理操作
        .route("/api/v1/settings", put(settings::update_settings))
        .route("/api/v1/settings/ocr", get(ocr::get_ocr_settings))
        .route("/api/v1/settings/ocr", put(ocr::update_ocr_settings))
        .route(
            "/api/v1/settings/ocr/models/{model_id}/download",
            post(ocr::download_ocr_model),
        )
        .route(
            "/api/v1/settings/ocr/models/{model_id}/activate",
            post(ocr::activate_ocr_model),
        )
        .route("/api/v1/settings/scan", post(settings::trigger_scan))
        .route(
            "/api/v1/settings/scan-settings",
            get(settings::get_scan_settings),
        )
        .route(
            "/api/v1/settings/scan-settings",
            post(settings::update_scan_settings),
        )
        .route(
            "/api/v1/archives/batch-delete",
            delete(archives::batch_delete_archives),
        )
        .route(
            "/api/v1/version-groups/{id}/keep-all",
            post(collections::keep_all_versions),
        )
        .route(
            "/api/v1/version-groups/{id}/keep-all",
            delete(collections::restore_version_group),
        )
        .route(
            "/api/v1/version-groups/{id}/cleanup",
            post(collections::cleanup_versions),
        )
        .route(
            "/api/v1/admin/preference-rules/{id}/versions/{rule_version}/stats",
            get(preference_rules::rule_version_stats),
        )
        .route(
            "/api/v1/admin/recommendations/weighted-tag-graph",
            get(recommendation_graph::get_weighted_graph_policy)
                .put(recommendation_graph::update_weighted_graph_policy),
        )
        .route(
            "/api/v1/admin/recommendations/weighted-tag-graph/status",
            get(recommendation_graph::get_weighted_graph_status),
        )
        .route(
            "/api/v1/admin/recommendations/weighted-tag-graph/edges",
            get(recommendation_graph::list_weighted_relation_edges),
        )
        .route(
            "/api/v1/admin/recommendations/weighted-tag-graph/edges/{tag_a_id}/{tag_b_id}/review",
            put(recommendation_graph::review_weighted_relation_edge),
        )
        // 分类管理（创建、修改、删除）
        .route("/api/v1/categories", post(categories::create_category))
        .route(
            "/api/v1/categories/dynamic",
            post(categories::create_dynamic_category),
        )
        .route(
            "/api/v1/categories/prune",
            delete(categories::prune_empty_categories),
        )
        .route("/api/v1/categories/{id}", put(categories::update_category))
        .route(
            "/api/v1/categories/{id}",
            delete(categories::delete_category),
        )
        .route(
            "/api/v1/categories/{id}/archives",
            post(categories::add_archives_to_category),
        )
        .route(
            "/api/v1/categories/{id}/archives",
            delete(categories::remove_archives_from_category),
        )
        .route(
            "/api/v1/categories/{id}/archives/batch-delete",
            delete(categories::batch_delete_category_archives),
        )
        .route(
            "/api/v1/categories/{id}/archives/delete-preview",
            get(categories::preview_category_archive_deletion),
        )
        // 标签管理
        .route("/api/v1/tags/prune", delete(tags::prune_unused_tags))
        .route(
            "/api/v1/tags/{id}/archives/batch-delete",
            delete(tags::batch_delete_tag_archives),
        )
        // 插件管理
        .route("/api/v1/plugins", get(PluginHandler::list_plugins))
        .route(
            "/api/v1/plugins/install",
            post(PluginHandler::install_plugin),
        )
        .route(
            "/api/v1/plugins/{id}",
            get(PluginHandler::get_plugin).delete(PluginHandler::uninstall_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/toggle",
            put(PluginHandler::toggle_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/config",
            put(PluginHandler::configure_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/config/schema",
            get(PluginHandler::get_plugin_config_schema),
        )
        .route(
            "/api/v1/plugins/{id}/execute",
            post(PluginHandler::execute_plugin),
        )
        .route(
            "/api/v1/plugins/{id}/execute/{archive_id}",
            post(PluginHandler::execute_plugin_for_archive),
        )
        .route(
            "/api/v1/plugins/ehentai-metadata/candidates/{archive_id}",
            get(PluginHandler::search_ehentai_candidates),
        )
        .route(
            "/api/v1/plugins/nhentai-metadata/candidates/{archive_id}",
            get(PluginHandler::search_nhentai_candidates),
        )
        .route(
            "/api/v1/plugins/{id}/executions",
            get(PluginHandler::list_plugin_executions),
        )
        .route(
            "/api/v1/plugin-executions",
            get(PluginHandler::list_all_plugin_executions),
        )
        // AI自动标签
        .route("/api/v1/settings/ai", get(ai::AIHandler::get_ai_settings))
        .route(
            "/api/v1/settings/ai",
            put(ai::AIHandler::update_ai_settings),
        )
        .route(
            "/api/v1/settings/ai/embedding",
            get(embedding::get_embedding_settings),
        )
        .route(
            "/api/v1/settings/ai/embedding",
            put(embedding::update_embedding_settings),
        )
        .route(
            "/api/v1/settings/ai/embedding/test",
            post(embedding::test_embedding_connection_handler),
        )
        .route(
            "/api/v1/settings/ai/test-connection",
            post(ai::AIHandler::test_ai_connection),
        )
        .route(
            "/api/v1/settings/ai/title-translation/preview",
            post(ai::AIHandler::preview_title_translation),
        )
        .route("/api/v1/ai/status", get(ai::AIHandler::get_ai_status))
        .route("/api/v1/ai/tasks", get(ai::AIHandler::list_ai_tasks))
        .route(
            "/api/v1/ai/tasks/{task_id}",
            get(ai::AIHandler::get_ai_task),
        )
        .route(
            "/api/v1/ai/content-analysis/ocr-sampling-experiment",
            post(content_analysis::enqueue_ocr_sampling_experiment),
        )
        .route(
            "/api/v1/ai/failures/summary",
            get(ai::AIHandler::get_ai_failure_summary),
        )
        .route(
            "/api/v1/ai/queues/{job_type}/control",
            put(ai::AIHandler::control_ai_task_queue),
        )
        .route(
            "/api/v1/ai/models/{profile_id}/force-continue",
            put(ai::AIHandler::force_continue_ai_model),
        )
        .route(
            "/api/v1/ai/control",
            put(ai::AIHandler::control_ai_processing),
        )
        .route(
            "/api/v1/ai/title-translations/backfill",
            post(ai::AIHandler::backfill_title_translations),
        )
        .route(
            "/api/v1/ai/tags/suggestions",
            get(ai_tags::list_pending_suggestions),
        )
        .route(
            "/api/v1/ai/tags/suggestions/{id}/review",
            post(ai_tags::review_suggestion),
        )
        .route("/api/v1/ai/tags/runs/{id}/undo", post(ai_tags::undo_run))
        .route("/api/v1/ai/tags/backfill", post(ai_tags::backfill))
        .route(
            "/api/v1/ai/tags/localizations/backfill",
            post(ai_tags::backfill_localizations),
        )
        // 缓存管理
        .route("/api/v1/cache/configure", post(cache::configure_cache))
        .route("/api/v1/cache/clear", delete(cache::clear_cache))
        .route(
            "/api/v1/cache/recommendations",
            get(cache::get_cache_recommendations),
        )
        // 文件系统浏览（管理员专用）
        .route(
            "/api/v1/filesystem/directories",
            get(filesystem::list_directories),
        );

    // Windows专用路由
    #[cfg(windows)]
    let admin_routes =
        admin_routes.route("/api/v1/filesystem/drives", get(filesystem::list_drives));

    let admin_routes = admin_routes
        .layer(axum_middleware::from_fn(
            middleware::admin::admin_middleware,
        ))
        .layer(axum_middleware::from_fn(middleware::auth::auth_middleware));

    // 合并路由
    let app = Router::new()
        .merge(open_routes)
        .merge(protected_routes)
        .merge(admin_routes)
        .with_state(get_sqlite_pool(&pool)?)
        .layer(axum_middleware::from_fn(
            move |mut req: Request<axum::body::Body>, next: Next| {
                let file_monitor = file_monitor.clone();
                let archive_cache = archive_cache.clone();
                let db_pool = pool.clone();
                let rate_limiter = rate_limiter.clone();
                async move {
                    req.extensions_mut().insert(file_monitor);
                    req.extensions_mut().insert(archive_cache);
                    req.extensions_mut().insert(db_pool);
                    req.extensions_mut().insert(rate_limiter);
                    next.run(req).await
                }
            },
        ))
        .layer({
            let origins = environment::var("CORS_ORIGINS")
                .unwrap_or_else(|_| "http://localhost:5173".to_string());
            let origins: Vec<_> = origins
                .split(',')
                .filter_map(|s| s.trim().parse().ok())
                .collect();
            CorsLayer::new()
                .allow_origin(AllowOrigin::list(origins))
                .allow_methods([
                    axum::http::Method::GET,
                    axum::http::Method::POST,
                    axum::http::Method::PUT,
                    axum::http::Method::DELETE,
                ])
                .allow_headers([
                    axum::http::header::AUTHORIZATION,
                    axum::http::header::CONTENT_TYPE,
                ])
        });

    // 启动服务器
    let bind_address =
        environment::var("BIND_ADDRESS").unwrap_or_else(|_| "0.0.0.0:8080".to_string());
    let listener = tokio::net::TcpListener::bind(&bind_address).await?;
    info!("Server running on http://{}", bind_address);

    axum::serve(listener, app).await?;

    Ok(())
}

// Helper function to extract SQLite pool for services that haven't been updated yet
fn get_sqlite_pool(
    pool: &DatabasePool,
) -> Result<sqlx::Pool<sqlx::Sqlite>, Box<dyn std::error::Error>> {
    match pool {
        DatabasePool::Sqlite(sqlite_pool) => Ok(sqlite_pool.clone()),
        DatabasePool::Postgres(_) => {
            Err("Service requires SQLite but PostgreSQL pool provided".into())
        }
    }
}
