//! Integration tests for cubrid-pool.
//!
//! Requires a running CUBRID instance. Set CUBRID_DSN environment variable.
//! Example: CUBRID_DSN=cubrid://dba:@localhost:33000/testdb

use cubrid_pool::{AsyncPool, Error, PoolConfig, SyncPool};
use cubrid_protocol::value::Value;

fn get_dsn() -> String {
    // Exiting here would end the whole test binary successfully with nothing run.
    std::env::var("CUBRID_DSN").expect("CUBRID_DSN is required for live pool tests")
}

// ─── Sync Pool Tests ─────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_create_and_status() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(5).min_idle(2);
    let pool = SyncPool::new(config).unwrap();
    let status = pool.status();
    assert_eq!(status.max_size, 5);
    assert_eq!(status.idle_count, 2);
    assert_eq!(status.active_count, 0);
    assert!(!status.closed);
    pool.close();
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_get_and_return() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = SyncPool::new(config).unwrap();

    // Get a connection — should move from idle to active
    {
        let mut conn = pool.get().unwrap();
        let status = pool.status();
        assert_eq!(status.active_count, 1);

        // Use the connection
        let rows = conn.query("SELECT 1 + 1 AS result", &[]).unwrap();
        assert_eq!(rows.len(), 1);
    }
    // Connection returned to pool
    let status = pool.status();
    assert_eq!(status.active_count, 0);
    assert!(status.idle_count >= 1);

    pool.close();
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_multiple_connections() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = SyncPool::new(config).unwrap();

    let conn1 = pool.get().unwrap();
    let conn2 = pool.get().unwrap();
    let status = pool.status();
    assert_eq!(status.active_count, 2);

    drop(conn1);
    drop(conn2);

    let status = pool.status();
    assert_eq!(status.active_count, 0);
    assert!(status.idle_count >= 2);

    pool.close();
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_exhausted() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(2).min_idle(0);
    let pool = SyncPool::new(config).unwrap();

    let _conn1 = pool.get().unwrap();
    let _conn2 = pool.get().unwrap();

    // Third get should fail
    let result = pool.get();
    match result {
        Err(Error::PoolExhausted { max }) => assert_eq!(max, 2),
        Err(e) => panic!("expected PoolExhausted, got: {e}"),
        Ok(_) => panic!("expected error, got Ok"),
    }

    pool.close();
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_close_rejects_new_gets() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = SyncPool::new(config).unwrap();
    pool.close();

    let result = pool.get();
    match result {
        Err(Error::PoolClosed) => {}
        Err(e) => panic!("expected PoolClosed, got: {e}"),
        Ok(_) => panic!("expected error, got Ok"),
    }
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_query_with_params() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = SyncPool::new(config).unwrap();

    let mut conn = pool.get().unwrap();

    // Create table
    conn.execute(
        "CREATE TABLE IF NOT EXISTS pool_test_sync (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))",
        &[],
    )
    .unwrap();

    // Insert
    conn.execute(
        "INSERT INTO pool_test_sync (name) VALUES (?)",
        &[Value::from("pool_sync")],
    )
    .unwrap();

    // Query
    let rows = conn
        .query(
            "SELECT name FROM pool_test_sync WHERE name = ?",
            &[Value::from("pool_sync")],
        )
        .unwrap();
    assert!(!rows.is_empty());

    // Cleanup
    conn.execute("DROP TABLE IF EXISTS pool_test_sync", &[])
        .unwrap();
    drop(conn);
    pool.close();
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_connection_reuse() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(1).min_idle(1);
    let pool = SyncPool::new(config).unwrap();

    // Use connection, return it, get it again — should reuse
    {
        let mut conn = pool.get().unwrap();
        conn.query("SELECT 1", &[]).unwrap();
    }
    {
        let mut conn = pool.get().unwrap();
        conn.query("SELECT 2", &[]).unwrap();
    }

    let status = pool.status();
    assert_eq!(status.idle_count, 1);
    assert_eq!(status.active_count, 0);

    pool.close();
}

// ─── Async Pool Tests ────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_create_and_status() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(5).min_idle(2);
    let pool = AsyncPool::new(config).await.unwrap();
    let status = pool.status().await;
    assert_eq!(status.max_size, 5);
    assert_eq!(status.idle_count, 2);
    assert_eq!(status.active_count, 0);
    assert!(!status.closed);
    pool.close().await;
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_get_and_return() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = AsyncPool::new(config).await.unwrap();

    {
        let mut conn = pool.get().await.unwrap();
        let status = pool.status().await;
        assert_eq!(status.active_count, 1);

        let rows = conn.query("SELECT 1 + 1 AS result", &[]).await.unwrap();
        assert_eq!(rows.len(), 1);
    }

    // Small delay for drop to propagate
    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let status = pool.status().await;
    assert_eq!(status.active_count, 0);
    assert!(status.idle_count >= 1);

    pool.close().await;
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_multiple_connections() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = AsyncPool::new(config).await.unwrap();

    let conn1 = pool.get().await.unwrap();
    let conn2 = pool.get().await.unwrap();
    let status = pool.status().await;
    assert_eq!(status.active_count, 2);

    drop(conn1);
    drop(conn2);

    tokio::time::sleep(std::time::Duration::from_millis(50)).await;

    let status = pool.status().await;
    assert_eq!(status.active_count, 0);

    pool.close().await;
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_exhausted() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(2).min_idle(0);
    let pool = AsyncPool::new(config).await.unwrap();

    let _conn1 = pool.get().await.unwrap();
    let _conn2 = pool.get().await.unwrap();

    let result = pool.get().await;
    match result {
        Err(Error::PoolExhausted { max }) => assert_eq!(max, 2),
        Err(e) => panic!("expected PoolExhausted, got: {e}"),
        Ok(_) => panic!("expected error, got Ok"),
    }

    pool.close().await;
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_close_rejects_new_gets() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = AsyncPool::new(config).await.unwrap();
    pool.close().await;

    let result = pool.get().await;
    match result {
        Err(Error::PoolClosed) => {}
        Err(e) => panic!("expected PoolClosed, got: {e}"),
        Ok(_) => panic!("expected error, got Ok"),
    }
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_query_with_params() {
    let dsn = get_dsn();
    let config = PoolConfig::new(&dsn).max_size(3).min_idle(1);
    let pool = AsyncPool::new(config).await.unwrap();

    let mut conn = pool.get().await.unwrap();

    conn.execute(
        "CREATE TABLE IF NOT EXISTS pool_test_async (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))",
        &[],
    )
    .await
    .unwrap();

    conn.execute(
        "INSERT INTO pool_test_async (name) VALUES (?)",
        &[Value::from("pool_async")],
    )
    .await
    .unwrap();

    let rows = conn
        .query(
            "SELECT name FROM pool_test_async WHERE name = ?",
            &[Value::from("pool_async")],
        )
        .await
        .unwrap();
    assert!(!rows.is_empty());

    conn.execute("DROP TABLE IF EXISTS pool_test_async", &[])
        .await
        .unwrap();
    drop(conn);
    pool.close().await;
}

// ─── Session isolation between borrowers ─────────────────────────────────────

/// Unique table name so parallel or repeated runs never collide.
fn unique_table(tag: &str) -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("pool_iso_{tag}_{}_{nanos}", std::process::id())
}

fn count_rows(client: &mut cubrid_client::Client, table: &str) -> i64 {
    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .unwrap();
    match &result.rows[0][0] {
        Value::Int(v) => i64::from(*v),
        Value::Long(v) => *v,
        other => panic!("unexpected COUNT type: {other:?}"),
    }
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_does_not_leak_open_transaction() {
    let dsn = get_dsn();
    let table = unique_table("sync");
    let mut observer = cubrid_client::Client::connect(&dsn).unwrap();
    observer
        .execute(&format!("CREATE TABLE {table} (id INT)"), &[])
        .unwrap();

    let pool = SyncPool::new(PoolConfig::new(&dsn).max_size(1).min_idle(1)).unwrap();
    {
        let mut a = pool.get().unwrap();
        a.set_auto_commit(false);
        a.execute(&format!("INSERT INTO {table} VALUES (1)"), &[])
            .unwrap();
    } // dropped with an open transaction

    let mut b = pool.get().unwrap();
    assert!(
        b.auto_commit(),
        "borrower B must start in the baseline autocommit mode"
    );
    assert!(!b.in_transaction());
    assert_eq!(
        count_rows(&mut b, &table),
        0,
        "B inherited A's uncommitted row"
    );
    drop(b);
    assert_eq!(
        count_rows(&mut observer, &table),
        0,
        "A's uncommitted row was committed by the pool"
    );

    observer
        .execute(&format!("DROP TABLE {table}"), &[])
        .unwrap();
    pool.close();
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_takes_back_a_dropped_transaction() {
    let dsn = get_dsn();
    let table = unique_table("sync_tx");
    let mut observer = cubrid_client::Client::connect(&dsn).unwrap();
    observer
        .execute(&format!("CREATE TABLE {table} (id INT)"), &[])
        .unwrap();

    let pool = SyncPool::new(PoolConfig::new(&dsn).max_size(1).min_idle(1)).unwrap();
    {
        let mut a = pool.get().unwrap();
        let mut tx = a.transaction().unwrap();
        tx.execute(&format!("INSERT INTO {table} VALUES (1)"), &[])
            .unwrap();
    } // the transaction is dropped, then the lease
    assert_eq!(pool.status().idle_count, 1, "the session was rolled back");

    let mut b = pool.get().unwrap();
    assert!(b.auto_commit() && !b.in_transaction());
    b.execute(&format!("INSERT INTO {table} VALUES (2)"), &[])
        .unwrap();
    assert_eq!(count_rows(&mut observer, &table), 1, "only the row of B");
    drop(b);
    observer
        .execute(&format!("DROP TABLE {table}"), &[])
        .unwrap();
    pool.close();
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_does_not_leak_open_transaction() {
    let dsn = get_dsn();
    let table = unique_table("async");
    let mut observer = cubrid_tokio::Client::connect(&dsn).await.unwrap();
    observer
        .execute(&format!("CREATE TABLE {table} (id INT)"), &[])
        .await
        .unwrap();

    let pool = AsyncPool::new(PoolConfig::new(&dsn).max_size(1).min_idle(1))
        .await
        .unwrap();
    {
        let mut a = pool.get().await.unwrap();
        a.set_auto_commit(false);
        a.execute(&format!("INSERT INTO {table} VALUES (1)"), &[])
            .await
            .unwrap();
    } // dropped with an open transaction

    let count = |rows: cubrid_tokio::QueryResult| match &rows.rows[0][0] {
        Value::Int(v) => i64::from(*v),
        Value::Long(v) => *v,
        other => panic!("unexpected COUNT type: {other:?}"),
    };
    let mut b = pool.get().await.unwrap();
    assert!(
        b.auto_commit(),
        "borrower B must start in the baseline autocommit mode"
    );
    assert!(!b.in_transaction());
    let seen = count(
        b.query(&format!("SELECT COUNT(*) FROM {table}"), &[])
            .await
            .unwrap(),
    );
    assert_eq!(seen, 0, "B inherited A's uncommitted row");
    drop(b);
    let committed = count(
        observer
            .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
            .await
            .unwrap(),
    );
    assert_eq!(
        committed, 0,
        "A's uncommitted row was committed by the pool"
    );

    observer
        .execute(&format!("DROP TABLE {table}"), &[])
        .await
        .unwrap();
    pool.close().await;
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_discards_a_dropped_transaction() {
    let dsn = get_dsn();
    let table = unique_table("async_tx");
    let mut observer = cubrid_client::Client::connect(&dsn).unwrap();
    observer
        .execute(&format!("CREATE TABLE {table} (id INT)"), &[])
        .unwrap();

    let pool = AsyncPool::new(PoolConfig::new(&dsn).max_size(1).min_idle(1))
        .await
        .unwrap();
    {
        let mut a = pool.get().await.unwrap();
        let mut tx = a.transaction().unwrap();
        tx.execute(&format!("INSERT INTO {table} VALUES (1)"), &[])
            .await
            .unwrap();
    } // the transaction is dropped, then the lease
    assert_eq!(
        pool.status().await.total(),
        0,
        "the session owes a rollback"
    );

    let mut b = pool.get().await.unwrap();
    assert!(b.auto_commit() && !b.in_transaction());
    b.execute(&format!("INSERT INTO {table} VALUES (2)"), &[])
        .await
        .unwrap();
    assert_eq!(count_rows(&mut observer, &table), 1, "only the row of B");
    drop(b);
    observer
        .execute(&format!("DROP TABLE {table}"), &[])
        .unwrap();
    pool.close().await;
}

// ─── Idle connection check ───────────────────────────────────────────────────

/// A local TCP relay in front of the broker, so a test can cut the connections
/// the way a server or network drops an idle session.
struct Relay {
    dsn: String,
    sockets: std::sync::Arc<std::sync::Mutex<Vec<std::net::TcpStream>>>,
}

impl Relay {
    fn start() -> Self {
        use std::net::{Shutdown, TcpListener, TcpStream};
        let target = cubrid_client::Dsn::parse(&get_dsn()).unwrap();
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let dsn = format!(
            "cubrid://{}:{}@127.0.0.1:{}/{}",
            target.user,
            target.password,
            listener.local_addr().unwrap().port(),
            target.database
        );
        let sockets = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let accepted = std::sync::Arc::clone(&sockets);
        std::thread::spawn(move || {
            for client in listener.incoming() {
                let client = client.unwrap();
                let broker = TcpStream::connect((target.host.as_str(), target.port)).unwrap();
                for (from, to) in [(&client, &broker), (&broker, &client)] {
                    let (mut from, mut to) = (from.try_clone().unwrap(), to.try_clone().unwrap());
                    std::thread::spawn(move || {
                        let _ = std::io::copy(&mut from, &mut to);
                        let _ = to.shutdown(Shutdown::Both);
                    });
                }
                accepted.lock().unwrap().extend([client, broker]);
            }
        });
        Self { dsn, sockets }
    }

    fn cut(&self) {
        for socket in self.sockets.lock().unwrap().drain(..) {
            let _ = socket.shutdown(std::net::Shutdown::Both);
        }
    }

    fn config(&self) -> PoolConfig {
        PoolConfig::new(&self.dsn).max_size(1).min_idle(1)
    }
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sync_pool_replaces_a_dead_idle_connection() {
    let relay = Relay::start();
    let unchecked = SyncPool::new(relay.config()).unwrap();
    let checked = SyncPool::new(relay.config())
        .unwrap()
        .ping_idle_on_checkout();
    relay.cut();

    let lent_dead = unchecked.get().unwrap().query("SELECT 1", &[]);
    assert!(lent_dead.is_err(), "the cut did not kill the idle session");
    let rows = checked.get().unwrap().query("SELECT 1", &[]).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(checked.status().total(), 1);
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_pool_replaces_a_dead_idle_connection() {
    let relay = Relay::start();
    let unchecked = AsyncPool::new(relay.config()).await.unwrap();
    let checked = AsyncPool::new(relay.config())
        .await
        .unwrap()
        .ping_idle_on_checkout();
    relay.cut();

    let lent_dead = unchecked.get().await.unwrap().query("SELECT 1", &[]).await;
    assert!(lent_dead.is_err(), "the cut did not kill the idle session");
    let rows = checked
        .get()
        .await
        .unwrap()
        .query("SELECT 1", &[])
        .await
        .unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(checked.status().await.total(), 1);
}
