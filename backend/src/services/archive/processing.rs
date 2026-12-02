use anyhow::{Context, Result};
use chrono::Utc;
use sqlx::{Pool, Row, Sqlite};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::Semaphore;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::infrastructure::filesystem::is_trash_path;
use crate::models::Archive;
use crate::services::archive::service::{ArchiveInfo, ArchiveService};
use crate::services::content_analysis::service::ContentAnalysisService;

pub struct ArchiveProcessingService {
    db: Pool<Sqlite>,
    archive_service: ArchiveService,
}

impl ArchiveProcessingService {
    pub fn new(db: Pool<Sqlite>) -> Self {
        Self {
            db,
            archive_service: ArchiveService::new(),
        }
    }

    pub fn get_db(&self) -> &Pool<Sqlite> {
        &self.db
    }

    pub async fn process_new_archive<P: AsRef<Path>>(&self, archive_path: P) -> Result<Archive> {
        let path = archive_path.as_ref();
        anyhow::ensure!(!is_trash_path(path), "Cannot import archives from trash");
        info!("Processing new archive: {}", path.display());

        // 检查文件格式
        debug!("Checking if format is supported for: {}", path.display());
        if !ArchiveService::is_supported_format(path) {
            warn!("Unsupported archive format: {}", path.display());
            return Err(anyhow::anyhow!(
                "Unsupported archive format: {}",
                path.display()
            ));
        }
        debug!("Archive format is supported");

        // Hash before extraction so an already indexed or already-confirmed unreadable file does
        // not pay the decompression cost on every startup scan.
        let hash_path = path.to_path_buf();
        let input_hash = tokio::task::spawn_blocking(move || {
            ArchiveService::new().calculate_file_hash(&hash_path)
        })
        .await
        .context("archive hash task panicked")??;
        if self.archive_hash_exists(&input_hash).await? {
            warn!("Archive is a duplicate, skipping: {}", path.display());
            return Err(anyhow::anyhow!("Archive is a duplicate"));
        }
        if let Some(error_kind) = self.known_scan_failure(path, &input_hash).await? {
            debug!(
                "Skipping previously unreadable archive ({}): {}",
                error_kind,
                path.display()
            );
            return Err(anyhow::anyhow!(
                "Archive is a known unreadable file: {error_kind}"
            ));
        }

        // 处理档案
        debug!("Starting archive processing...");
        let archive_info = match self
            .archive_service
            .process_archive_with_hash(path, Some(input_hash.clone()))
            .await
        {
            Ok(info) => {
                debug!(
                    "Archive processing successful - Pages: {}, Size: {} bytes, Hash: {}",
                    info.page_count, info.file_size, info.hash
                );
                if let Err(error) = self.clear_scan_failure(path).await {
                    warn!(
                        "Failed to clear scan failure for {}: {error:#}",
                        path.display()
                    );
                }
                info
            }
            Err(e) => {
                let message = format!("{e:#}");
                if let Some(error_kind) = permanent_archive_error_kind(&message) {
                    if let Err(cache_error) = self
                        .record_scan_failure(path, &input_hash, error_kind, &message)
                        .await
                    {
                        warn!(
                            "Failed to record permanent scan failure for {}: {cache_error:#}",
                            path.display()
                        );
                    }
                }
                warn!("Archive processing failed: {:?}", e);
                return Err(e).context("Failed to process archive");
            }
        };

        // 检查重复
        debug!("Checking for duplicates...");
        let is_duplicate = match self.check_for_duplicates(&archive_info).await {
            Ok(dup) => {
                debug!("Duplicate check result: {}", dup);
                dup
            }
            Err(e) => {
                warn!("Failed to check for duplicates: {:?}", e);
                return Err(e).context("Failed to check for duplicates");
            }
        };

        if is_duplicate {
            warn!("Archive is a duplicate, skipping: {}", path.display());
            return Err(anyhow::anyhow!("Archive is a duplicate"));
        }

        // 创建档案记录
        debug!("Creating archive record in database...");
        let archive = match self.create_archive_record(&archive_info).await {
            Ok(archive) => {
                debug!(
                    "Archive record created successfully with ID: {}",
                    archive.id
                );
                archive
            }
            Err(e) => {
                warn!("Failed to create archive record: {:?}", e);
                return Err(e).context("Failed to create archive record");
            }
        };

        // 使用已提取的缩略图数据生成封面文件（避免重复解压存档）
        let cache_path = ArchiveService::get_image_cache_path(&self.db).await;
        let cover_path = ArchiveService::get_cover_file_path(&cache_path, &archive.id);
        let cover_quality = ArchiveService::get_cover_quality(&self.db).await;
        if let Some(ref thumbnail_data) = archive_info.thumbnail {
            if let Err(e) = ArchiveService::save_cover_from_bytes(
                thumbnail_data,
                cover_path.clone(),
                cover_quality,
            )
            .await
            {
                warn!("Failed to save cover file for {}: {}", path.display(), e);
            }
        } else if !archive_info.images.is_empty() {
            // 如果没有缩略图但有图片数据，用第一张图片生成封面
            let mut sorted_images = archive_info.images;
            sorted_images.sort_by(|a, b| natord::compare(&a.name, &b.name));
            if let Err(e) = ArchiveService::save_cover_from_bytes(
                &sorted_images[0].data,
                cover_path,
                cover_quality,
            )
            .await
            {
                warn!("Failed to save cover file for {}: {}", path.display(), e);
            }
        }

        // 分配新标签
        debug!("Assigning 'new' tag to archive...");
        if let Err(e) = self.assign_new_tag(&archive.id).await {
            warn!("Failed to assign 'new' tag: {:?}", e);
            return Err(e).context("Failed to assign 'new' tag");
        }
        debug!("'new' tag assigned successfully");

        let auto_tagging = match crate::services::load_ai_settings(&self.db).await {
            Ok(settings) => settings.features.auto_tagging.auto_process_new_archives,
            Err(err) => {
                // Keep the historical behavior when configuration cannot be read; a failed
                // settings lookup must not silently drop processing for a newly indexed archive.
                warn!(error = %err, "Failed to load AI settings for new archive workflow");
                true
            }
        };
        if let Err(err) = ContentAnalysisService::new(self.db.clone())
            .enqueue_for_new_archive(&archive.id, auto_tagging)
            .await
        {
            warn!(
                "Failed to enqueue content workflow for archive {}: {err:#}",
                archive.id
            );
        }
        if let Err(err) = crate::services::ContentProfileService::new(self.db.clone())
            .enqueue_for_new_archive(&archive.id)
            .await
        {
            warn!(
                "Failed to enqueue deterministic content profile for archive {}: {err:#}",
                archive.id
            );
        }

        info!(
            "Successfully processed new archive: {} (ID: {})",
            archive.title, archive.id
        );
        Ok(archive)
    }

    pub async fn scan_directory<P: AsRef<Path>>(&self, directory: P) -> Result<Vec<Archive>> {
        let dir = directory.as_ref();
        info!("Scanning directory for new archives: {}", dir.display());

        // === 阶段1: 预加载 DB 已知路径 ===
        let known_rows = sqlx::query("SELECT id, path FROM archives")
            .fetch_all(&self.db)
            .await
            .context("Failed to fetch known archives")?;

        let id_by_path: HashMap<String, String> = known_rows
            .into_iter()
            .map(|r| {
                let path: String = r.get("path");
                let id: String = r.get("id");
                (path, id)
            })
            .collect();

        info!(
            "Loaded {} known archive paths from database",
            id_by_path.len()
        );

        // === 阶段2: 遍历目录，收集新文件 + 记录磁盘上存在的路径 ===
        let mut new_file_paths: Vec<PathBuf> = Vec::new();
        let mut found_paths: HashSet<String> = HashSet::new();

        for entry in walkdir::WalkDir::new(dir)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| !is_trash_path(entry.path()))
            .filter_map(|e| e.ok())
        {
            if !entry.file_type().is_file() {
                continue;
            }
            let path = entry.path();
            if !ArchiveService::is_supported_format(path) {
                continue;
            }

            let path_str = path.to_string_lossy().to_string();
            found_paths.insert(path_str.clone());

            if !id_by_path.contains_key(&path_str) {
                new_file_paths.push(path.to_path_buf());
            }
        }

        let existing_count = found_paths.len() - new_file_paths.len();
        info!(
            "Directory walk complete: {} new files to process, {} already known",
            new_file_paths.len(),
            existing_count
        );

        // === 阶段3: 并发处理新文件 ===
        let concurrency = std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4);
        info!("Processing new files with concurrency: {}", concurrency);

        let semaphore = Arc::new(Semaphore::new(concurrency));
        let mut handles = Vec::new();

        for path in new_file_paths {
            let sem = semaphore.clone();
            let db = self.db.clone();
            handles.push(tokio::spawn(async move {
                let _permit = sem.acquire().await.unwrap();
                let service = ArchiveProcessingService::new(db);
                service.process_new_archive(&path).await
            }));
        }

        let mut new_archives = Vec::new();
        for handle in handles {
            match handle.await {
                Ok(Ok(archive)) => new_archives.push(archive),
                Ok(Err(e)) => debug!("Skipped: {}", e),
                Err(e) => warn!("Task panicked: {}", e),
            }
        }

        // === 阶段4: 清理磁盘上已删除的文件（仅当前扫描目录下的） ===
        let missing_ids: Vec<String> = id_by_path
            .iter()
            .filter(|(path, _)| {
                Path::new(path).starts_with(dir) && !found_paths.contains(path.as_str())
            })
            .map(|(_, id)| id.clone())
            .collect();

        if !missing_ids.is_empty() {
            info!(
                "Removing {} missing archives from database",
                missing_ids.len()
            );
            for id in &missing_ids {
                let _ = sqlx::query("DELETE FROM archive_tags WHERE archive_id = ?")
                    .bind(id)
                    .execute(&self.db)
                    .await;
                let _ = sqlx::query("DELETE FROM archives WHERE id = ?")
                    .bind(id)
                    .execute(&self.db)
                    .await;
            }
        }

        // Rebuild once after a scan batch, never once per file. This stays fully local and
        // keeps newly imported archives visible in the collection view without AI usage.
        if !new_archives.is_empty() || !missing_ids.is_empty() {
            if let Err(err) = crate::services::collections::rebuild_collections(&self.db).await {
                warn!("Collection rebuild after scan failed: {err:#}");
            }
            crate::services::notify_tag_cooccurrence_rebuild();
        }

        info!(
            "Scan complete: {} new, {} removed, {} total on disk",
            new_archives.len(),
            missing_ids.len(),
            found_paths.len()
        );
        Ok(new_archives)
    }

    pub async fn remove_new_tag_from_archive(&self, archive_id: &str) -> Result<()> {
        debug!("Removing 'new' tag from archive: {}", archive_id);

        let new_tag_id = self.get_new_tag_id().await?;

        sqlx::query!(
            "DELETE FROM archive_tags WHERE archive_id = ? AND tag_id = ?",
            archive_id,
            new_tag_id
        )
        .execute(&self.db)
        .await
        .context("Failed to remove 'new' tag")?;

        Ok(())
    }

    pub async fn get_new_archives(&self, limit: Option<u32>) -> Result<Vec<Archive>> {
        let limit = limit.unwrap_or(50).min(100) as i64;
        let new_tag_id = self.get_new_tag_id().await?;

        let rows = sqlx::query(
            r#"
            SELECT a.id, a.title, a.subtitle, a.subtitle_language, a.path, a.file_size, COALESCE(a.page_count, 0) as page_count,
                   a.file_hash, a.created_at, a.updated_at
            FROM archives a
            INNER JOIN archive_tags at ON a.id = at.archive_id
            WHERE at.tag_id = ?
            ORDER BY a.created_at DESC
            LIMIT ?
            "#,
        )
        .bind(&new_tag_id)
        .bind(limit)
        .fetch_all(&self.db)
        .await
        .context("Failed to fetch new archives")?;

        let archives = rows
            .into_iter()
            .map(|row| {
                let id: String = row.get("id");
                let title: String = row.get("title");
                let subtitle: Option<String> = row.get("subtitle");
                let subtitle_language: Option<String> = row.get("subtitle_language");
                let path: String = row.get("path");
                let file_size: i64 = row.get("file_size");
                let page_count: i32 = row.get("page_count");
                let hash: String = row.get("file_hash");
                let created_at: chrono::DateTime<Utc> = row.get("created_at");
                let updated_at: chrono::DateTime<Utc> = row.get("updated_at");

                Archive {
                    id,
                    title,
                    subtitle,
                    subtitle_language,
                    path,
                    file_size,
                    page_count,
                    hash,
                    created_at,
                    updated_at,
                    tags: vec![],
                }
            })
            .collect();

        Ok(archives)
    }

    async fn archive_hash_exists(&self, hash: &str) -> Result<bool> {
        Ok(sqlx::query_scalar::<_, i64>(
            "SELECT EXISTS (SELECT 1 FROM archives WHERE file_hash = ?)",
        )
        .bind(hash)
        .fetch_one(&self.db)
        .await?
            != 0)
    }

    async fn known_scan_failure(&self, path: &Path, input_hash: &str) -> Result<Option<String>> {
        Ok(sqlx::query_scalar::<_, String>(
            "SELECT error_kind FROM archive_scan_failures WHERE path = ? AND input_hash = ?",
        )
        .bind(path.to_string_lossy().as_ref())
        .bind(input_hash)
        .fetch_optional(&self.db)
        .await?)
    }

    async fn record_scan_failure(
        &self,
        path: &Path,
        input_hash: &str,
        error_kind: &str,
        last_error: &str,
    ) -> Result<()> {
        sqlx::query(
            "INSERT INTO archive_scan_failures (path, input_hash, error_kind, last_error, attempted_at)
             VALUES (?, ?, ?, ?, CURRENT_TIMESTAMP)
             ON CONFLICT(path) DO UPDATE SET
                input_hash = excluded.input_hash,
                error_kind = excluded.error_kind,
                last_error = excluded.last_error,
                attempted_at = CURRENT_TIMESTAMP",
        )
        .bind(path.to_string_lossy().as_ref())
        .bind(input_hash)
        .bind(error_kind)
        .bind(last_error)
        .execute(&self.db)
        .await?;
        Ok(())
    }

    async fn clear_scan_failure(&self, path: &Path) -> Result<()> {
        sqlx::query("DELETE FROM archive_scan_failures WHERE path = ?")
            .bind(path.to_string_lossy().as_ref())
            .execute(&self.db)
            .await?;
        Ok(())
    }

    async fn check_for_duplicates(&self, archive_info: &ArchiveInfo) -> Result<bool> {
        let hash_duplicate = sqlx::query!(
            "SELECT COUNT(*) as count FROM archives WHERE file_hash = ?",
            archive_info.hash
        )
        .fetch_one(&self.db)
        .await
        .context("Failed to check for hash duplicates")?;

        if hash_duplicate.count > 0 {
            debug!("Found hash duplicate for: {}", archive_info.path.display());
            return Ok(true);
        }

        Ok(false)
    }

    async fn create_archive_record(&self, archive_info: &ArchiveInfo) -> Result<Archive> {
        let archive_id = Uuid::new_v4().to_string();
        let title = archive_info
            .path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("Unknown Archive")
            .to_string();

        let path_str = archive_info.path.to_string_lossy().to_string();
        let now = Utc::now();

        sqlx::query(
            r#"
            INSERT INTO archives (id, title, path, file_hash, file_size, page_count, created_at, updated_at)
            VALUES (?, ?, ?, ?, ?, ?, ?, ?)
            "#
        )
        .bind(&archive_id)
        .bind(&title)
        .bind(&path_str)
        .bind(&archive_info.hash)
        .bind(archive_info.file_size)
        .bind(archive_info.page_count)
        .bind(now)
        .bind(now)
        .execute(&self.db)
        .await
        .context("Failed to insert archive record")?;

        Ok(Archive {
            id: archive_id,
            title,
            subtitle: None,
            subtitle_language: None,
            path: path_str,
            file_size: archive_info.file_size,
            page_count: archive_info.page_count,
            hash: archive_info.hash.clone(),
            created_at: now,
            updated_at: now,
            tags: vec![],
        })
    }

    async fn assign_new_tag(&self, archive_id: &str) -> Result<()> {
        let new_tag_id = self.get_new_tag_id().await?;

        sqlx::query!(
            "INSERT OR IGNORE INTO archive_tags (archive_id, tag_id) VALUES (?, ?)",
            archive_id,
            new_tag_id
        )
        .execute(&self.db)
        .await
        .context("Failed to assign 'new' tag")?;

        Ok(())
    }

    async fn get_new_tag_id(&self) -> Result<String> {
        let tag = sqlx::query!("SELECT id FROM tags WHERE name = 'new' AND namespace = 'system'")
            .fetch_optional(&self.db)
            .await
            .context("Failed to fetch 'new' tag")?;

        if let Some(tag) = tag {
            Ok(tag.id.unwrap_or_default())
        } else {
            let tag_id = "new-tag-id".to_string();
            sqlx::query!(
                "INSERT INTO tags (id, name, namespace) VALUES (?, 'new', 'system')",
                tag_id
            )
            .execute(&self.db)
            .await
            .context("Failed to create 'new' tag")?;

            Ok(tag_id)
        }
    }

    pub async fn batch_process_directory<P: AsRef<Path>>(
        &self,
        directory: P,
        batch_size: usize,
    ) -> Result<u32> {
        let dir = directory.as_ref();
        info!("Starting batch processing of directory: {}", dir.display());

        let mut total_processed = 0u32;
        let mut current_batch = Vec::new();

        for entry in walkdir::WalkDir::new(dir)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| !is_trash_path(entry.path()))
            .filter_map(|e| e.ok())
        {
            if entry.file_type().is_file() {
                let path = entry.path();

                if ArchiveService::is_supported_format(path) {
                    current_batch.push(path.to_path_buf());

                    if current_batch.len() >= batch_size {
                        let processed = self.process_batch(&current_batch).await?;
                        total_processed += processed;
                        current_batch.clear();
                    }
                }
            }
        }

        if !current_batch.is_empty() {
            let processed = self.process_batch(&current_batch).await?;
            total_processed += processed;
        }

        info!(
            "Batch processing complete: {} archives processed",
            total_processed
        );
        Ok(total_processed)
    }

    async fn process_batch(&self, paths: &[PathBuf]) -> Result<u32> {
        let mut processed = 0u32;

        for path in paths {
            match self.process_new_archive(path).await {
                Ok(_) => {
                    processed += 1;
                }
                Err(e) => {
                    debug!("Failed to process {}: {}", path.display(), e);
                }
            }
        }

        Ok(processed)
    }
}

fn permanent_archive_error_kind(message: &str) -> Option<&'static str> {
    let message = message.to_ascii_lowercase();
    if message.contains("archive file is empty") {
        Some("empty_archive")
    } else if message.contains("invalid checksum")
        || message.contains("could not find eocd")
        || message.contains("invalid zip archive")
        || message.contains("corrupt archive")
    {
        Some("corrupt_archive")
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sqlx::sqlite::SqlitePoolOptions;

    async fn scan_test_pool() -> Pool<Sqlite> {
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .connect("sqlite::memory:")
            .await
            .unwrap();
        crate::database::run_sqlite_migrations(&pool).await.unwrap();
        pool
    }

    #[test]
    fn scan_walk_skips_trash_subtrees() {
        let temp = std::env::temp_dir().join(format!("otamoryx-scan-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(temp.join(".otamoryx-trash/nested")).unwrap();
        std::fs::create_dir_all(temp.join("visible/nested")).unwrap();
        std::fs::write(temp.join(".otamoryx-trash/book.cbz"), b"trash").unwrap();
        std::fs::write(
            temp.join(".otamoryx-trash/nested/book.cbz"),
            b"nested trash",
        )
        .unwrap();
        std::fs::write(temp.join("visible/book.cbz"), b"book").unwrap();
        let seen: Vec<_> = walkdir::WalkDir::new(&temp)
            .follow_links(false)
            .into_iter()
            .filter_entry(|entry| !is_trash_path(entry.path()))
            .filter_map(|entry| entry.ok())
            .filter(|entry| entry.file_type().is_file())
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(seen, ["book.cbz"]);
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[tokio::test]
    async fn scan_does_not_import_trash_and_removes_stale_library_records() {
        let pool = scan_test_pool().await;
        let temp = std::env::temp_dir().join(format!("otamoryx-scan-test-{}", Uuid::new_v4()));
        let trash = temp.join(".otamoryx-trash");
        std::fs::create_dir_all(&trash).unwrap();
        std::fs::write(trash.join("book.cbz"), b"trash").unwrap();
        std::fs::write(temp.join("invalid.cbz"), b"not an archive").unwrap();
        for (id, path) in [
            ("trash", trash.join("book.cbz")),
            ("removed", temp.join("removed.cbz")),
        ] {
            sqlx::query("INSERT INTO archives (id,title,path,file_hash,file_size,page_count) VALUES (?,?,?,?,1,1)")
                .bind(id)
                .bind(id)
                .bind(path.to_string_lossy().as_ref())
                .bind(format!("hash-{id}"))
                .execute(&pool)
                .await
                .unwrap();
        }

        let imported = ArchiveProcessingService::new(pool.clone())
            .scan_directory(&temp)
            .await
            .unwrap();
        assert!(imported.is_empty());
        let remaining: Vec<String> = sqlx::query_scalar("SELECT id FROM archives ORDER BY id")
            .fetch_all(&pool)
            .await
            .unwrap();
        assert!(remaining.is_empty());
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[tokio::test]
    async fn known_unreadable_archive_is_skipped_until_content_changes() {
        let pool = scan_test_pool().await;
        let temp = std::env::temp_dir().join(format!("otamoryx-scan-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let path = temp.join("broken.zip");
        std::fs::write(&path, b"first broken bytes").unwrap();
        let service = ArchiveProcessingService::new(pool.clone());
        let first = service.process_new_archive(&path).await.unwrap_err();
        assert!(!first.to_string().contains("known unreadable"));
        let recorded: (String, String) = sqlx::query_as(
            "SELECT input_hash, error_kind FROM archive_scan_failures WHERE path = ?",
        )
        .bind(path.to_string_lossy().as_ref())
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(recorded.1, "corrupt_archive");
        let second = service.process_new_archive(&path).await.unwrap_err();
        assert!(second.to_string().contains("known unreadable"));

        std::fs::write(&path, b"different broken bytes").unwrap();
        let changed = service.process_new_archive(&path).await.unwrap_err();
        assert!(!changed.to_string().contains("known unreadable"));
        let updated: String =
            sqlx::query_scalar("SELECT input_hash FROM archive_scan_failures WHERE path = ?")
                .bind(path.to_string_lossy().as_ref())
                .fetch_one(&pool)
                .await
                .unwrap();
        assert_ne!(updated, recorded.0);
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[tokio::test]
    async fn duplicate_hash_is_rejected_before_archive_processing() {
        let pool = scan_test_pool().await;
        let temp = std::env::temp_dir().join(format!("otamoryx-scan-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&temp).unwrap();
        let path = temp.join("duplicate.zip");
        std::fs::write(&path, b"same bytes").unwrap();
        let hash = ArchiveService::new().calculate_file_hash(&path).unwrap();
        sqlx::query(
            "INSERT INTO archives (id,title,path,file_hash,file_size,page_count)
             VALUES ('existing','Existing','/elsewhere.zip',?,1,1)",
        )
        .bind(&hash)
        .execute(&pool)
        .await
        .unwrap();
        let error = ArchiveProcessingService::new(pool.clone())
            .process_new_archive(&path)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("duplicate"));
        let failure_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM archive_scan_failures")
            .fetch_one(&pool)
            .await
            .unwrap();
        assert_eq!(failure_count, 0);
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[tokio::test]
    async fn normalized_tag_lookup_index_is_migrated() {
        let pool = scan_test_pool().await;
        let index: i64 = sqlx::query_scalar(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name='idx_tags_normalized_name_namespace'",
        )
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(index, 1);
    }

    #[test]
    fn only_known_corruption_is_cached_as_permanent() {
        assert_eq!(
            permanent_archive_error_kind("Archive file is empty"),
            Some("empty_archive")
        );
        assert_eq!(
            permanent_archive_error_kind("invalid Zip archive: Could not find EOCD"),
            Some("corrupt_archive")
        );
        assert_eq!(
            permanent_archive_error_kind("Permission denied while reading archive"),
            None
        );
    }

    #[tokio::test]
    async fn process_new_archive_rejects_trash_paths_before_reading_the_file() {
        let pool = scan_test_pool().await;
        let path = std::env::temp_dir()
            .join("otamoryx-scan-test")
            .join(".otamoryx-trash")
            .join("missing.cbz");
        let error = ArchiveProcessingService::new(pool)
            .process_new_archive(&path)
            .await
            .unwrap_err();
        assert!(error.to_string().contains("trash"));
    }
}
