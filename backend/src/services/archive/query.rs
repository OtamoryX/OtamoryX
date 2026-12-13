use anyhow::{Context, Result};
use chrono::{DateTime, Utc};
use sqlx::{Pool, Row, Sqlite};
use std::collections::{HashMap, HashSet};
use tracing::debug;

use crate::middleware::path_permission;

/// 支持多类型的绑定值，避免数值被当作字符串绑定到 SQLite 导致字典序比较
#[derive(Debug, Clone)]
pub enum BindValue {
    String(String),
    Int(i64),
}

use crate::models::{Archive, PaginatedResponse, TagModel};

#[derive(Debug, Clone, Default)]
pub struct ArchiveFilters {
    pub query: Option<String>,
    pub tags: Option<Vec<String>>,
    pub theme_ids: Option<Vec<String>>,
    pub min_pages: Option<i32>,
    pub max_pages: Option<i32>,
    pub min_file_size: Option<i64>,
    pub max_file_size: Option<i64>,
    pub created_after: Option<String>,
    pub created_before: Option<String>,
    pub last_read_after: Option<String>,
    pub last_read_before: Option<String>,
    pub archive_ids: Option<Vec<String>>,         // 用于分类过滤
    pub exclude_archive_ids: Option<Vec<String>>, // 排除特定档案
    pub unread_only: Option<bool>,                // 只查询未读档案
    pub path_permissions: Option<Vec<String>>,
}

#[derive(Debug, Clone)]
pub struct PaginationParams {
    pub page_numb: u64,
    pub page_size: u64,
    pub sort_by: Option<String>,
    pub sort_order: Option<String>,
}

#[derive(Debug, Clone, Default)]
pub struct QueryOptions {
    pub random: bool,
    pub include_tags: bool,
    pub user_id: Option<String>, // 用于权限检查
}

/// 统一的档案查询服务，消除重复代码
pub struct ArchiveQueryService {
    db: Pool<Sqlite>,
}

#[derive(Debug, Clone)]
pub struct ArchiveDeleteTarget {
    pub id: String,
    pub path: String,
}

impl ArchiveQueryService {
    pub fn new(db: Pool<Sqlite>) -> Self {
        Self { db }
    }

    pub fn db(&self) -> &Pool<Sqlite> {
        &self.db
    }

    /// 统一的档案查询接口，支持过滤、分页、排序
    pub async fn query_archives(
        &self,
        filters: ArchiveFilters,
        pagination: PaginationParams,
        options: QueryOptions,
    ) -> Result<PaginatedResponse<Archive>> {
        let limit = pagination.page_size as i64;
        let offset = ((pagination.page_numb - 1) * pagination.page_size) as i64;

        debug!(
            "Querying archives with filters: {:?}, pagination: {:?}, options: {:?}",
            filters, pagination, options
        );

        let (where_clause, where_bind_values) = self.build_where_clause(&filters, &options)?;
        let order_clause = self.build_order_clause(&pagination, options.random);
        let (joins, join_bind_values) =
            self.get_joins(&filters, pagination.sort_by.as_deref(), &options);
        let mut bind_values = join_bind_values;
        bind_values.extend(where_bind_values);

        // 构建计数查询
        let count_query = format!(
            "SELECT COUNT(DISTINCT a.id) as total FROM archives a {} {}",
            joins, where_clause
        );

        // 构建数据查询
        let data_query = format!(
            r#"
            SELECT DISTINCT a.id, a.title, a.subtitle, a.subtitle_language, a.path, a.file_size,
                   COALESCE(a.page_count, 0) as page_count, a.file_hash, 
                   a.created_at, a.updated_at
            FROM archives a
            {}
            {}
            {}
            LIMIT ? OFFSET ?
            "#,
            joins, where_clause, order_clause
        );

        // Random selection only consumes the sampled rows. Counting every matching archive
        // (with the same joins) doubles the work and is immediately discarded by all callers.
        let total = if options.random {
            0
        } else {
            self.execute_count_query(&count_query, &bind_values).await?
        };

        // 执行数据查询
        let mut bind_values_with_pagination = bind_values;
        bind_values_with_pagination.push(BindValue::Int(limit));
        bind_values_with_pagination.push(BindValue::Int(offset));

        let mut archives = self
            .execute_data_query(&data_query, &bind_values_with_pagination)
            .await?;

        // 填充标签信息
        if options.include_tags && !archives.is_empty() {
            let archive_ids: Vec<String> = archives.iter().map(|a| a.id.clone()).collect();
            self.populate_archive_tags(&mut archives, &archive_ids)
                .await?;
            if let Some(user_id) = options.user_id.as_deref() {
                crate::services::personal_state::hydrate_archive_tags(
                    &self.db,
                    user_id,
                    &mut archives,
                )
                .await?;
            }
        }

        let has_next = offset + limit < total as i64;

        Ok(PaginatedResponse {
            data: archives,
            page_numb: pagination.page_numb,
            page_size: pagination.page_size,
            total,
            has_next,
        })
    }

    /// Resolve every archive matching the filters without pagination or tag hydration.
    pub async fn query_delete_targets(
        &self,
        filters: ArchiveFilters,
        options: QueryOptions,
    ) -> Result<Vec<ArchiveDeleteTarget>> {
        let (joins, join_bind_values) = self.get_joins(&filters, None, &options);
        let (where_clause, where_bind_values) = self.build_where_clause(&filters, &options)?;
        let mut bind_values = join_bind_values;
        bind_values.extend(where_bind_values);
        let query = format!(
            "SELECT DISTINCT a.id, a.path FROM archives a {} {}",
            joins, where_clause
        );

        let mut sqlx_query = sqlx::query(&query);
        for value in &bind_values {
            sqlx_query = match value {
                BindValue::String(value) => sqlx_query.bind(value),
                BindValue::Int(value) => sqlx_query.bind(value),
            };
        }

        let rows = sqlx_query
            .fetch_all(&self.db)
            .await
            .context("Failed to resolve archive delete targets")?;

        Ok(rows
            .into_iter()
            .map(|row| ArchiveDeleteTarget {
                id: row.get("id"),
                path: row.get("path"),
            })
            .collect())
    }

    pub async fn count_matching_archives(
        &self,
        filters: ArchiveFilters,
        options: QueryOptions,
    ) -> Result<u64> {
        let (where_clause, where_bind_values) = self.build_where_clause(&filters, &options)?;
        let (joins, join_bind_values) = self.get_joins(&filters, None, &options);
        let mut bind_values = join_bind_values;
        bind_values.extend(where_bind_values);
        let query = format!(
            "SELECT COUNT(DISTINCT a.id) as total FROM archives a {} {}",
            joins, where_clause
        );

        self.execute_count_query(&query, &bind_values).await
    }

    /// 获取单个档案及其标签
    pub async fn get_archive_with_tags(&self, archive_id: &str) -> Result<Option<Archive>> {
        let archive_opt = sqlx::query(
            r#"
            SELECT id, title, subtitle, subtitle_language, path, file_size,
                   COALESCE(page_count, 0) as page_count, file_hash, 
                   created_at, updated_at
            FROM archives 
            WHERE id = ?
            "#,
        )
        .bind(archive_id)
        .fetch_optional(&self.db)
        .await
        .context("Failed to fetch archive")?;

        if let Some(row) = archive_opt {
            let archive = Self::row_to_archive(row)?;

            // 填充标签
            let archive_ids = vec![archive.id.clone()];
            let mut archives = vec![archive];
            self.populate_archive_tags(&mut archives, &archive_ids)
                .await?;

            Ok(archives.into_iter().next())
        } else {
            Ok(None)
        }
    }

    /// 批量填充档案标签
    pub async fn populate_archive_tags(
        &self,
        archives: &mut [Archive],
        archive_ids: &[String],
    ) -> Result<()> {
        if archive_ids.is_empty() {
            return Ok(());
        }

        let ids_json = serde_json::to_string(archive_ids)?;
        let tag_rows = sqlx::query(
            r#"
            SELECT at.archive_id, t.id, t.name, t.namespace, l.name AS localized_name
            FROM archive_tags at
            INNER JOIN tags t ON at.tag_id = t.id
            LEFT JOIN tag_localizations l
              ON l.tag_id = t.id AND l.locale = 'zh-Hans' AND l.status = 'completed'
            WHERE at.archive_id IN (SELECT value FROM json_each(?))
              AND lower(trim(t.namespace)) != 'personal'
              AND NOT (lower(trim(t.namespace)) = 'system' AND lower(trim(t.name)) = 'new')
            ORDER BY t.namespace, t.name
            "#,
        )
        .bind(ids_json)
        .fetch_all(&self.db)
        .await
        .context("Failed to fetch archive tags")?;

        // 按档案ID分组标签
        let mut tags_by_archive: HashMap<String, Vec<TagModel>> = HashMap::new();
        for row in tag_rows {
            let archive_id: String = row.get("archive_id");
            let tag = TagModel {
                id: row.get::<String, _>("id"),
                name: row.get("name"),
                namespace: row.get("namespace"),
                localized_name: row.get("localized_name"),
            };
            tags_by_archive.entry(archive_id).or_default().push(tag);
        }

        // 为每个档案分配标签
        for archive in archives {
            if let Some(tags) = tags_by_archive.remove(&archive.id) {
                archive.tags = tags;
            }
        }

        Ok(())
    }

    /// 构建 WHERE 子句
    fn build_where_clause(
        &self,
        filters: &ArchiveFilters,
        options: &QueryOptions,
    ) -> Result<(String, Vec<BindValue>)> {
        let mut conditions = Vec::new();
        let mut bind_values: Vec<BindValue> = Vec::new();

        // 标题搜索
        if let Some(query) = &filters.query {
            if !query.trim().is_empty() {
                conditions.push("(a.title LIKE ? OR a.subtitle LIKE ?)".to_string());
                let title_pattern = BindValue::String(format!("%{}%", query));
                bind_values.push(title_pattern.clone());
                bind_values.push(title_pattern);
            }
        }

        // Keep the exact concatenated API identity, including colon collisions.
        // The expression index only narrows lookup; the intersection still counts tag IDs.
        if let Some(tags) = &filters.tags {
            let mut content_tags = Vec::new();
            for tag in tags.iter().collect::<HashSet<_>>() {
                if matches!(tag.as_str(), "personal:new" | "personal:liked") {
                    if let Some(user_id) = options.user_id.as_deref() {
                        let predicate = if tag == "personal:liked" {
                            "EXISTS (SELECT 1 FROM user_archive_states personal_state WHERE personal_state.archive_id = a.id AND personal_state.user_id = ? AND personal_state.liked = 1)"
                        } else {
                            "NOT EXISTS (SELECT 1 FROM user_archive_states personal_state WHERE personal_state.archive_id = a.id AND personal_state.user_id = ? AND personal_state.new_cleared = 1)"
                        };
                        conditions.push(predicate.to_string());
                        bind_values.push(BindValue::String(user_id.to_string()));
                    } else {
                        conditions.push("1 = 0".to_string());
                    }
                } else {
                    content_tags.push(tag);
                }
            }
            if !content_tags.is_empty() {
                let tag_placeholders = content_tags
                    .iter()
                    .map(|_| "?")
                    .collect::<Vec<_>>()
                    .join(",");
                conditions.push(format!(
                    "a.id IN (SELECT at.archive_id FROM archive_tags at INNER JOIN tags t ON at.tag_id = t.id WHERE (t.namespace || ':' || t.name) IN ({}) AND lower(trim(t.namespace)) != 'personal' AND NOT (lower(trim(t.namespace)) = 'system' AND lower(trim(t.name)) = 'new') GROUP BY at.archive_id HAVING COUNT(DISTINCT t.id) = {})",
                    tag_placeholders, content_tags.len()
                ));
                for tag in content_tags {
                    bind_values.push(BindValue::String(tag.clone()));
                }
            }
        }

        // Canonical theme filtering is deliberately separate from archive_tags. Only a
        // completed analysis whose fingerprint matches the current archive can match.
        if let Some(theme_ids) = &filters.theme_ids {
            if !theme_ids.is_empty() {
                let mut seen_theme_ids = HashSet::with_capacity(theme_ids.len());
                let unique_theme_ids = theme_ids
                    .iter()
                    .filter(|theme_id| seen_theme_ids.insert(*theme_id))
                    .collect::<Vec<_>>();
                let theme_placeholders = unique_theme_ids
                    .iter()
                    .map(|_| "?")
                    .collect::<Vec<_>>()
                    .join(",");
                let theme_count = unique_theme_ids.len();
                conditions.push(format!(
                    "a.id IN (SELECT current_archive.id
                     FROM archives current_archive
                     JOIN content_analyses analysis
                       ON analysis.archive_id = current_archive.id
                      AND analysis.content_fingerprint = current_archive.file_hash
                      AND analysis.status = 'completed'
                      AND analysis.canonicalization_status = 'completed'
                     JOIN content_analysis_themes themes
                       ON themes.analysis_id = analysis.id
                      AND themes.canonicalization_status = 'completed'
                     JOIN tags theme_tag
                       ON theme_tag.id = themes.theme_tag_id
                      AND lower(trim(theme_tag.namespace)) = 'theme'
                     WHERE themes.theme_tag_id IN ({})
                       AND analysis.id = (SELECT latest.id
                                          FROM content_analyses latest
                                          WHERE latest.archive_id = current_archive.id
                                            AND latest.content_fingerprint = current_archive.file_hash
                                            AND latest.status = 'completed'
                                            AND latest.canonicalization_status = 'completed'
                                          ORDER BY latest.created_at DESC, latest.id DESC
                                          LIMIT 1)
                     GROUP BY current_archive.id
                     HAVING COUNT(DISTINCT themes.theme_tag_id) = {})",
                    theme_placeholders, theme_count
                ));
                for theme_id in unique_theme_ids {
                    bind_values.push(BindValue::String(theme_id.to_string()));
                }
            }
        }

        // 档案ID过滤（用于分类）
        if let Some(archive_ids) = &filters.archive_ids {
            if !archive_ids.is_empty() {
                let id_placeholders = archive_ids
                    .iter()
                    .map(|_| "?")
                    .collect::<Vec<_>>()
                    .join(",");
                conditions.push(format!("a.id IN ({})", id_placeholders));
                for id in archive_ids {
                    bind_values.push(BindValue::String(id.clone()));
                }
            }
        }

        // 排除档案ID
        if let Some(exclude_ids) = &filters.exclude_archive_ids {
            if !exclude_ids.is_empty() {
                let id_placeholders = exclude_ids
                    .iter()
                    .map(|_| "?")
                    .collect::<Vec<_>>()
                    .join(",");
                conditions.push(format!("a.id NOT IN ({})", id_placeholders));
                for id in exclude_ids {
                    bind_values.push(BindValue::String(id.clone()));
                }
            }
        }

        if let Some(user_paths) = &filters.path_permissions {
            if let Some((condition, path_bindings)) =
                path_permission::build_path_permission_sql("a.path", user_paths)
            {
                conditions.push(condition);
                bind_values.extend(path_bindings.into_iter().map(BindValue::String));
            }
        }

        // 页数过滤（使用整数绑定）
        if let Some(min_pages) = filters.min_pages {
            conditions.push("COALESCE(a.page_count, 0) >= ?".to_string());
            bind_values.push(BindValue::Int(min_pages as i64));
        }

        if let Some(max_pages) = filters.max_pages {
            conditions.push("COALESCE(a.page_count, 0) <= ?".to_string());
            bind_values.push(BindValue::Int(max_pages as i64));
        }

        // 文件大小过滤（使用整数绑定）
        if let Some(min_size) = filters.min_file_size {
            conditions.push("a.file_size >= ?".to_string());
            bind_values.push(BindValue::Int(min_size));
        }

        if let Some(max_size) = filters.max_file_size {
            conditions.push("a.file_size <= ?".to_string());
            bind_values.push(BindValue::Int(max_size));
        }

        // 创建时间过滤 (日期字符串比较，需要处理时间部分以确保包含首尾日期)
        if let Some(created_after) = &filters.created_after {
            conditions.push("date(a.created_at) >= ?".to_string());
            bind_values.push(BindValue::String(created_after.clone()));
        }

        if let Some(created_before) = &filters.created_before {
            conditions.push("date(a.created_at) <= ?".to_string());
            bind_values.push(BindValue::String(created_before.clone()));
        }

        // 未读档案过滤
        if filters.unread_only.unwrap_or(false) {
            conditions.push("(rp.archive_id IS NULL OR rp.current_page = 0)".to_string());
        }

        if let Some(last_read_after) = &filters.last_read_after {
            conditions.push("rp.last_read_at >= ?".to_string());
            bind_values.push(BindValue::String(last_read_after.clone()));
        }

        if let Some(last_read_before) = &filters.last_read_before {
            conditions.push("rp.last_read_at <= ?".to_string());
            bind_values.push(BindValue::String(last_read_before.clone()));
        }

        let where_clause = if conditions.is_empty() {
            String::new()
        } else {
            format!("WHERE {}", conditions.join(" AND "))
        };

        Ok((where_clause, bind_values))
    }

    /// 构建 ORDER 子句
    fn build_order_clause(&self, pagination: &PaginationParams, random: bool) -> String {
        if random {
            return "ORDER BY RANDOM()".to_string();
        }

        let sort_by = pagination.sort_by.as_deref().unwrap_or("created_at");
        let sort_order = pagination.sort_order.as_deref().unwrap_or("desc");

        let valid_sort_by = match sort_by {
            "title" => "a.title",
            "fileSize" | "file_size" => "a.file_size",
            "pageCount" | "page_count" => "COALESCE(a.page_count, 0)",
            "updatedAt" | "updated_at" => "a.updated_at",
            "createdAt" | "created_at" => "a.created_at",
            "lastReadAt" | "last_read_at" => "COALESCE(rp.last_read_at, '1900-01-01 00:00:00')",
            _ => "a.created_at",
        };

        let valid_sort_order = match sort_order.to_lowercase().as_str() {
            "asc" => "ASC",
            _ => "DESC",
        };

        format!("ORDER BY {} {}", valid_sort_by, valid_sort_order)
    }

    /// 构建 JOIN 子句
    fn get_joins(
        &self,
        filters: &ArchiveFilters,
        sort_by: Option<&str>,
        options: &QueryOptions,
    ) -> (String, Vec<BindValue>) {
        let mut joins = Vec::new();
        let mut bind_values = Vec::new();

        // 注意: tags 过滤通过 IN 子查询实现，不需要在主查询中 JOIN
        // 这样避免因为一个 archive 有多个 tag 而产生重复行

        let needs_progress_join = filters.last_read_after.is_some()
            || filters.last_read_before.is_some()
            || filters.unread_only.unwrap_or(false);
        let needs_last_read_sort = matches!(sort_by, Some("lastReadAt" | "last_read_at"));

        if needs_progress_join {
            if let Some(user_id) = &options.user_id {
                joins.push(
                    "LEFT JOIN reading_progress rp ON a.id = rp.archive_id AND rp.user_id = ?"
                        .to_string(),
                );
                bind_values.push(BindValue::String(user_id.clone()));
            } else {
                joins.push("LEFT JOIN reading_progress rp ON a.id = rp.archive_id".to_string());
            }
        } else if needs_last_read_sort {
            if let Some(user_id) = &options.user_id {
                joins.push(
                    "LEFT JOIN reading_progress rp ON a.id = rp.archive_id AND rp.user_id = ?"
                        .to_string(),
                );
                bind_values.push(BindValue::String(user_id.clone()));
            } else {
                joins.push("LEFT JOIN reading_progress rp ON a.id = rp.archive_id".to_string());
            }
        }

        (joins.join(" "), bind_values)
    }

    /// 执行计数查询
    async fn execute_count_query(&self, query: &str, bind_values: &[BindValue]) -> Result<u64> {
        let mut sqlx_query = sqlx::query(query);
        for value in bind_values {
            sqlx_query = match value {
                BindValue::String(s) => sqlx_query.bind(s),
                BindValue::Int(i) => sqlx_query.bind(i),
            };
        }

        let row = sqlx_query
            .fetch_one(&self.db)
            .await
            .context("Failed to execute count query")?;

        let total: i64 = row.get("total");
        Ok(total as u64)
    }

    /// 执行数据查询
    async fn execute_data_query(
        &self,
        query: &str,
        bind_values: &[BindValue],
    ) -> Result<Vec<Archive>> {
        let mut sqlx_query = sqlx::query(query);
        for value in bind_values {
            sqlx_query = match value {
                BindValue::String(s) => sqlx_query.bind(s),
                BindValue::Int(i) => sqlx_query.bind(i),
            };
        }

        let rows = sqlx_query
            .fetch_all(&self.db)
            .await
            .context("Failed to execute data query")?;

        let mut archives = Vec::new();
        for row in rows {
            archives.push(Self::row_to_archive(row)?);
        }

        Ok(archives)
    }

    /// 将数据库行转换为 Archive 结构
    fn row_to_archive(row: sqlx::sqlite::SqliteRow) -> Result<Archive> {
        Ok(Archive {
            id: row.get::<String, _>("id"),
            title: row.get("title"),
            subtitle: row.get("subtitle"),
            subtitle_language: row.get("subtitle_language"),
            path: row.get("path"),
            file_size: row.get("file_size"),
            page_count: row.get::<i32, _>("page_count"),
            hash: row.get("file_hash"),
            created_at: {
                let dt: DateTime<Utc> = row.get("created_at");
                dt
            },
            updated_at: {
                let dt: DateTime<Utc> = row.get("updated_at");
                dt
            },
            tags: vec![], // 标签单独填充
        })
    }
}

// 便利转换函数
impl ArchiveFilters {
    pub fn from_search_request(req: &crate::models::SearchRequest) -> Self {
        Self {
            query: req.query.clone(),
            tags: req.tags.clone(),
            theme_ids: req.theme_ids.clone(),
            min_pages: req.min_pages,
            max_pages: req.max_pages,
            min_file_size: req.min_file_size,
            max_file_size: req.max_file_size,
            created_after: req.created_after.clone(),
            created_before: req.created_before.clone(),
            last_read_after: req.last_read_after.clone(),
            last_read_before: req.last_read_before.clone(),
            archive_ids: None,
            exclude_archive_ids: None,
            unread_only: None,
            path_permissions: None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::SearchRequest;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn theme_filter_pool() -> Pool<Sqlite> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("create sqlite memory pool");
        for statement in [
            "CREATE TABLE archives (id TEXT PRIMARY KEY, title TEXT NOT NULL, subtitle TEXT, subtitle_language TEXT, path TEXT NOT NULL, file_size INTEGER NOT NULL, page_count INTEGER NOT NULL, file_hash TEXT NOT NULL, created_at DATETIME NOT NULL, updated_at DATETIME NOT NULL)",
            "CREATE TABLE content_analyses (id TEXT PRIMARY KEY, archive_id TEXT NOT NULL, content_fingerprint TEXT NOT NULL, status TEXT NOT NULL, canonicalization_status TEXT NOT NULL, created_at DATETIME NOT NULL)",
            "CREATE TABLE tags (id TEXT PRIMARY KEY, name TEXT NOT NULL, namespace TEXT NOT NULL)",
            "CREATE TABLE content_analysis_themes (analysis_id TEXT NOT NULL, theme_tag_id TEXT, ordinal INTEGER NOT NULL, generated_name TEXT NOT NULL, canonicalization_status TEXT NOT NULL, PRIMARY KEY (analysis_id, ordinal))",
        ] {
            sqlx::query(statement)
                .execute(&pool)
                .await
                .expect("create theme filter schema");
        }
        pool
    }

    async fn progress_filter_pool() -> Pool<Sqlite> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("create sqlite memory pool");
        for statement in [
            "CREATE TABLE archives (id TEXT PRIMARY KEY, title TEXT NOT NULL, subtitle TEXT, subtitle_language TEXT, path TEXT NOT NULL, file_size INTEGER NOT NULL, page_count INTEGER NOT NULL, file_hash TEXT NOT NULL, created_at DATETIME NOT NULL, updated_at DATETIME NOT NULL)",
            "CREATE TABLE reading_progress (id TEXT PRIMARY KEY, user_id TEXT NOT NULL, archive_id TEXT NOT NULL, current_page INTEGER NOT NULL, total_pages INTEGER NOT NULL, progress_percentage REAL NOT NULL, last_read_at DATETIME NOT NULL)",
        ] {
            sqlx::query(statement)
                .execute(&pool)
                .await
                .expect("create progress filter schema");
        }
        sqlx::query(
            "INSERT INTO archives
             (id, title, subtitle, subtitle_language, path, file_size, page_count, file_hash, created_at, updated_at)
             VALUES
             ('archive-no-progress', 'No progress', NULL, NULL, '/no-progress.cbz', 1, 10, 'hash-no-progress', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
             ('archive-other-user', 'Other user', NULL, NULL, '/other-user.cbz', 1, 10, 'hash-other-user', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
             ('archive-current-zero', 'Current zero', NULL, NULL, '/current-zero.cbz', 1, 10, 'hash-current-zero', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
             ('archive-current-read', 'Current read', NULL, NULL, '/current-read.cbz', 1, 10, 'hash-current-read', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .expect("insert progress filter archives");
        sqlx::query(
            "INSERT INTO reading_progress
             (id, user_id, archive_id, current_page, total_pages, progress_percentage, last_read_at)
             VALUES
             ('progress-other', 'user-2', 'archive-other-user', 5, 10, 0.5, CURRENT_TIMESTAMP),
             ('progress-zero', 'user-1', 'archive-current-zero', 0, 10, 0.0, CURRENT_TIMESTAMP),
             ('progress-read', 'user-1', 'archive-current-read', 5, 10, 0.5, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .expect("insert progress filter rows");
        pool
    }

    #[tokio::test]
    async fn theme_ids_match_only_current_completed_canonical_analysis() {
        let pool = theme_filter_pool().await;
        sqlx::query(
            "INSERT INTO tags (id, name, namespace) VALUES
             ('theme-space', 'Space Opera', 'theme'),
             ('theme-adventure', 'Adventure', 'theme')",
        )
        .execute(&pool)
        .await
        .expect("insert canonical theme tags");
        sqlx::query(
            "INSERT INTO archives
             (id, title, subtitle, subtitle_language, path, file_size, page_count, file_hash, created_at, updated_at)
             VALUES
             ('archive-1', 'One', NULL, NULL, '/one.cbz', 1, 1, 'hash-1', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
             ('archive-2', 'Two', NULL, NULL, '/two.cbz', 1, 1, 'hash-2-current', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
             ('archive-3', 'Three', NULL, NULL, '/three.cbz', 1, 1, 'hash-3', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .expect("insert archives");
        sqlx::query(
            "INSERT INTO content_analyses
             (id, archive_id, content_fingerprint, status, canonicalization_status, created_at)
             VALUES
             ('analysis-current-1', 'archive-1', 'hash-1', 'completed', 'completed', '2026-01-01'),
             ('analysis-stale-2', 'archive-2', 'hash-2-old', 'completed', 'completed', '2026-01-01'),
             ('analysis-current-3', 'archive-3', 'hash-3', 'completed', 'completed', '2026-01-01'),
             ('analysis-pending-3', 'archive-3', 'hash-3', 'completed', 'pending', '2026-01-02')",
        )
        .execute(&pool)
        .await
        .expect("insert analyses");
        sqlx::query(
            "INSERT INTO content_analysis_themes
             (analysis_id, theme_tag_id, ordinal, generated_name, canonicalization_status)
             VALUES
             ('analysis-current-1', 'theme-space', 0, 'Space Opera', 'completed'),
             ('analysis-stale-2', 'theme-space', 0, 'Space Opera', 'completed'),
             ('analysis-current-3', 'theme-space', 0, 'Space Opera', 'completed'),
             ('analysis-current-3', 'theme-adventure', 1, 'Adventure', 'completed'),
             ('analysis-pending-3', 'theme-space', 0, 'Space Opera', 'completed')",
        )
        .execute(&pool)
        .await
        .expect("insert theme relations");

        let request = SearchRequest {
            query: None,
            tags: None,
            theme_ids: Some(vec!["theme-space".to_string()]),
            min_pages: None,
            max_pages: None,
            min_file_size: None,
            max_file_size: None,
            created_after: None,
            created_before: None,
            last_read_after: None,
            last_read_before: None,
            sort_by: None,
            sort_order: None,
            page_numb: Some(1),
            page_size: Some(20),
        };
        let response = ArchiveQueryService::new(pool.clone())
            .query_archives(
                ArchiveFilters::from_search_request(&request),
                PaginationParams::from_search_request(&request),
                QueryOptions {
                    random: false,
                    include_tags: false,
                    user_id: None,
                },
            )
            .await
            .expect("theme filter query should succeed");
        assert_eq!(response.total, 2);
        let mut matched_ids = response
            .data
            .iter()
            .map(|archive| archive.id.as_str())
            .collect::<Vec<_>>();
        matched_ids.sort_unstable();
        assert_eq!(matched_ids, vec!["archive-1", "archive-3"]);

        let mut intersection = request;
        intersection.theme_ids = Some(vec![
            "theme-space".to_string(),
            "theme-adventure".to_string(),
        ]);
        let response = ArchiveQueryService::new(pool)
            .query_archives(
                ArchiveFilters::from_search_request(&intersection),
                PaginationParams::from_search_request(&intersection),
                QueryOptions {
                    random: false,
                    include_tags: false,
                    user_id: None,
                },
            )
            .await
            .expect("theme intersection query should succeed");
        assert_eq!(response.total, 1);
        assert_eq!(response.data[0].id, "archive-3");
    }

    #[tokio::test]
    async fn duplicate_theme_ids_preserve_intersection_semantics() {
        let pool = theme_filter_pool().await;
        sqlx::query(
            "INSERT INTO tags (id, name, namespace) VALUES
             ('theme-space', 'Space Opera', 'theme'),
             ('theme-adventure', 'Adventure', 'theme')",
        )
        .execute(&pool)
        .await
        .expect("insert theme tags");
        sqlx::query(
            "INSERT INTO archives
             (id, title, subtitle, subtitle_language, path, file_size, page_count, file_hash, created_at, updated_at)
             VALUES
             ('archive-space', 'Space', NULL, NULL, '/space.cbz', 1, 1, 'hash-space', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP),
             ('archive-space-adventure', 'Space Adventure', NULL, NULL, '/space-adventure.cbz', 1, 1, 'hash-space-adventure', CURRENT_TIMESTAMP, CURRENT_TIMESTAMP)",
        )
        .execute(&pool)
        .await
        .expect("insert archives");
        sqlx::query(
            "INSERT INTO content_analyses
             (id, archive_id, content_fingerprint, status, canonicalization_status, created_at)
             VALUES
             ('analysis-space', 'archive-space', 'hash-space', 'completed', 'completed', '2026-01-01'),
             ('analysis-space-adventure', 'archive-space-adventure', 'hash-space-adventure', 'completed', 'completed', '2026-01-01')",
        )
        .execute(&pool)
        .await
        .expect("insert analyses");
        sqlx::query(
            "INSERT INTO content_analysis_themes
             (analysis_id, theme_tag_id, ordinal, generated_name, canonicalization_status)
             VALUES
             ('analysis-space', 'theme-space', 0, 'Space Opera', 'completed'),
             ('analysis-space-adventure', 'theme-space', 0, 'Space Opera', 'completed'),
             ('analysis-space-adventure', 'theme-adventure', 1, 'Adventure', 'completed')",
        )
        .execute(&pool)
        .await
        .expect("insert theme relations");

        let service = ArchiveQueryService::new(pool);
        let cases: &[(&[&str], &[&str])] = &[
            (
                &["theme-space", "theme-space"],
                &["archive-space", "archive-space-adventure"],
            ),
            (
                &["theme-space", "theme-space", "theme-adventure"],
                &["archive-space-adventure"],
            ),
            (&["theme-space", "theme-missing"], &[]),
        ];

        for (theme_ids, expected_ids) in cases {
            let filters = ArchiveFilters {
                theme_ids: Some(theme_ids.iter().map(|id| (*id).to_string()).collect()),
                ..ArchiveFilters::default()
            };
            let response = service
                .query_archives(
                    filters.clone(),
                    PaginationParams {
                        page_numb: 1,
                        page_size: 20,
                        sort_by: None,
                        sort_order: None,
                    },
                    QueryOptions::default(),
                )
                .await
                .expect("theme filter query should succeed");
            let mut query_ids = response
                .data
                .iter()
                .map(|archive| archive.id.as_str())
                .collect::<Vec<_>>();
            query_ids.sort_unstable();
            assert_eq!(query_ids, *expected_ids);

            assert_eq!(
                service
                    .count_matching_archives(filters.clone(), QueryOptions::default())
                    .await
                    .expect("theme filter count should succeed") as usize,
                expected_ids.len()
            );

            let mut delete_ids = service
                .query_delete_targets(filters, QueryOptions::default())
                .await
                .expect("theme filter delete target query should succeed")
                .into_iter()
                .map(|target| target.id)
                .collect::<Vec<_>>();
            delete_ids.sort_unstable();
            assert_eq!(delete_ids, *expected_ids);
        }
    }

    #[tokio::test]
    async fn exact_tag_identity_intersection_preserves_colons_count_and_data() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("create sqlite pool");
        crate::database::run_sqlite_migrations(&pool)
            .await
            .expect("create archive search schema");
        sqlx::query(
            "INSERT INTO tags (id, name, namespace) VALUES
             ('tag-first', 'one', 'genre'),
             ('tag-second', 'two:part', 'genre'),
             ('tag-colon-collision', 'part', 'genre:two'),
             ('tag-third', 'three', 'genre')",
        )
        .execute(&pool)
        .await
        .expect("insert sample tags");
        for (id, path) in [
            ("matches", "/books/matches.cbz"),
            ("missing-second", "/books/missing-second.cbz"),
            ("identity-collision", "/books/identity-collision.cbz"),
            ("hidden", "/other/hidden.cbz"),
        ] {
            sqlx::query(
                "INSERT INTO archives (id, title, path, file_hash, file_size, page_count)
                 VALUES (?, ?, ?, ?, 1, 1)",
            )
            .bind(id)
            .bind(id)
            .bind(path)
            .bind(format!("hash-{id}"))
            .execute(&pool)
            .await
            .expect("insert sample archive");
        }
        for (archive_id, tag_id) in [
            ("matches", "tag-first"),
            ("matches", "tag-second"),
            ("missing-second", "tag-first"),
            ("identity-collision", "tag-first"),
            ("identity-collision", "tag-second"),
            ("identity-collision", "tag-colon-collision"),
            ("hidden", "tag-first"),
            ("hidden", "tag-second"),
        ] {
            sqlx::query("INSERT INTO archive_tags (archive_id, tag_id) VALUES (?, ?)")
                .bind(archive_id)
                .bind(tag_id)
                .execute(&pool)
                .await
                .expect("insert sample archive tag");
        }

        let filters = ArchiveFilters {
            tags: Some(vec!["genre:one".into(), "genre:two:part".into()]),
            path_permissions: Some(vec!["/books".into()]),
            ..ArchiveFilters::default()
        };
        let service = ArchiveQueryService::new(pool);
        let response = service
            .query_archives(
                filters.clone(),
                PaginationParams {
                    page_numb: 1,
                    page_size: 20,
                    sort_by: None,
                    sort_order: None,
                },
                QueryOptions {
                    include_tags: true,
                    ..QueryOptions::default()
                },
            )
            .await
            .expect("execute exact tag intersection");
        assert_eq!(response.total, 1);
        assert_eq!(response.data.len(), 1);
        assert_eq!(response.data[0].id, "matches");
        assert_eq!(response.data[0].tags.len(), 2);
        assert_eq!(
            service
                .count_matching_archives(filters, QueryOptions::default())
                .await
                .expect("count exact tag intersection"),
            1
        );
    }

    #[tokio::test]
    async fn created_date_range_preserves_utc_day_for_mixed_formats() {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .expect("create sqlite pool");
        crate::database::run_sqlite_migrations(&pool)
            .await
            .expect("create archive date schema");
        for (id, created_at) in [
            ("plain", "2026-11-02 00:00:00"),
            ("utc", "2026-11-02T23:59:59.123Z"),
            ("offset-in", "2026-11-01T23:30:00-01:00"),
            ("offset-out", "2026-11-02T00:30:00+01:00"),
            ("next-day", "2026-11-03 00:00:00"),
        ] {
            sqlx::query(
                "INSERT INTO archives (id, title, path, file_hash, file_size, page_count, created_at)
                 VALUES (?, ?, ?, ?, 1, 1, ?)",
            )
            .bind(id)
            .bind(id)
            .bind(format!("/books/{id}.cbz"))
            .bind(format!("hash-{id}"))
            .bind(created_at)
            .execute(&pool)
            .await
            .expect("insert date sample");
        }
        let response = ArchiveQueryService::new(pool)
            .query_archives(
                ArchiveFilters {
                    created_after: Some("2026-11-02".into()),
                    created_before: Some("2026-11-02".into()),
                    ..ArchiveFilters::default()
                },
                PaginationParams {
                    page_numb: 1,
                    page_size: 20,
                    sort_by: Some("title".into()),
                    sort_order: Some("asc".into()),
                },
                QueryOptions::default(),
            )
            .await
            .expect("execute archive UTC date range");
        assert_eq!(response.total, 3);
        assert_eq!(
            response
                .data
                .iter()
                .map(|archive| archive.id.as_str())
                .collect::<Vec<_>>(),
            ["offset-in", "plain", "utc"]
        );
    }

    #[tokio::test]
    async fn progress_filters_scope_left_join_to_the_current_user() {
        let service = ArchiveQueryService::new(progress_filter_pool().await);
        let response = service
            .query_archives(
                ArchiveFilters {
                    unread_only: Some(true),
                    ..ArchiveFilters::default()
                },
                PaginationParams {
                    page_numb: 1,
                    page_size: 20,
                    sort_by: None,
                    sort_order: None,
                },
                QueryOptions {
                    random: false,
                    include_tags: false,
                    user_id: Some("user-1".to_string()),
                },
            )
            .await
            .expect("progress filter query should succeed");

        let mut archive_ids = response
            .data
            .iter()
            .map(|archive| archive.id.as_str())
            .collect::<Vec<_>>();
        archive_ids.sort_unstable();
        assert_eq!(
            archive_ids,
            vec![
                "archive-current-zero",
                "archive-no-progress",
                "archive-other-user"
            ]
        );
    }
}

impl PaginationParams {
    pub fn from_search_request(req: &crate::models::SearchRequest) -> Self {
        Self {
            page_numb: req.page_numb.unwrap_or(1),
            page_size: req.page_size.unwrap_or(20),
            sort_by: req.sort_by.clone(),
            sort_order: req.sort_order.clone(),
        }
    }

    pub fn from_random_params(count: Option<u32>) -> Self {
        Self {
            page_numb: 1,
            page_size: count.unwrap_or(20).min(100) as u64,
            sort_by: None,
            sort_order: None,
        }
    }
}

impl ArchiveFilters {
    pub fn from_random_params(
        params: &crate::services::recommendations::service::RandomArchiveParams,
    ) -> Self {
        Self {
            query: params.query.clone(),
            tags: params.tags.clone(),
            theme_ids: params.theme_ids.clone(),
            min_pages: params.min_pages,
            max_pages: params.max_pages,
            min_file_size: params.min_file_size,
            max_file_size: params.max_file_size,
            created_after: params.created_after.clone(),
            created_before: params.created_before.clone(),
            last_read_after: None,
            last_read_before: None,
            archive_ids: None,
            exclude_archive_ids: if params.exclude_new.unwrap_or(false) {
                // 这里可以预先查询 'new' 标签的档案 ID，或者在查询时处理
                None
            } else {
                None
            },
            unread_only: None,
            path_permissions: None,
        }
    }
}
