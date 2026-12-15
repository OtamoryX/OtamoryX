use sqlx::{
    sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions},
    Pool, Sqlite,
};
use std::{
    ffi::{c_void, CStr},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc, Mutex,
    },
    time::Duration,
};
use vunori_server::services::recommendations::cooccurrence_rebuild::refresh_tag_cooccurrence_edges;

struct TestDatabase(PathBuf);

impl TestDatabase {
    fn new() -> Self {
        let directory =
            std::env::temp_dir().join(format!("vunori-cooccurrence-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir(&directory).unwrap();
        Self(directory)
    }

    async fn open(&self, connections: u32) -> Pool<Sqlite> {
        SqlitePoolOptions::new()
            .max_connections(connections)
            .connect_with(
                SqliteConnectOptions::new()
                    .filename(self.0.join("synthetic.db"))
                    .create_if_missing(true)
                    .journal_mode(SqliteJournalMode::Wal)
                    .foreign_keys(true)
                    .busy_timeout(Duration::from_secs(5)),
            )
            .await
            .unwrap()
    }
}

impl Drop for TestDatabase {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

async fn migrate(pool: &Pool<Sqlite>, maximum: i64) {
    let mut migrator = sqlx::migrate!("./migrations/sqlite");
    migrator.migrations = std::borrow::Cow::Owned(
        migrator
            .migrations
            .iter()
            .filter(|migration| migration.version <= maximum)
            .cloned()
            .collect(),
    );
    migrator.set_ignore_missing(true);
    let mut connection = pool.acquire().await.unwrap();
    sqlx::query("PRAGMA foreign_keys=OFF")
        .execute(&mut *connection)
        .await
        .unwrap();
    migrator.run(&mut *connection).await.unwrap();
    sqlx::query("PRAGMA foreign_keys=ON")
        .execute(&mut *connection)
        .await
        .unwrap();
}

async fn seed(pool: &Pool<Sqlite>) {
    sqlx::raw_sql(
        "INSERT INTO tags(id,name,namespace) VALUES
           ('sample-a','Sample A','general'),('sample-b','Sample B','general'),
           ('sample-c','Sample C','general');
         INSERT INTO archives(id,title,path,file_hash,file_size,page_count) VALUES
           ('sample-1','Sample one','/synthetic/one.cbz','sample-hash-1',1,1),
           ('sample-2','Sample two','/synthetic/two.cbz','sample-hash-2',1,1);
         INSERT INTO archive_tags(archive_id,tag_id) VALUES
           ('sample-1','sample-a'),('sample-1','sample-b'),
           ('sample-2','sample-a'),('sample-2','sample-b');",
    )
    .execute(pool)
    .await
    .unwrap();
}

async fn state(pool: &Pool<Sqlite>) -> (i64, i64) {
    sqlx::query_as("SELECT source_revision,built_revision FROM tag_cooccurrence_state WHERE id=1")
        .fetch_one(pool)
        .await
        .unwrap()
}

#[tokio::test]
async fn persistent_upgrade_reopen_and_older_writer_recovery() {
    let database = TestDatabase::new();
    let pool = database.open(1).await;
    migrate(&pool, 49).await;
    seed(&pool).await;
    sqlx::query(
        "INSERT INTO tag_cooccurrence_edges
         (tag_a_id,tag_b_id,coarchive_count,tag_a_archive_count,tag_b_archive_count,jaccard,algorithm_version)
         VALUES ('sample-a','sample-b',2,2,2,1.0,'tag-cooccurrence-v1')",
    )
    .execute(&pool)
    .await
    .unwrap();
    migrate(&pool, 50).await;
    assert_eq!(state(&pool).await, (0, -1));
    assert_eq!(
        refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
        Some(1)
    );
    pool.close().await;

    let pool = database.open(1).await;
    migrate(&pool, 50).await;
    assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
    sqlx::query("DELETE FROM archive_tags WHERE archive_id='sample-2' AND tag_id='sample-b'")
        .execute(&pool)
        .await
        .unwrap();
    assert_eq!(
        refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
        Some(0)
    );
    pool.close().await;

    let old_pool = database.open(1).await;
    migrate(&old_pool, 49).await;
    sqlx::query(
        "INSERT INTO archive_tags(archive_id,tag_id) VALUES
         ('sample-2','sample-b'),('sample-1','sample-c'),('sample-2','sample-c')",
    )
    .execute(&old_pool)
    .await
    .unwrap();
    let dirty = state(&old_pool).await;
    assert!(dirty.0 > dirty.1);
    old_pool.close().await;

    let pool = database.open(1).await;
    migrate(&pool, 50).await;
    assert_eq!(
        refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
        Some(3)
    );
    assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
    assert!(sqlx::query("PRAGMA foreign_key_check")
        .fetch_all(&pool)
        .await
        .unwrap()
        .is_empty());
    pool.close().await;
}

struct CommitHook {
    fired: AtomicBool,
    synchronized: AtomicBool,
    go: mpsc::Sender<()>,
    done: Mutex<mpsc::Receiver<()>>,
}

unsafe extern "C" fn mutate_before_snapshot_commit(
    _: u32,
    context: *mut c_void,
    _: *mut c_void,
    text: *mut c_void,
) -> i32 {
    let sql = CStr::from_ptr(text.cast()).to_string_lossy();
    let hook = &*context.cast::<CommitHook>();
    if sql.trim().eq_ignore_ascii_case("COMMIT") && !hook.fired.swap(true, Ordering::SeqCst) {
        // Avoid panicking across the C callback boundary; report synchronization errors afterward.
        let synchronized = hook.go.send(()).is_ok()
            && hook
                .done
                .lock()
                .ok()
                .is_some_and(|done| done.recv_timeout(Duration::from_secs(10)).is_ok());
        hook.synchronized.store(synchronized, Ordering::SeqCst);
    }
    0
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn concurrent_writer_after_snapshot_cannot_publish_stale_graph() {
    let database = TestDatabase::new();
    let pool = database.open(1).await;
    migrate(&pool, 50).await;
    seed(&pool).await;
    assert_eq!(
        refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
        Some(1)
    );
    sqlx::query("INSERT INTO archive_tags (archive_id,tag_id) VALUES ('sample-1','sample-c')")
        .execute(&pool)
        .await
        .unwrap();
    let writer_pool = database.open(1).await;
    let (go, wait) = mpsc::channel();
    let (finished, done) = mpsc::channel();
    let writer = std::thread::spawn(move || {
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
        tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap()
            .block_on(async move {
                sqlx::query(
                    "INSERT INTO archive_tags (archive_id,tag_id) VALUES ('sample-2','sample-c')",
                )
                .execute(&writer_pool)
                .await
                .unwrap();
                writer_pool.close().await;
            });
        finished.send(()).unwrap();
    });
    let hook = Box::new(CommitHook {
        fired: AtomicBool::new(false),
        synchronized: AtomicBool::new(false),
        go,
        done: Mutex::new(done),
    });
    {
        let mut connection = pool.acquire().await.unwrap();
        let mut handle = connection.lock_handle().await.unwrap();
        // The callback context remains alive until the pool is closed below.
        unsafe {
            libsqlite3_sys::sqlite3_trace_v2(
                handle.as_raw_handle().as_ptr(),
                libsqlite3_sys::SQLITE_TRACE_STMT as u32,
                Some(mutate_before_snapshot_commit),
                (&*hook as *const CommitHook).cast_mut().cast(),
            );
        }
    }
    let result = refresh_tag_cooccurrence_edges(&pool).await;
    writer.join().unwrap();
    assert!(hook.synchronized.load(Ordering::SeqCst));
    assert!(result
        .unwrap_err()
        .to_string()
        .contains("changed during graph rebuild"));
    let dirty = state(&pool).await;
    assert!(dirty.0 > dirty.1);
    assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM tag_cooccurrence_edges")
            .fetch_one(&pool)
            .await
            .unwrap(),
        1,
        "a stale snapshot must leave the previous graph intact"
    );
    assert_eq!(
        refresh_tag_cooccurrence_edges(&pool).await.unwrap(),
        Some(3)
    );
    assert_eq!(refresh_tag_cooccurrence_edges(&pool).await.unwrap(), None);
    pool.close().await;
    drop(hook);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn simultaneous_refreshes_publish_only_once() {
    let database = TestDatabase::new();
    let pool = database.open(4).await;
    migrate(&pool, 50).await;
    seed(&pool).await;
    let (left, right) = tokio::join!(
        refresh_tag_cooccurrence_edges(&pool),
        refresh_tag_cooccurrence_edges(&pool)
    );
    let mut outcomes = vec![left.unwrap(), right.unwrap()];
    outcomes.sort();
    assert_eq!(outcomes, vec![None, Some(1)]);
    let current = state(&pool).await;
    assert_eq!(current.0, current.1);
    pool.close().await;
}
