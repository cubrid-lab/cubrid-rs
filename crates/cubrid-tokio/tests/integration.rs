//! Async integration tests for cubrid-tokio.
//!
//! Requires a running CUBRID instance at localhost:33000.
//! Set `CUBRID_TEST_URL` to override the default DSN.
//!
//! Run with: `cargo test -p cubrid-tokio --test integration -- --ignored`

use cubrid_protocol::value::Value;
use cubrid_tokio::{Client, Error};

fn test_dsn() -> String {
    std::env::var("CUBRID_TEST_URL")
        .unwrap_or_else(|_| "cubrid://dba:@localhost:33000/testdb".to_string())
}

fn test_table(suffix: &str) -> String {
    format!("test_async_{suffix}")
}

// ─── Connection Tests ────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_connect_and_ping() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    let version = client.ping().await.expect("ping");
    assert!(!version.is_empty());
    assert!(version.chars().any(|c| c.is_ascii_digit()));
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_connect_and_close() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    assert!(!client.is_closed());
    client.close().await.expect("close");
    assert!(client.is_closed());
}

// ─── DDL/DML Tests ───────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_create_insert_query_drop() {
    let table = test_table("crud");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;

    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    let affected = client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("async_test")],
        )
        .await
        .expect("insert");
    assert_eq!(affected, 1);

    let result = client
        .query(&format!("SELECT id, name FROM {table}"), &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 1);

    match &result.rows[0][1] {
        Value::String(v) => assert_eq!(v, "async_test"),
        other => panic!("expected String, got: {other:?}"),
    }

    client
        .execute(&format!("DROP TABLE {table}"), &[])
        .await
        .expect("drop");
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_select_expression() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let result = client.query("SELECT 2 + 3", &[]).await.expect("query");
    assert_eq!(result.len(), 1);
    match &result.rows[0][0] {
        Value::Int(v) => assert_eq!(*v, 5),
        Value::Long(v) => assert_eq!(*v, 5),
        other => panic!("expected numeric 5, got: {other:?}"),
    }

    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_transaction_commit() {
    let table = test_table("tx_commit");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    client.set_auto_commit(false);
    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("committed_async")],
        )
        .await
        .expect("insert");
    client.commit().await.expect("commit");

    let result = client
        .query(&format!("SELECT name FROM {table}"), &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 1);

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_transaction_rollback() {
    let table = test_table("tx_rollback");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    // Insert with auto-commit on
    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("keep_async")],
        )
        .await
        .expect("insert keep");

    // Insert and rollback
    client.set_auto_commit(false);
    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("rollback_async")],
        )
        .await
        .expect("insert rollback");
    client.rollback().await.expect("rollback");

    client.set_auto_commit(true);
    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .await
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 1),
        Value::Int(v) => assert_eq!(*v, 1),
        other => panic!("expected numeric 1, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_null_handling() {
    let table = test_table("nulls");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::Null],
        )
        .await
        .expect("insert null");

    let result = client
        .query(&format!("SELECT name FROM {table}"), &[])
        .await
        .expect("query");
    assert!(matches!(&result.rows[0][0], Value::Null));

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_large_result_set() {
    let table = test_table("large_rs");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .await
        .expect("create");

    // Insert 150 rows
    for i in 1..=150 {
        client
            .execute(
                &format!("INSERT INTO {table} (val) VALUES (?)"),
                &[Value::Int(i)],
            )
            .await
            .expect("insert");
    }

    let result = client
        .query(&format!("SELECT * FROM {table} ORDER BY id"), &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 150);

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_multiple_connections() {
    let mut c1 = Client::connect(&test_dsn()).await.expect("connect 1");
    let mut c2 = Client::connect(&test_dsn()).await.expect("connect 2");

    let v1 = c1.ping().await.expect("ping 1");
    let v2 = c2.ping().await.expect("ping 2");
    assert_eq!(v1, v2);

    c1.close().await.expect("close 1");
    c2.close().await.expect("close 2");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_sql_error() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    let result = client
        .execute("SELECT * FROM nonexistent_table_xyz_async", &[])
        .await;
    assert!(result.is_err());
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_last_insert_id() {
    let table = test_table("last_id");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("async_id")],
        )
        .await
        .expect("insert");

    let last_id = client.last_insert_id().await.expect("last_insert_id");
    assert!(!last_id.is_empty());

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

// ─── Additional Connection Tests ────────────────────────────────────────────

#[tokio::test]
async fn test_async_connect_invalid_dsn() {
    let result = Client::connect("cubrid://dba:@192.0.2.1:33000/nonexist").await;
    assert!(result.is_err(), "should fail to connect to invalid host");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_double_close() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    client.close().await.expect("first close");
    client
        .close()
        .await
        .expect("second close should be idempotent");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_operations_after_close() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    client.close().await.expect("close");
    let result = client.execute("SELECT 1", &[]).await;
    assert!(result.is_err(), "execute after close should fail");
}

// ─── Additional DDL/DML Tests ───────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_create_and_drop_table() {
    let table = test_table("create_drop");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;

    client
        .execute(
            &format!(
                "CREATE TABLE {table} (
                    id INT AUTO_INCREMENT PRIMARY KEY,
                    name VARCHAR(100),
                    age INT
                )"
            ),
            &[],
        )
        .await
        .expect("CREATE TABLE");

    client
        .execute(&format!("DROP TABLE {table}"), &[])
        .await
        .expect("DROP TABLE");

    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_insert_multiple_and_count() {
    let table = test_table("multi_insert");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .await
        .expect("create");

    for i in 1..=10 {
        client
            .execute(
                &format!("INSERT INTO {table} (val) VALUES (?)"),
                &[Value::Int(i)],
            )
            .await
            .expect("insert");
    }

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .await
        .expect("count");
    assert_eq!(result.len(), 1);
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 10),
        Value::Int(v) => assert_eq!(*v, 10),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_update_rows() {
    let table = test_table("update");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("before")],
        )
        .await
        .expect("insert");

    let affected = client
        .execute(
            &format!("UPDATE {table} SET name = ? WHERE name = ?"),
            &[Value::from("after"), Value::from("before")],
        )
        .await
        .expect("update");
    assert_eq!(affected, 1);

    let result = client
        .query(&format!("SELECT name FROM {table}"), &[])
        .await
        .expect("query");
    match &result.rows[0][0] {
        Value::String(v) => assert_eq!(v, "after"),
        other => panic!("expected String, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_delete_rows() {
    let table = test_table("delete");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES ('a'), ('b'), ('c')"),
            &[],
        )
        .await
        .expect("insert 3");

    let affected = client
        .execute(
            &format!("DELETE FROM {table} WHERE name = ?"),
            &[Value::from("b")],
        )
        .await
        .expect("delete");
    assert_eq!(affected, 1);

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .await
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 2),
        Value::Int(v) => assert_eq!(*v, 2),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

// ─── Type Tests ──────────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_numeric_types() {
    let table = test_table("numerics");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (
                    si SMALLINT,
                    i INT,
                    bi BIGINT,
                    f FLOAT,
                    d DOUBLE
                )"
            ),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (si, i, bi, f, d) VALUES (?, ?, ?, ?, ?)"),
            &[
                Value::Short(32000),
                Value::Int(2_000_000),
                Value::Long(9_000_000_000),
                Value::Float(std::f32::consts::PI),
                Value::Double(std::f64::consts::E),
            ],
        )
        .await
        .expect("insert");

    let result = client
        .query(&format!("SELECT si, i, bi, f, d FROM {table}"), &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 1);
    let row = &result.rows[0];
    assert!(!format!("{:?}", row[0]).is_empty());
    assert!(!format!("{:?}", row[1]).is_empty());
    assert!(!format!("{:?}", row[2]).is_empty());
    assert!(!format!("{:?}", row[3]).is_empty());
    assert!(!format!("{:?}", row[4]).is_empty());

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_string_types() {
    let table = test_table("strings");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (
                    c CHAR(10),
                    vc VARCHAR(255),
                    s STRING
                )"
            ),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (c, vc, s) VALUES (?, ?, ?)"),
            &[
                Value::from("hello"),
                Value::from("world of CUBRID"),
                Value::from("This is a longer string value for testing."),
            ],
        )
        .await
        .expect("insert");

    let result = client
        .query(&format!("SELECT c, vc, s FROM {table}"), &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 1);
    let row = &result.rows[0];
    match &row[0] {
        Value::String(v) => assert!(v.starts_with("hello"), "CHAR value: {v:?}"),
        other => panic!("expected String, got: {other:?}"),
    }
    match &row[1] {
        Value::String(v) => assert_eq!(v, "world of CUBRID"),
        other => panic!("expected String, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_date_time_types() {
    let table = test_table("datetime");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (
                    d DATE,
                    t TIME,
                    ts TIMESTAMP,
                    dt DATETIME
                )"
            ),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (d, t, ts, dt) VALUES (?, ?, ?, ?)"),
            &[
                Value::Date {
                    year: 2024,
                    month: 6,
                    day: 15,
                },
                Value::Time {
                    hour: 14,
                    minute: 30,
                    second: 45,
                },
                Value::Timestamp {
                    year: 2024,
                    month: 6,
                    day: 15,
                    hour: 14,
                    minute: 30,
                    second: 45,
                },
                Value::Datetime {
                    year: 2024,
                    month: 6,
                    day: 15,
                    hour: 14,
                    minute: 30,
                    second: 45,
                    ms: 123,
                },
            ],
        )
        .await
        .expect("insert");

    let result = client
        .query(&format!("SELECT d, t, ts, dt FROM {table}"), &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 1);
    for (i, val) in result.rows[0].iter().enumerate() {
        assert!(
            !matches!(val, Value::Null),
            "column {i} should not be null: {val:?}"
        );
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

// ─── Query Edge Cases ────────────────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_empty_result_set() {
    let table = test_table("empty_rs");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    let result = client
        .query(&format!("SELECT * FROM {table}"), &[])
        .await
        .expect("query");
    assert!(result.is_empty());
    assert_eq!(result.len(), 0);

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_select_multiple_expressions() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let result = client
        .query("SELECT 1, 'hello', 3.14", &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 1);
    assert_eq!(result.rows[0].len(), 3);

    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_column_metadata() {
    let table = test_table("col_meta");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (
                    id INT AUTO_INCREMENT PRIMARY KEY,
                    name VARCHAR(100) NOT NULL,
                    score DOUBLE
                )"
            ),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name, score) VALUES (?, ?)"),
            &[Value::from("test"), Value::Double(95.5)],
        )
        .await
        .expect("insert");

    let result = client
        .query(&format!("SELECT id, name, score FROM {table}"), &[])
        .await
        .expect("query");
    let names = result.column_names();
    assert_eq!(names.len(), 3);
    assert!(names.iter().any(|n| n.eq_ignore_ascii_case("id")));
    assert!(names.iter().any(|n| n.eq_ignore_ascii_case("name")));
    assert!(names.iter().any(|n| n.eq_ignore_ascii_case("score")));

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_special_characters_in_strings() {
    let table = test_table("special_chars");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val VARCHAR(500))"),
            &[],
        )
        .await
        .expect("create");

    let special = "it's a \"test\" with backslash \\ and 한글 and emoji 🎉";
    client
        .execute(
            &format!("INSERT INTO {table} (val) VALUES (?)"),
            &[Value::from(special)],
        )
        .await
        .expect("insert special chars");

    let result = client
        .query(&format!("SELECT val FROM {table}"), &[])
        .await
        .expect("query");
    assert_eq!(result.len(), 1);
    match &result.rows[0][0] {
        Value::String(v) => {
            assert!(v.contains("한글"), "should contain Korean: {v:?}");
        }
        other => panic!("expected String, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

// ─── Auto-commit / Proto Version ────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_auto_commit_toggle() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    assert!(client.auto_commit(), "default should be auto-commit on");

    client.set_auto_commit(false);
    assert!(!client.auto_commit());

    client.set_auto_commit(true);
    assert!(client.auto_commit());

    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_proto_version() {
    let client = Client::connect(&test_dsn()).await.expect("connect");
    let version = client.proto_version();
    assert!(
        version >= 0,
        "proto version should be non-negative: {version}"
    );
}

// ─── Prepared Statement Tests ───────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_prepared_statement_execute() {
    let table = test_table("prep_exec");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .await
        .expect("create");

    let mut stmt = client
        .prepare(&format!("INSERT INTO {table} (val) VALUES (?)"))
        .await
        .expect("prepare");

    for i in 1..=5 {
        let affected = stmt
            .execute(&mut client, &[Value::Int(i * 10)])
            .await
            .expect("exec");
        assert_eq!(affected, 1);
    }

    stmt.close(&mut client).await.expect("close stmt");

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .await
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 5),
        Value::Int(v) => assert_eq!(*v, 5),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_prepared_statement_query() {
    let table = test_table("prep_query");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES ('alpha'), ('beta'), ('gamma')"),
            &[],
        )
        .await
        .expect("insert 3");

    let mut stmt = client
        .prepare(&format!("SELECT id, name FROM {table} WHERE name = ?"))
        .await
        .expect("prepare");

    let result = stmt
        .query_with(&mut client, &[Value::from("beta")])
        .await
        .expect("query_with");
    assert_eq!(result.len(), 1);
    match &result.rows[0][1] {
        Value::String(v) => assert_eq!(v, "beta"),
        other => panic!("expected String, got: {other:?}"),
    }

    stmt.close(&mut client).await.expect("close stmt");
    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

// ─── Prepared Statement: Empty Params (FC=3 Path) ──────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_prepared_statement_execute_no_params() {
    let table = test_table("prep_noparams");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (val) VALUES (10), (20), (30)"),
            &[],
        )
        .await
        .expect("insert 3");

    // Prepare INSERT with no placeholders — execute with empty params → FC=3
    let mut stmt = client
        .prepare(&format!("INSERT INTO {table} (val) VALUES (99)"))
        .await
        .expect("prepare");
    let affected = stmt
        .execute(&mut client, &[])
        .await
        .expect("exec no params");
    assert_eq!(affected, 1);
    stmt.close(&mut client).await.expect("close stmt");

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .await
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 4),
        Value::Int(v) => assert_eq!(*v, 4),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_prepared_statement_query_no_params() {
    let table = test_table("prep_q_noparams");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES ('alpha'), ('beta'), ('gamma')"),
            &[],
        )
        .await
        .expect("insert 3");

    // Prepare SELECT with no placeholders — query_with with empty params → FC=3
    let mut stmt = client
        .prepare(&format!("SELECT id, name FROM {table} ORDER BY id"))
        .await
        .expect("prepare");
    let result = stmt
        .query_with(&mut client, &[])
        .await
        .expect("query no params");
    assert_eq!(result.len(), 3);
    stmt.close(&mut client).await.expect("close stmt");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_prepared_statement_query_closed_error() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let mut stmt = client.prepare("SELECT 1").await.expect("prepare");
    stmt.close(&mut client).await.expect("close stmt");

    // query_with after close should fail
    let result = stmt.query_with(&mut client, &[]).await;
    assert!(result.is_err(), "query_with after close should fail");

    // execute after close should fail
    let result2 = stmt.execute(&mut client, &[]).await;
    assert!(result2.is_err(), "execute after close should fail");

    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_prepared_statement_large_result_fetch() {
    let table = test_table("prep_large");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .await
        .expect("create");

    // Insert 200 rows to exercise fetch_remaining (DEFAULT_FETCH_SIZE=100)
    for i in 1..=200 {
        client
            .execute(
                &format!("INSERT INTO {table} (val) VALUES (?)"),
                &[Value::Int(i)],
            )
            .await
            .expect("insert");
    }

    // Prepare SELECT to get all rows — should trigger fetch_remaining
    let mut stmt = client
        .prepare(&format!("SELECT id, val FROM {table} ORDER BY id"))
        .await
        .expect("prepare");
    let result = stmt
        .query_with(&mut client, &[])
        .await
        .expect("query large");
    assert_eq!(
        result.len(),
        200,
        "should fetch all 200 rows via prepared stmt"
    );
    stmt.close(&mut client).await.expect("close stmt");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_statement_close_already_closed() {
    let table = test_table("async_stmt_close_idem");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .await
        .expect("create");

    let mut stmt = client
        .prepare(&format!("SELECT * FROM {table}"))
        .await
        .expect("prepare");
    stmt.close(&mut client).await.expect("first close");
    // Second close should be a no-op
    stmt.close(&mut client)
        .await
        .expect("second close should be ok");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_last_insert_id_with_value() {
    let table = test_table("async_last_id_val");
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let _ = client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .await;
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val VARCHAR(50))"),
            &[],
        )
        .await
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (val) VALUES (?)"),
            &[Value::String("test".to_string())],
        )
        .await
        .expect("insert");

    let id = client.last_insert_id().await.expect("last_insert_id");
    assert!(!id.is_empty(), "should have a non-empty last insert id");
    let _: i64 = id.parse().expect("last_insert_id should be numeric");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]).await;
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_last_insert_id_no_insert() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");

    let id = client.last_insert_id().await.expect("last_insert_id");
    assert!(id.is_empty() || id == "0", "expected empty or 0, got: {id}");

    client.close().await.expect("close");
}

// ─── Prepared statement ownership ────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_statement_is_bound_to_its_own_session() {
    let mut a = Client::connect(&test_dsn()).await.expect("connect A");
    let mut b = Client::connect(&test_dsn()).await.expect("connect B");

    let mut stmt = a.prepare("SELECT 1 + 1").await.expect("prepare on A");

    // Another session must be refused, never sent a handle it does not own.
    assert!(stmt.query_with(&mut b, &[]).await.is_err());
    assert!(stmt.execute(&mut b, &[]).await.is_err());
    assert!(stmt.close(&mut b).await.is_err());
    assert!(
        !b.is_closed(),
        "refusing a foreign statement must not harm B"
    );
    assert_eq!(
        b.query("SELECT 2", &[]).await.expect("B still works").len(),
        1
    );

    // The owner can still use it repeatedly, then close it once.
    for _ in 0..3 {
        let rows = stmt.query_with(&mut a, &[]).await.expect("owner query");
        assert_eq!(rows.len(), 1);
    }
    stmt.close(&mut a).await.expect("owner close");
    stmt.close(&mut a).await.expect("close is idempotent");
    assert!(
        stmt.query_with(&mut a, &[]).await.is_err(),
        "closed statement must not run"
    );
}

// ─── Typed parameter binding ─────────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_bound_parameters_round_trip() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let table = format!("test_async_bind_{}_{nanos}", std::process::id());
    let mut owner = Client::connect(&test_dsn()).await.expect("connect");
    owner
        .execute(
            &format!(
                "CREATE TABLE {table} (id INT PRIMARY KEY, s VARCHAR(200), b BIT VARYING(64), \
                 n NUMERIC(10,2), d DATE, tm TIME, ts TIMESTAMP, dt DATETIME, big BIGINT, \
                 f DOUBLE, nul VARCHAR(10))"
            ),
            &[],
        )
        .await
        .expect("create");

    let body_table = table.clone();
    let outcome = tokio::spawn(async move {
        let table = body_table;
        let mut client = Client::connect(&test_dsn()).await.expect("connect body");
        // Text that would alter the statement if it were spliced into the SQL.
        let hostile = "O'Brien \\ \"q\" '); DROP TABLE x; -- ? \u{20ac}\u{1f980}";
        let bytes = vec![0u8, 1, 0x27, 0xff, 0x5c];
        client
            .execute(
                &format!("INSERT INTO {table} VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)"),
                &[
                    Value::Int(1),
                    Value::from(hostile),
                    Value::Bytes(bytes.clone()),
                    Value::from("12345.67"),
                    Value::Date {
                        year: 2024,
                        month: 2,
                        day: 29,
                    },
                    Value::Time {
                        hour: 23,
                        minute: 59,
                        second: 58,
                    },
                    Value::Timestamp {
                        year: 2024,
                        month: 2,
                        day: 29,
                        hour: 1,
                        minute: 2,
                        second: 3,
                    },
                    Value::Datetime {
                        year: 2024,
                        month: 2,
                        day: 29,
                        hour: 1,
                        minute: 2,
                        second: 3,
                        ms: 456,
                    },
                    Value::Long(i64::MAX),
                    Value::Double(-2.5),
                    Value::Null,
                ],
            )
            .await
            .expect("bound insert");

        let rows = client
            .query(
                &format!("SELECT * FROM {table} WHERE id = ?"),
                &[Value::Int(1)],
            )
            .await
            .expect("bound select");
        assert_eq!(rows.len(), 1);
        let row = &rows.rows[0];
        assert_eq!(row[1], Value::from(hostile));
        assert_eq!(row[2], Value::Bytes(bytes));
        assert_eq!(
            row[4],
            Value::Date {
                year: 2024,
                month: 2,
                day: 29
            }
        );
        assert_eq!(
            row[5],
            Value::Time {
                hour: 23,
                minute: 59,
                second: 58
            }
        );
        assert_eq!(
            row[6],
            Value::Timestamp {
                year: 2024,
                month: 2,
                day: 29,
                hour: 1,
                minute: 2,
                second: 3
            }
        );
        assert_eq!(
            row[7],
            Value::Datetime {
                year: 2024,
                month: 2,
                day: 29,
                hour: 1,
                minute: 2,
                second: 3,
                ms: 456
            }
        );
        assert_eq!(row[8], Value::Long(i64::MAX));
        assert_eq!(row[9], Value::Double(-2.5));
        assert_eq!(row[10], Value::Null);

        let none = client
            .query(
                &format!("SELECT id FROM {table} WHERE s = ?"),
                &[Value::from("x' OR '1'='1")],
            )
            .await
            .expect("hostile predicate");
        assert_eq!(
            none.len(),
            0,
            "a quote in a bound value must not widen the predicate"
        );

        // Wrong counts and empty binary are refused before anything is sent.
        let sql = format!("SELECT id FROM {table} WHERE id = ? AND s IS NOT NULL");
        assert!(client
            .query(&sql, &[Value::Int(1), Value::Int(2)])
            .await
            .is_err());
        assert!(client
            .execute(
                &format!("INSERT INTO {table} (id, b) VALUES (?, ?)"),
                &[Value::Int(5), Value::Bytes(vec![])]
            )
            .await
            .is_err());
        assert_eq!(
            client
                .query(&sql, &[Value::Int(1)])
                .await
                .expect("still usable")
                .len(),
            1
        );

        // An uncommitted bound insert is rolled back.
        client.set_auto_commit(false);
        for id in 10..13 {
            let n = client
                .execute(
                    &format!("INSERT INTO {table} (id, s) VALUES (?, ?)"),
                    &[Value::Int(id), Value::from("r")],
                )
                .await
                .expect("bound insert in transaction");
            assert_eq!(n, 1);
        }
        client.rollback().await.expect("rollback");
        client.set_auto_commit(true);
        let left = client
            .query(
                &format!("SELECT id FROM {table} WHERE id >= ?"),
                &[Value::Int(10)],
            )
            .await
            .expect("count after rollback");
        assert_eq!(left.len(), 0, "rolled-back bound inserts must not persist");

        // A prepared statement runs repeatedly with different values.
        let mut stmt = client
            .prepare(&format!("INSERT INTO {table} (id, s) VALUES (?, ?)"))
            .await
            .expect("prepare");
        for id in 20..23 {
            let n = stmt
                .execute(
                    &mut client,
                    &[Value::Int(id), Value::from(format!("v{id}"))],
                )
                .await
                .expect("repeat");
            assert_eq!(n, 1);
        }
        assert!(stmt.execute(&mut client, &[Value::Int(99)]).await.is_err());
        stmt.close(&mut client).await.expect("close");
        let rows = client
            .query(
                &format!("SELECT s FROM {table} WHERE id BETWEEN ? AND ? ORDER BY id"),
                &[Value::Int(20), Value::Int(22)],
            )
            .await
            .expect("read back");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.rows[2][0], Value::from("v22"));
        let _ = client.close().await;
    })
    .await;

    // Clean up run-owned objects whether or not the assertions held.
    let _ = owner.execute(&format!("DROP TABLE {table}"), &[]).await;
    let _ = owner.close().await;
    if let Err(e) = outcome {
        std::panic::resume_unwind(e.into_panic());
    }
}

// ─── Two-session transaction visibility ──────────────────────────────────────

async fn marker_ids(client: &mut Client, table: &str) -> Vec<i32> {
    let result = client
        .query(&format!("SELECT id FROM {table} ORDER BY id"), &[])
        .await
        .expect("select markers");
    result
        .rows
        .iter()
        .map(|row| match &row[0] {
            Value::Int(v) => *v,
            other => panic!("expected Int, got: {other:?}"),
        })
        .collect()
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_two_session_transaction_visibility() {
    // Run-owned table: unique per process and instant, never a fixed name.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let table = format!("test_async_vis_{}_{nanos}", std::process::id());

    let mut owner = Client::connect(&test_dsn()).await.expect("connect owner");
    owner.set_auto_commit(true);
    owner
        .execute(&format!("CREATE TABLE {table} (id INT PRIMARY KEY)"), &[])
        .await
        .expect("create (table must not pre-exist)");

    // A writes with auto-commit off; B reads with auto-commit on, so every
    // read by B is a fresh transaction. They are two physical CAS sessions.
    // The body runs in its own task so a failed assertion cannot skip cleanup.
    let body_table = table.clone();
    let body = tokio::spawn(async move {
        let table = body_table;
        let mut a = Client::connect(&test_dsn()).await.expect("connect A");
        let mut b = Client::connect(&test_dsn()).await.expect("connect B");

        // Do not inherit the mode from the DSN: B must read in auto-commit.
        b.set_auto_commit(true);
        a.set_auto_commit(false);
        a.execute(&format!("INSERT INTO {table} VALUES (1)"), &[])
            .await
            .expect("A insert 1");
        assert_eq!(
            marker_ids(&mut a, &table).await,
            vec![1],
            "A sees its own write"
        );
        assert_eq!(
            marker_ids(&mut b, &table).await,
            Vec::<i32>::new(),
            "B saw uncommitted row"
        );

        a.commit().await.expect("A commit");
        assert_eq!(
            marker_ids(&mut b, &table).await,
            vec![1],
            "B must see the committed row once"
        );

        a.execute(&format!("INSERT INTO {table} VALUES (2)"), &[])
            .await
            .expect("A insert 2");
        assert_eq!(
            marker_ids(&mut b, &table).await,
            vec![1],
            "B saw an uncommitted second row"
        );
        a.rollback().await.expect("A rollback");
        assert_eq!(
            marker_ids(&mut b, &table).await,
            vec![1],
            "B saw a rolled-back row"
        );
        assert_eq!(
            marker_ids(&mut a, &table).await,
            vec![1],
            "A still works after rollback"
        );
        let _ = a.close().await;
        let _ = b.close().await;
    });
    let outcome = body.await;

    // Clean up run-owned objects whether or not the assertions held.
    let cleanup = owner.execute(&format!("DROP TABLE {table}"), &[]).await;
    let _ = owner.close().await;
    if let Err(err) = outcome {
        std::panic::resume_unwind(err.into_panic());
    }
    cleanup.expect("drop run-owned table");
}

// ─── Session preservation ───────────────────────────────────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_session_survives_commit_and_rollback() {
    // A session variable lives exactly as long as the server session, so it
    // shows that ending a transaction does not move us to another one.
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    client.set_auto_commit(false);
    client
        .execute("SET @rs_session = 42", &[])
        .await
        .expect("set variable");
    client.commit().await.expect("commit");
    client.rollback().await.expect("rollback");
    let rows = client
        .query("SELECT CAST(@rs_session AS INT) FROM db_root", &[])
        .await
        .expect("read variable");
    assert_eq!(rows.rows[0][0], Value::Int(42));
    client.close().await.expect("close");
}

#[tokio::test]
#[ignore]
async fn test_async_get_isolation_level_returns_the_level_that_was_set() {
    let mut client = Client::connect(&test_dsn()).await.unwrap();
    for level in ["READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"] {
        client
            .execute(&format!("SET TRANSACTION ISOLATION LEVEL {level}"), &[])
            .await
            .unwrap();
        let result = client
            .query("GET TRANSACTION ISOLATION LEVEL", &[])
            .await
            .unwrap();
        assert_eq!(
            result.rows,
            [vec![cubrid_protocol::value::Value::String(
                level.to_string()
            )]]
        );
    }
    assert!(client.query("GET OPTIMIZATION LEVEL", &[]).await.is_err());
    client.ping().await.unwrap();
}

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_call_and_evaluate_return_their_value() {
    let mut client = Client::connect(&test_dsn()).await.expect("connect");
    for (sql, expected) in [
        ("EVALUATE 1 + 1", Value::Int(2)),
        ("EVALUATE CAST('1.50' AS NUMERIC(5,2))", Value::from("1.50")),
        ("EVALUATE NULL", Value::Null),
        (
            "CALL find_user('no such user') ON CLASS db_user",
            Value::Null,
        ),
    ] {
        let direct = client.query(sql, &[]).await.unwrap();
        assert_eq!(direct.rows, [[expected.clone()]], "{sql}");
        let mut stmt = client.prepare(sql).await.unwrap();
        for _ in 0..2 {
            let prepared = stmt.query_with(&mut client, &[]).await.unwrap();
            assert_eq!(prepared.rows, [[expected.clone()]], "{sql}");
        }
        stmt.close(&mut client).await.unwrap();
    }
    let bound = client
        .query("EVALUATE ? + 1", &[Value::Int(41)])
        .await
        .unwrap();
    assert_eq!(bound.rows, [[Value::Int(42)]]);

    let user = "CALL find_user('public') ON CLASS db_user";
    let user = client.query(user, &[]).await.unwrap();
    assert!(matches!(user.rows[0][0], Value::Oid(_)), "{user:?}");
}

/// The server leaves a `CALL` uncommitted until its row is fetched, also with auto-commit
/// on. `CALL add_user` is a write that every supported version has without a stored
/// procedure server.
#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_call_is_committed_in_auto_commit_mode() {
    let mut other = Client::connect(&test_dsn()).await.expect("connect");
    let find = "SELECT 1 FROM db_user WHERE name = UPPER(?)";
    for mode in ["direct", "prepared", "query", "manual"] {
        let user = format!("rs_call_async_{mode}");
        let drop_user = format!("DROP USER {user}");
        let _ = other.execute(&drop_user, &[]).await; // left by an interrupted run

        let mut client = Client::connect(&test_dsn()).await.expect("connect");
        let call = format!("CALL add_user('{user}', '') ON CLASS db_user");
        match mode {
            "query" => {
                client.query(&call, &[]).await.unwrap();
            }
            "prepared" => {
                let mut stmt = client.prepare(&call).await.unwrap();
                stmt.execute(&mut client, &[]).await.unwrap();
            }
            _ => {
                client.set_auto_commit(mode != "manual");
                client.execute(&call, &[]).await.unwrap();
            }
        }
        assert_eq!(client.in_transaction(), mode == "manual");
        client.close().await.unwrap();

        let found = other
            .query(find, &[Value::from(user.as_str())])
            .await
            .unwrap();
        assert_eq!(found.len(), usize::from(mode != "manual"), "{mode}");
        if mode != "manual" {
            other.execute(&drop_user, &[]).await.unwrap();
        }
    }
}

/// The server gives an expression with a bound value no column type and puts the type in
/// front of each value.
#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_expressions_with_bound_values_keep_their_type() {
    let mut client = Client::connect(&test_dsn()).await.unwrap();
    let table = "rs_expressions_99_async";
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} (id INT, v VARCHAR(5))"),
        format!("INSERT INTO {table} VALUES (1, '한'), (NULL, NULL)"),
    ] {
        client.execute(&sql, &[]).await.unwrap();
    }
    let sql = format!("SELECT id + ?, COALESCE(v, ?) FROM {table} ORDER BY id DESC");
    let bound = [Value::Int(1), Value::from("없음")];
    let result = client.query(&sql, &bound).await.unwrap();
    assert_eq!(
        result.rows,
        [
            [Value::Int(2), Value::from("한")],
            [Value::Null, Value::from("없음")]
        ]
    );
    let sql = format!("SELECT SUM(id * ?) FROM {table}");
    let result = client.query(&sql, &[Value::Int(2)]).await.unwrap();
    assert_eq!(result.rows, [[Value::Int(2)]]);
    client
        .execute(&format!("DROP TABLE {table}"), &[])
        .await
        .unwrap();
}

/// The server ends a session that leaves too many handles open. That took 884 to 1505 of
/// these queries on 10.2, 11.0, 11.2 and 11.4.
#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_rows_that_cannot_be_decoded_do_not_use_up_the_session() {
    let mut client = Client::connect(&test_dsn()).await.unwrap();
    for i in 0..3000 {
        // A collection inside a collection is not supported.
        let error = client
            .query("SELECT SEQUENCE{SEQUENCE{1}}", &[])
            .await
            .unwrap_err();
        assert!(
            error.to_string().contains("unsupported data type: 18"),
            "query {i}: {error}"
        );
    }
    client.ping().await.unwrap();
}

/// The server commits a statement with rows after the last row was fetched. When a row
/// cannot be decoded, the rest is not fetched, so the client has to end the transaction:
/// otherwise the lock on the table stays, and no other session can alter it.
#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_a_row_that_cannot_be_decoded_does_not_keep_the_table_locked() {
    let table = test_table("undecodable_lock");
    let mut other = Client::connect(&test_dsn()).await.unwrap();
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} (id INT, s SEQUENCE, v VARCHAR(3000))"),
        format!(
            "INSERT INTO {table} SELECT ROWNUM, {{1}}, REPEAT('x', 3000) FROM db_attribute \
             WHERE ROWNUM <= 300"
        ),
        "SET TRANSACTION LOCK TIMEOUT 1".to_string(),
    ] {
        other.execute(&sql, &[]).await.unwrap();
    }

    let mut client = Client::connect(&test_dsn()).await.unwrap();
    let direct = format!("SELECT id, s, v FROM {table} ORDER BY id");
    let bound = format!("SELECT id, s, v FROM {table} WHERE id > ? ORDER BY id");
    // The first row comes with the reply to the statement, row 250 with a later FETCH.
    for bad in [1, 250] {
        let nest = format!("UPDATE {table} SET s = IF(id = {bad}, {{{{1}}}}, {{1}})");
        other.execute(&nest, &[]).await.unwrap();
        for mode in ["query", "bound query", "execute", "bound execute"] {
            let result = match mode {
                "query" => client.query(&direct, &[]).await.map(|_| ()),
                "bound query" => client.query(&bound, &[Value::Int(0)]).await.map(|_| ()),
                "execute" => client.execute(&direct, &[]).await.map(|_| ()),
                _ => client.execute(&bound, &[Value::Int(0)]).await.map(|_| ()),
            };
            // `execute` does not fetch, so it never sees the later row.
            if bad == 1 || mode.ends_with("query") {
                let error = result.unwrap_err().to_string();
                assert!(
                    error.contains("unsupported data type: 18"),
                    "{mode}: {error}"
                );
            } else {
                result.unwrap();
            }
            let alter = format!("ALTER TABLE {table} MODIFY COLUMN v VARCHAR(3000)");
            if let Err(error) = other.execute(&alter, &[]).await {
                panic!("{mode}, row {bad}: the table is still locked: {error}");
            }
        }
    }

    // With auto-commit off the transaction stays the caller's.
    client.set_auto_commit(false);
    client
        .execute(&format!("INSERT INTO {table} (id) VALUES (301)"), &[])
        .await
        .unwrap();
    client.query(&direct, &[]).await.unwrap_err();
    assert!(client.in_transaction());
    client.rollback().await.unwrap();
    let inserted = format!("SELECT id FROM {table} WHERE id = 301");
    let inserted = other.query(&inserted, &[]).await.unwrap();
    assert!(inserted.is_empty());
    other
        .execute(&format!("DROP TABLE {table}"), &[])
        .await
        .unwrap();
}

// ─── Transactions and statements that borrow the client ─────────────────────

#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_an_abandoned_transaction_leaves_no_rows() {
    let table = test_table("borrowed_tx");
    let mut client = Client::connect(&test_dsn()).await.unwrap();
    let mut other = Client::connect(&test_dsn()).await.unwrap();
    client.set_auto_commit(true);
    other.set_auto_commit(true);
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} (id INT PRIMARY KEY)"),
    ] {
        client.execute(&sql, &[]).await.unwrap();
    }
    let insert = format!("INSERT INTO {table} VALUES (?)");

    let mut tx = client.transaction().unwrap();
    tx.execute(&insert, &[Value::Int(1)]).await.unwrap();
    let mut statement = tx.statement(&insert).await.unwrap();
    statement.execute(&[Value::Int(2)]).await.unwrap();
    statement.close().await.unwrap();
    let seen = marker_ids(&mut other, &table).await;
    assert_eq!(seen, [], "not committed yet");
    tx.commit().await.unwrap();
    assert_eq!(marker_ids(&mut other, &table).await, [1, 2]);

    // Leaves with an error (the primary key 1 exists) and without a commit.
    async fn abandon(client: &mut Client, insert: &str, id: i32) -> Result<(), Error> {
        let mut tx = client.transaction()?;
        tx.execute(insert, &[Value::Int(id)]).await?;
        tx.execute(insert, &[Value::Int(1)]).await?;
        tx.commit().await
    }
    abandon(&mut client, &insert, 3).await.unwrap_err();
    assert!(client.in_transaction(), "the rollback is owed");
    // With auto-commit on again, this commit must not include row 3.
    client.execute(&insert, &[Value::Int(4)]).await.unwrap();
    assert_eq!(marker_ids(&mut other, &table).await, [1, 2, 4]);

    let mut tx = client.transaction().unwrap();
    tx.execute(&insert, &[Value::Int(5)]).await.unwrap();
    tx.rollback().await.unwrap();
    assert_eq!(marker_ids(&mut other, &table).await, [1, 2, 4]);

    // Closing the client ends the transaction too. Until the server has done so, the
    // primary key 6 is locked, and this INSERT waits for it.
    abandon(&mut client, &insert, 6).await.unwrap_err();
    client.close().await.unwrap();
    other.execute(&insert, &[Value::Int(6)]).await.unwrap();
    assert_eq!(marker_ids(&mut other, &table).await, [1, 2, 4, 6]);
    other
        .execute(&format!("DROP TABLE {table}"), &[])
        .await
        .unwrap();
}

/// The server allows a session about 2,000 open handles, see
/// docs/adr/0006-borrowed-transactions-and-statements.md.
#[tokio::test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
async fn test_async_dropped_statements_do_not_use_up_the_session() {
    let mut client = Client::connect(&test_dsn()).await.unwrap();
    for i in 0..1500 {
        let mut statement = client.statement("SELECT 1").await.unwrap();
        if i % 2 == 0 {
            assert_eq!(statement.query(&[]).await.unwrap().len(), 1);
        }
    }
    let mut tx = client.transaction().unwrap();
    for _ in 0..1500 {
        drop(tx.statement("SELECT 1").await.unwrap());
    }
    tx.commit().await.unwrap();
    client.ping().await.unwrap();
}
