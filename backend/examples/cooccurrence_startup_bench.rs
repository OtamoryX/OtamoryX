use anyhow::Result;
use sqlx::{
    sqlite::{SqliteConnectOptions, SqlitePoolOptions},
    ConnectOptions, Pool, Row, Sqlite,
};
use std::collections::{BTreeSet, HashMap};
use std::ffi::{c_void, CStr};
use std::fs::{self, File};
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Instant;

#[derive(Clone, Copy)]
struct IoCounters {
    rchar: u64,
    read_bytes: u64,
}

fn process_io() -> Result<IoCounters> {
    let content = fs::read_to_string("/proc/self/io")?;
    let parse = |key: &str| -> Result<u64> {
        Ok(content
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}: ")))
            .unwrap_or("0")
            .trim()
            .parse()?)
    };
    Ok(IoCounters {
        rchar: parse("rchar")?,
        read_bytes: parse("read_bytes")?,
    })
}

async fn open_pool(path: &Path) -> Result<Pool<Sqlite>> {
    let url = format!("sqlite:{}?mode=rwc", path.display());
    let options: SqliteConnectOptions = url.parse()?;
    Ok(SqlitePoolOptions::new()
        .max_connections(1)
        .connect_with(
            options
                .pragma("cache_size", "-64000")
                .foreign_keys(true)
                .disable_statement_logging(),
        )
        .await?)
}

async fn create_fixture(path: &Path) -> Result<()> {
    let pool = open_pool(path).await?;
    sqlx::raw_sql(
        "PRAGMA journal_mode = WAL;
         PRAGMA synchronous = NORMAL;
         PRAGMA cache_size = -64000;
         CREATE TABLE tags (
             id TEXT PRIMARY KEY, name TEXT NOT NULL,
             namespace TEXT NOT NULL DEFAULT 'general', UNIQUE (name, namespace)
         );
         CREATE TABLE archives (
             id TEXT PRIMARY KEY, title TEXT NOT NULL, path TEXT NOT NULL,
             file_hash TEXT UNIQUE NOT NULL, file_size INTEGER NOT NULL,
             page_count INTEGER NOT NULL DEFAULT 0
         );
         CREATE TABLE archive_tags (
             archive_id TEXT NOT NULL REFERENCES archives(id) ON DELETE CASCADE,
             tag_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
             PRIMARY KEY (archive_id, tag_id)
         );
         CREATE INDEX idx_archive_tags_tag_id ON archive_tags(tag_id);
         CREATE TABLE recommendation_metadata_namespaces (
             namespace TEXT PRIMARY KEY, reason TEXT NOT NULL, policy_version TEXT NOT NULL
         );
         CREATE INDEX idx_recommendation_metadata_namespaces_policy
             ON recommendation_metadata_namespaces(policy_version, namespace);
         INSERT INTO recommendation_metadata_namespaces VALUES
             ('artist', 'Synthetic metadata', 'metadata-v1'),
             ('system', 'Synthetic system namespace', 'metadata-v1');
         CREATE TABLE tag_cooccurrence_edges (
             tag_a_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
             tag_b_id TEXT NOT NULL REFERENCES tags(id) ON DELETE CASCADE,
             coarchive_count INTEGER NOT NULL, tag_a_archive_count INTEGER NOT NULL,
             tag_b_archive_count INTEGER NOT NULL, jaccard REAL NOT NULL,
             relation_kind TEXT NOT NULL DEFAULT 'cooccurrence',
             algorithm_version TEXT NOT NULL, updated_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,
             PRIMARY KEY (tag_a_id, tag_b_id),
             CHECK (tag_a_id < tag_b_id), CHECK (coarchive_count >= 2),
             CHECK (tag_a_archive_count >= coarchive_count),
             CHECK (tag_b_archive_count >= coarchive_count),
             CHECK (jaccard >= 0.0 AND jaccard <= 1.0),
             CHECK (trim(relation_kind) <> ''), CHECK (trim(algorithm_version) <> '')
         );
         CREATE INDEX idx_tag_cooccurrence_edges_a ON tag_cooccurrence_edges(tag_a_id, jaccard DESC, coarchive_count DESC);
         CREATE INDEX idx_tag_cooccurrence_edges_b ON tag_cooccurrence_edges(tag_b_id, jaccard DESC, coarchive_count DESC);",
    )
    .execute(&pool)
    .await?;

    sqlx::raw_sql(include_str!(
        "../migrations/sqlite/0050_cooccurrence_source_revision.sql"
    ))
    .execute(&pool)
    .await?;

    let mut tx = pool.begin().await?;
    for tag in 0..512 {
        sqlx::query("INSERT INTO tags (id, name, namespace) VALUES (?, ?, 'general')")
            .bind(format!("tag-{tag:04}"))
            .bind(format!("Synthetic {tag}"))
            .execute(&mut *tx)
            .await?;
    }
    tx.commit().await?;

    for start in (0..2048).step_by(64) {
        let mut tx = pool.begin().await?;
        for archive in start..(start + 64) {
            let archive_id = format!("archive-{archive:05}");
            sqlx::query(
                "INSERT INTO archives (id, title, path, file_hash, file_size)
                 VALUES (?, ?, ?, ?, ?)",
            )
            .bind(&archive_id)
            .bind(&archive_id)
            .bind(format!("/synthetic/{archive_id}.cbz"))
            .bind(format!("synthetic-hash-{archive_id}"))
            .bind(1024_i64)
            .execute(&mut *tx)
            .await?;
            for offset in 0..8 {
                let tag_id = format!("tag-{:04}", (archive + offset) % 512);
                sqlx::query("INSERT INTO archive_tags (archive_id, tag_id) VALUES (?, ?)")
                    .bind(&archive_id)
                    .bind(tag_id)
                    .execute(&mut *tx)
                    .await?;
            }
        }
        tx.commit().await?;
    }
    pool.close().await;
    Ok(())
}

async fn graph_snapshot(
    pool: &Pool<Sqlite>,
) -> Result<Vec<(String, String, i64, i64, i64, f64, String, String)>> {
    let rows = sqlx::query(
        "SELECT tag_a_id, tag_b_id, coarchive_count, tag_a_archive_count,
                tag_b_archive_count, jaccard, relation_kind, algorithm_version
         FROM tag_cooccurrence_edges ORDER BY tag_a_id, tag_b_id",
    )
    .fetch_all(pool)
    .await?;
    Ok(rows
        .into_iter()
        .map(|row| {
            (
                row.get("tag_a_id"),
                row.get("tag_b_id"),
                row.get("coarchive_count"),
                row.get("tag_a_archive_count"),
                row.get("tag_b_archive_count"),
                row.get("jaccard"),
                row.get("relation_kind"),
                row.get("algorithm_version"),
            )
        })
        .collect())
}

fn prepare_files(path: &Path, cold: bool) -> Result<()> {
    let mut files = vec![path.to_owned()];
    for suffix in ["-wal", "-shm"] {
        let sidecar = PathBuf::from(format!("{}{suffix}", path.display()));
        if sidecar.exists() {
            files.push(sidecar);
        }
    }
    for file_path in files {
        if cold {
            let file = File::open(file_path)?;
            let result =
                unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
            anyhow::ensure!(
                result == 0,
                "could not evict benchmark file pages: {result}"
            );
        } else {
            let _ = fs::read(file_path)?;
        }
    }
    Ok(())
}

fn device_read_sectors(path: Option<&Path>) -> Result<Option<u64>> {
    let Some(path) = path else {
        return Ok(None);
    };
    let content = fs::read_to_string(path)?;
    let sectors = content
        .split_whitespace()
        .nth(2)
        .unwrap_or("0")
        .parse::<u64>()?;
    Ok(Some(sectors))
}

async fn cache_misses(pool: &Pool<Sqlite>, reset: bool) -> Result<i32> {
    let mut connection = pool.acquire().await?;
    let mut handle = connection.lock_handle().await?;
    let mut current = 0;
    let mut highwater = 0;
    let reset = if reset { 1 } else { 0 };
    let code = unsafe {
        libsqlite3_sys::sqlite3_db_status(
            handle.as_raw_handle().as_ptr(),
            libsqlite3_sys::SQLITE_DBSTATUS_CACHE_MISS,
            &mut current,
            &mut highwater,
            reset,
        )
    };
    anyhow::ensure!(
        code == libsqlite3_sys::SQLITE_OK,
        "SQLite cache status failed"
    );
    Ok(current)
}

unsafe extern "C" fn count_statement(
    _: u32,
    context: *mut c_void,
    _: *mut c_void,
    text: *mut c_void,
) -> i32 {
    let statement = CStr::from_ptr(text.cast()).to_bytes();
    // Trigger subprograms carry a comment prefix; count application SQL once.
    if !statement.starts_with(b"--") {
        let counter = &*(context.cast::<AtomicU64>());
        counter.fetch_add(1, Ordering::Relaxed);
    }
    0
}

// Kept identical to the unmodified startup algorithm to measure its real SQL and reads.
async fn original_rebuild(pool: &Pool<Sqlite>) -> Result<usize> {
    use otamoryx_server::services::recommendations::{namespace_policy::*, tag_cooccurrence::*};
    let metadata_namespaces = load_metadata_namespace_set(pool).await?;
    let rows = sqlx::query(
        "SELECT at.archive_id, t.id, t.namespace FROM archive_tags at JOIN tags t ON t.id = at.tag_id ORDER BY at.archive_id, t.id",
    ).fetch_all(pool).await?;
    let mut tags_by_archive: HashMap<String, BTreeSet<String>> = HashMap::new();
    for row in rows {
        let namespace: String = row.get("namespace");
        let normalized_namespace = namespace.trim().to_ascii_lowercase();
        if is_system_managed_theme_namespace(&normalized_namespace)
            || metadata_namespaces.contains(&normalized_namespace)
        {
            continue;
        }
        tags_by_archive
            .entry(row.get("archive_id"))
            .or_default()
            .insert(row.get("id"));
    }
    let mut archive_counts: HashMap<String, i64> = HashMap::new();
    let mut pair_counts: HashMap<(String, String), i64> = HashMap::new();
    for tag_ids in tags_by_archive.values() {
        let tag_ids = tag_ids.iter().cloned().collect::<Vec<_>>();
        for tag_id in &tag_ids {
            *archive_counts.entry(tag_id.clone()).or_default() += 1;
        }
        for (index, left) in tag_ids.iter().enumerate() {
            for right in tag_ids.iter().skip(index + 1) {
                *pair_counts
                    .entry((left.clone(), right.clone()))
                    .or_default() += 1;
            }
        }
    }
    let mut transaction = pool.begin().await?;
    sqlx::query("DELETE FROM tag_cooccurrence_edges WHERE relation_kind = ?")
        .bind(TAG_COOCCURRENCE_RELATION_KIND)
        .execute(&mut *transaction)
        .await?;
    let mut inserted = 0;
    for ((a, b), count) in pair_counts {
        if count < 2 {
            continue;
        }
        let ca = archive_counts.get(&a).copied().unwrap_or_default();
        let cb = archive_counts.get(&b).copied().unwrap_or_default();
        let union = ca + cb - count;
        if union <= 0 {
            continue;
        }
        sqlx::query("INSERT INTO tag_cooccurrence_edges (tag_a_id,tag_b_id,coarchive_count,tag_a_archive_count,tag_b_archive_count,jaccard,relation_kind,algorithm_version,updated_at) VALUES (?,?,?,?,?,?,?,?,CURRENT_TIMESTAMP)")
            .bind(a).bind(b).bind(count).bind(ca).bind(cb).bind(count as f64 / union as f64).bind(TAG_COOCCURRENCE_RELATION_KIND).bind(TAG_COOCCURRENCE_ALGORITHM_VERSION).execute(&mut *transaction).await?;
        inserted += 1;
    }
    transaction.commit().await?;
    Ok(inserted)
}

async fn sample(
    path: &Path,
    force_rebuild: bool,
    cold: bool,
    device_stat: Option<&Path>,
) -> Result<(usize, u128, u64, u64, u64, i32, Option<u64>)> {
    prepare_files(path, cold)?;
    let device_before = device_read_sectors(device_stat)?;
    let before = process_io()?;
    let started = Instant::now();
    let pool = open_pool(path).await?;
    cache_misses(&pool, true).await?;
    let statement_count = Box::new(AtomicU64::new(0));
    {
        let mut connection = pool.acquire().await?;
        let mut handle = connection.lock_handle().await?;
        unsafe {
            libsqlite3_sys::sqlite3_trace_v2(
                handle.as_raw_handle().as_ptr(),
                libsqlite3_sys::SQLITE_TRACE_STMT as u32,
                Some(count_statement),
                (&*statement_count as *const AtomicU64).cast_mut().cast(),
            );
        }
    }
    let edges = if force_rebuild {
        original_rebuild(&pool).await?
    } else {
        otamoryx_server::services::recommendations::cooccurrence_rebuild::refresh_tag_cooccurrence_edges(&pool)
            .await?
            .unwrap_or_default()
    };
    let elapsed = started.elapsed().as_micros();
    let misses = cache_misses(&pool, false).await?;
    let after = process_io()?;
    let device_after = device_read_sectors(device_stat)?;
    let sql_count = statement_count.load(Ordering::Relaxed);
    sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)")
        .execute(&pool)
        .await?;
    pool.close().await;
    drop(statement_count);
    Ok((
        edges,
        elapsed,
        sql_count as u64,
        after.rchar - before.rchar,
        after.read_bytes - before.read_bytes,
        misses,
        device_before
            .zip(device_after)
            .map(|(before, after)| after.saturating_sub(before)),
    ))
}

fn main() -> Result<()> {
    let root = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("otamoryx-cooccurrence-bench"));
    fs::create_dir_all(&root)?;
    let baseline = root.join("baseline.db");
    let optimized = root.join("optimized.db");
    let device_stat = std::env::args().nth(2).map(PathBuf::from);
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    runtime.block_on(async {
            for path in [&baseline, &optimized] {
                let _ = fs::remove_file(path);
                let _ = fs::remove_file(format!("{}-wal", path.display()));
                let _ = fs::remove_file(format!("{}-shm", path.display()));
                create_fixture(path).await?;
                let pool = open_pool(path).await?;
                let built = original_rebuild(&pool).await?;
                sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(&pool).await?;
                pool.close().await;
                println!("legacy_fixture_edges_built={built}");
            }

            // Compare old graph contents with the first revision-aware build in the same DB.
            let pool = open_pool(&optimized).await?;
            let before_first_startup = graph_snapshot(&pool).await?;
            let first_startup = otamoryx_server::services::recommendations::cooccurrence_rebuild::refresh_tag_cooccurrence_edges(&pool)
                .await?
                .ok_or_else(|| anyhow::anyhow!("first startup after migration must build an unverified graph"))?;
            let after_first_startup = graph_snapshot(&pool).await?;
            anyhow::ensure!(before_first_startup == after_first_startup, "first migration rebuild changed graph contents");
            let repeated_startup = otamoryx_server::services::recommendations::cooccurrence_rebuild::refresh_tag_cooccurrence_edges(&pool).await?;
            anyhow::ensure!(repeated_startup.is_none(), "unchanged repeated startup must skip the full rebuild");
            anyhow::ensure!(after_first_startup == graph_snapshot(&pool).await?, "repeated startup changed graph contents");
            println!("same_database_equivalence=true legacy_edges={} first_startup_rebuilt={} repeated_startup_skipped=true", before_first_startup.len(), first_startup);
            sqlx::query("PRAGMA wal_checkpoint(TRUNCATE)").execute(&pool).await?;
            pool.close().await;

            // Baseline graph was built by the legacy function; candidate was upgraded in place above.
            let baseline_pool = open_pool(&baseline).await?;
            let optimized_pool = open_pool(&optimized).await?;
            anyhow::ensure!(graph_snapshot(&baseline_pool).await? == graph_snapshot(&optimized_pool).await?, "baseline and candidate fixtures have different graph contents");
            baseline_pool.close().await;
            optimized_pool.close().await;
            for cold in [false, true] {
                let cache_label = if cold { "cold" } else { "warm" };
                for iteration in 1..=3 {
                    let b = sample(&baseline, true, cold, device_stat.as_deref()).await?;
                    println!("baseline cache={cache_label} iteration={iteration} edges_rewritten={} elapsed_us={} sql_statements={} sqlite_cache_misses={} process_rchar_bytes={} process_read_bytes={} device_read_bytes={}", b.0, b.1, b.2, b.5, b.3, b.4, b.6.map(|sectors| sectors * 512).map(|bytes| bytes.to_string()).unwrap_or_else(|| "unavailable".to_string()));
                    let o = sample(&optimized, false, cold, device_stat.as_deref()).await?;
                    println!("optimized cache={cache_label} iteration={iteration} edges_rewritten={} elapsed_us={} sql_statements={} sqlite_cache_misses={} process_rchar_bytes={} process_read_bytes={} device_read_bytes={}", o.0, o.1, o.2, o.5, o.3, o.4, o.6.map(|sectors| sectors * 512).map(|bytes| bytes.to_string()).unwrap_or_else(|| "unavailable".to_string()));
                }
            }
        Ok::<(), anyhow::Error>(())
    })?;
    Ok(())
}
