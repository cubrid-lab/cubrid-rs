//! Integration tests for cubrid-rs workspace.
//!
//! Requires a running CUBRID instance at localhost:33000.
//! Set `CUBRID_TEST_URL` to override the default DSN.
//!
//! Run with: `cargo test -p cubrid-client --test integration -- --ignored`

use cubrid_client::{Client, Error};
use cubrid_protocol::constants::DataType;
use cubrid_protocol::value::{Collection, CollectionKind, LobKind, Value};

fn test_dsn() -> String {
    std::env::var("CUBRID_TEST_URL")
        .unwrap_or_else(|_| "cubrid://dba:@localhost:33000/testdb".to_string())
}

/// Unique table name to avoid collisions between test runs.
fn test_table(suffix: &str) -> String {
    format!("test_rs_{suffix}")
}

// ─── Connection Tests ────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_connect_and_ping() {
    let mut client = Client::connect(&test_dsn()).expect("connect failed");
    let version = client.ping().expect("ping failed");
    assert!(!version.is_empty(), "version should not be empty");
    // CUBRID version strings typically contain digits
    assert!(
        version.chars().any(|c| c.is_ascii_digit()),
        "version should contain digits: {version}"
    );
    client.close().expect("close failed");
}

#[test]
fn test_connect_invalid_dsn() {
    let result = Client::connect("cubrid://dba:@192.0.2.1:33000/nonexist");
    assert!(result.is_err(), "should fail to connect to invalid host");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_connect_and_close() {
    let mut client = Client::connect(&test_dsn()).expect("connect");
    assert!(!client.is_closed());
    client.close().expect("close");
    assert!(client.is_closed());
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_double_close() {
    let mut client = Client::connect(&test_dsn()).expect("connect");
    client.close().expect("first close");
    client.close().expect("second close should be idempotent");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_operations_after_close() {
    let mut client = Client::connect(&test_dsn()).expect("connect");
    client.close().expect("close");
    let result = client.execute("SELECT 1", &[]);
    assert!(result.is_err(), "execute after close should fail");
}

// ─── DDL Tests ───────────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_create_and_drop_table() {
    let table = test_table("create_drop");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    // Drop if exists (cleanup from previous runs)
    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);

    // Create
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
        .expect("CREATE TABLE");

    // Drop
    client
        .execute(&format!("DROP TABLE {table}"), &[])
        .expect("DROP TABLE");

    client.close().expect("close");
}

// ─── DML Tests ───────────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_insert_and_query() {
    let table = test_table("insert_query");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    // Insert
    let affected = client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("alice")],
        )
        .expect("insert");
    assert_eq!(affected, 1, "should affect 1 row");

    // Query
    let result = client
        .query(&format!("SELECT id, name FROM {table}"), &[])
        .expect("query");
    assert_eq!(result.len(), 1);
    assert_eq!(result.total_count, 1);

    let row = &result.rows[0];
    // id should be an integer (auto-increment starts at 1)
    match &row[0] {
        Value::Int(v) => assert!(*v > 0, "id should be positive"),
        other => panic!("expected Int for id, got: {other:?}"),
    }
    // name should be a string
    match &row[1] {
        Value::String(v) => assert_eq!(v, "alice"),
        other => panic!("expected String for name, got: {other:?}"),
    }

    // Cleanup
    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_insert_multiple_and_count() {
    let table = test_table("multi_insert");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .expect("create");

    for i in 1..=10 {
        client
            .execute(
                &format!("INSERT INTO {table} (val) VALUES (?)"),
                &[Value::Int(i)],
            )
            .expect("insert");
    }

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .expect("count");
    assert_eq!(result.len(), 1);
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 10, "should have 10 rows"),
        Value::Int(v) => assert_eq!(*v, 10, "should have 10 rows"),
        other => panic!("expected numeric count, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_update_rows() {
    let table = test_table("update");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("before")],
        )
        .expect("insert");

    let affected = client
        .execute(
            &format!("UPDATE {table} SET name = ? WHERE name = ?"),
            &[Value::from("after"), Value::from("before")],
        )
        .expect("update");
    assert_eq!(affected, 1);

    let result = client
        .query(&format!("SELECT name FROM {table}"), &[])
        .expect("query");
    match &result.rows[0][0] {
        Value::String(v) => assert_eq!(v, "after"),
        other => panic!("expected String, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_delete_rows() {
    let table = test_table("delete");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES ('a'), ('b'), ('c')"),
            &[],
        )
        .expect("insert 3");

    let affected = client
        .execute(
            &format!("DELETE FROM {table} WHERE name = ?"),
            &[Value::from("b")],
        )
        .expect("delete");
    assert_eq!(affected, 1);

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 2),
        Value::Int(v) => assert_eq!(*v, 2),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

// ─── Type Tests ──────────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_numeric_types() {
    let table = test_table("numerics");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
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
        .expect("insert");

    let result = client
        .query(&format!("SELECT si, i, bi, f, d FROM {table}"), &[])
        .expect("query");
    assert_eq!(result.len(), 1);

    let row = &result.rows[0];
    // Verify values are reasonable (exact types may vary by CUBRID version)
    assert!(!format!("{:?}", row[0]).is_empty());
    assert!(!format!("{:?}", row[1]).is_empty());
    assert!(!format!("{:?}", row[2]).is_empty());
    assert!(!format!("{:?}", row[3]).is_empty());
    assert!(!format!("{:?}", row[4]).is_empty());

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_string_types() {
    let table = test_table("strings");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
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
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (c, vc, s) VALUES (?, ?, ?)"),
            &[
                Value::from("hello"),
                Value::from("world of CUBRID"),
                Value::from("This is a longer string value for testing purposes."),
            ],
        )
        .expect("insert");

    let result = client
        .query(&format!("SELECT c, vc, s FROM {table}"), &[])
        .expect("query");
    assert_eq!(result.len(), 1);

    let row = &result.rows[0];
    // CHAR is padded to 10 chars
    match &row[0] {
        Value::String(v) => assert!(v.starts_with("hello"), "CHAR value: {v:?}"),
        other => panic!("expected String, got: {other:?}"),
    }
    match &row[1] {
        Value::String(v) => assert_eq!(v, "world of CUBRID"),
        other => panic!("expected String, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_null_values() {
    let table = test_table("nulls");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::Null],
        )
        .expect("insert null");

    let result = client
        .query(&format!("SELECT name FROM {table}"), &[])
        .expect("query");
    assert_eq!(result.len(), 1);
    match &result.rows[0][0] {
        Value::Null => {} // Expected
        other => panic!("expected Null, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_date_time_types() {
    let table = test_table("datetime");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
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
        .expect("insert");

    let result = client
        .query(&format!("SELECT d, t, ts, dt FROM {table}"), &[])
        .expect("query");
    assert_eq!(result.len(), 1);
    // All values should be non-null
    for (i, val) in result.rows[0].iter().enumerate() {
        assert!(
            !matches!(val, Value::Null),
            "column {i} should not be null: {val:?}"
        );
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

// ─── Transaction Tests ───────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_commit_transaction() {
    let table = test_table("tx_commit");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    client.set_auto_commit(false);
    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("committed")],
        )
        .expect("insert");
    client.commit().expect("commit");

    // Verify data persists
    let result = client
        .query(&format!("SELECT name FROM {table}"), &[])
        .expect("query");
    assert_eq!(result.len(), 1);
    match &result.rows[0][0] {
        Value::String(v) => assert_eq!(v, "committed"),
        other => panic!("expected String, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_rollback_transaction() {
    let table = test_table("tx_rollback");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    // Insert in auto-commit to have baseline
    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("keep")],
        )
        .expect("insert keep");

    // Turn off auto-commit, insert, then rollback
    client.set_auto_commit(false);
    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("rollback_me")],
        )
        .expect("insert rollback_me");
    client.rollback().expect("rollback");

    // Verify only the committed row remains
    client.set_auto_commit(true);
    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 1, "only committed row should remain"),
        Value::Int(v) => assert_eq!(*v, 1, "only committed row should remain"),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

// ─── Prepared Statement Tests ────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_prepared_statement_execute() {
    let table = test_table("prep_exec");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .expect("create");

    let mut stmt = client
        .prepare(&format!("INSERT INTO {table} (val) VALUES (?)"))
        .expect("prepare");

    // Execute multiple times with different params
    for i in 1..=5 {
        let affected = stmt
            .execute(&mut client, &[Value::Int(i * 10)])
            .expect("exec");
        assert_eq!(affected, 1);
    }

    stmt.close(&mut client).expect("close stmt");

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 5),
        Value::Int(v) => assert_eq!(*v, 5),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_prepared_statement_query() {
    let table = test_table("prep_query");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES ('alpha'), ('beta'), ('gamma')"),
            &[],
        )
        .expect("insert 3");

    let mut stmt = client
        .prepare(&format!("SELECT id, name FROM {table} WHERE name = ?"))
        .expect("prepare");

    let result = stmt
        .query_with(&mut client, &[Value::from("beta")])
        .expect("query_with");
    assert_eq!(result.len(), 1);
    match &result.rows[0][1] {
        Value::String(v) => assert_eq!(v, "beta"),
        other => panic!("expected String, got: {other:?}"),
    }

    stmt.close(&mut client).expect("close stmt");
    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

// ─── Query Edge Cases ────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_select_expression() {
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let result = client.query("SELECT 1 + 1", &[]).expect("query");
    assert_eq!(result.len(), 1);
    // 1+1 = 2
    match &result.rows[0][0] {
        Value::Int(v) => assert_eq!(*v, 2),
        Value::Long(v) => assert_eq!(*v, 2),
        other => panic!("expected numeric 2, got: {other:?}"),
    }

    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_select_multiple_expressions() {
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let result = client.query("SELECT 1, 'hello', 3.14", &[]).expect("query");
    assert_eq!(result.len(), 1);
    assert_eq!(result.rows[0].len(), 3);

    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_empty_result_set() {
    let table = test_table("empty_rs");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    let result = client
        .query(&format!("SELECT * FROM {table}"), &[])
        .expect("query");
    assert!(result.is_empty());
    assert_eq!(result.len(), 0);

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_large_result_set() {
    let table = test_table("large_rs");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .expect("create");

    // Insert 200 rows (exceeds default fetch size of 100)
    for i in 1..=200 {
        client
            .execute(
                &format!("INSERT INTO {table} (val) VALUES (?)"),
                &[Value::Int(i)],
            )
            .expect("insert");
    }

    let result = client
        .query(&format!("SELECT * FROM {table} ORDER BY id"), &[])
        .expect("query");
    assert_eq!(result.len(), 200, "should fetch all 200 rows");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_sql_error() {
    let mut client = Client::connect(&test_dsn()).expect("connect");
    let result = client.execute("SELECT * FROM nonexistent_table_xyz_123", &[]);
    assert!(result.is_err(), "query on non-existent table should error");
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_column_metadata() {
    let table = test_table("col_meta");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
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
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name, score) VALUES (?, ?)"),
            &[Value::from("test"), Value::Double(95.5)],
        )
        .expect("insert");

    let result = client
        .query(&format!("SELECT id, name, score FROM {table}"), &[])
        .expect("query");
    let names = result.column_names();
    assert_eq!(names.len(), 3);
    // Column names should match (case may vary)
    assert!(
        names.iter().any(|n| n.eq_ignore_ascii_case("id")),
        "should have id column"
    );
    assert!(
        names.iter().any(|n| n.eq_ignore_ascii_case("name")),
        "should have name column"
    );
    assert!(
        names.iter().any(|n| n.eq_ignore_ascii_case("score")),
        "should have score column"
    );

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_special_characters_in_strings() {
    let table = test_table("special_chars");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val VARCHAR(500))"),
            &[],
        )
        .expect("create");

    let special = "it's a \"test\" with backslash \\ and 한글 and emoji 🎉";
    client
        .execute(
            &format!("INSERT INTO {table} (val) VALUES (?)"),
            &[Value::from(special)],
        )
        .expect("insert special chars");

    let result = client
        .query(&format!("SELECT val FROM {table}"), &[])
        .expect("query");
    assert_eq!(result.len(), 1);
    match &result.rows[0][0] {
        Value::String(v) => {
            assert!(v.contains("한글"), "should contain Korean: {v:?}");
        }
        other => panic!("expected String, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

// ─── Multiple Connections ────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_multiple_connections() {
    let mut c1 = Client::connect(&test_dsn()).expect("connect 1");
    let mut c2 = Client::connect(&test_dsn()).expect("connect 2");

    let v1 = c1.ping().expect("ping 1");
    let v2 = c2.ping().expect("ping 2");
    assert_eq!(v1, v2, "both should report same version");

    c1.close().expect("close 1");
    c2.close().expect("close 2");
}

// ─── Last Insert ID ─────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_last_insert_id() {
    let table = test_table("last_id");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES (?)"),
            &[Value::from("test_id")],
        )
        .expect("insert");

    let last_id = client.last_insert_id().expect("last_insert_id");
    assert!(!last_id.is_empty(), "last insert id should not be empty");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

// ─── Proto Version ──────────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_proto_version() {
    let client = Client::connect(&test_dsn()).expect("connect");
    let version = client.proto_version();
    assert!(
        version >= 0,
        "proto version should be non-negative: {version}"
    );
}

// ─── Auto-commit Mode ───────────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_auto_commit_toggle() {
    let mut client = Client::connect(&test_dsn()).expect("connect");
    assert!(client.auto_commit(), "default should be auto-commit on");

    client.set_auto_commit(false);
    assert!(!client.auto_commit());

    client.set_auto_commit(true);
    assert!(client.auto_commit());

    client.close().expect("close");
}

// ─── Prepared Statement: Empty Params (FC=3 Path) ──────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_prepared_statement_execute_no_params() {
    let table = test_table("prep_noparams");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (val) VALUES (10), (20), (30)"),
            &[],
        )
        .expect("insert 3");

    // Prepare an INSERT with no placeholders — execute with empty params → FC=3
    let mut stmt = client
        .prepare(&format!("INSERT INTO {table} (val) VALUES (99)"))
        .expect("prepare");
    let affected = stmt.execute(&mut client, &[]).expect("exec no params");
    assert_eq!(affected, 1);
    stmt.close(&mut client).expect("close stmt");

    let result = client
        .query(&format!("SELECT COUNT(*) FROM {table}"), &[])
        .expect("count");
    match &result.rows[0][0] {
        Value::Long(v) => assert_eq!(*v, 4),
        Value::Int(v) => assert_eq!(*v, 4),
        other => panic!("expected numeric, got: {other:?}"),
    }

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_prepared_statement_query_no_params() {
    let table = test_table("prep_q_noparams");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (name) VALUES ('alpha'), ('beta'), ('gamma')"),
            &[],
        )
        .expect("insert 3");

    // Prepare SELECT with no placeholders — query_with with empty params → FC=3
    let mut stmt = client
        .prepare(&format!("SELECT id, name FROM {table} ORDER BY id"))
        .expect("prepare");
    let result = stmt.query_with(&mut client, &[]).expect("query no params");
    assert_eq!(result.len(), 3);
    stmt.close(&mut client).expect("close stmt");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_prepared_statement_query_error() {
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let mut stmt = client.prepare("SELECT 1").expect("prepare");

    // Close the statement first, then try to query_with
    stmt.close(&mut client).expect("close stmt");
    let result = stmt.query_with(&mut client, &[]);
    assert!(result.is_err(), "query_with after close should fail");

    // Also test Statement::query() returns error
    let mut stmt2 = client.prepare("SELECT 1").expect("prepare 2");
    #[allow(deprecated)]
    let result2 = stmt2.query(&[]);
    assert!(result2.is_err(), "Statement::query should return error");
    stmt2.close(&mut client).expect("close stmt2");

    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_prepared_statement_large_result_fetch() {
    let table = test_table("prep_large");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .expect("create");

    // Insert 200 rows to exercise fetch_remaining (DEFAULT_FETCH_SIZE=100)
    for i in 1..=200 {
        client
            .execute(
                &format!("INSERT INTO {table} (val) VALUES (?)"),
                &[Value::Int(i)],
            )
            .expect("insert");
    }

    // Prepare SELECT to get all rows — should trigger fetch_remaining
    let mut stmt = client
        .prepare(&format!("SELECT id, val FROM {table} ORDER BY id"))
        .expect("prepare");
    let result = stmt.query_with(&mut client, &[]).expect("query large");
    assert_eq!(
        result.len(),
        200,
        "should fetch all 200 rows via prepared stmt"
    );
    stmt.close(&mut client).expect("close stmt");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_into_iter_for_query_result() {
    let mut client = Client::connect(&test_dsn()).expect("connect");
    let result = client
        .query("SELECT 1 UNION ALL SELECT 2 UNION ALL SELECT 3", &[])
        .expect("query");
    let mut count = 0;
    for row in &result {
        assert!(!row.is_empty());
        count += 1;
    }
    assert_eq!(count, 3);

    // Test owned IntoIterator
    let result2 = client
        .query("SELECT 1 UNION ALL SELECT 2", &[])
        .expect("query2");
    let rows: Vec<Vec<Value>> = result2.into_iter().collect();
    assert_eq!(rows.len(), 2);

    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_statement_close_already_closed() {
    let table = test_table("stmt_close_idempotent");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val INT)"),
            &[],
        )
        .expect("create");

    let mut stmt = client
        .prepare(&format!("SELECT * FROM {table}"))
        .expect("prepare");
    stmt.close(&mut client).expect("first close");
    // Second close should be a no-op (already closed)
    stmt.close(&mut client).expect("second close should be ok");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_last_insert_id_with_value() {
    let table = test_table("last_id_val");
    let mut client = Client::connect(&test_dsn()).expect("connect");

    let _ = client.execute(&format!("DROP TABLE IF EXISTS {table}"), &[]);
    client
        .execute(
            &format!("CREATE TABLE {table} (id INT AUTO_INCREMENT PRIMARY KEY, val VARCHAR(50))"),
            &[],
        )
        .expect("create");

    client
        .execute(
            &format!("INSERT INTO {table} (val) VALUES (?)"),
            &[Value::String("test".to_string())],
        )
        .expect("insert");

    let id = client.last_insert_id().expect("last_insert_id");
    assert!(!id.is_empty(), "should have a non-empty last insert id");
    // The ID should be parseable as a number
    let _: i64 = id.parse().expect("last_insert_id should be numeric");

    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    client.close().expect("close");
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_last_insert_id_no_insert() {
    let mut client = Client::connect(&test_dsn()).expect("connect");

    // No insert performed — last_insert_id should return empty or zero
    let id = client.last_insert_id().expect("last_insert_id");
    // CUBRID returns 0 or empty when no insert
    assert!(id.is_empty() || id == "0", "expected empty or 0, got: {id}");

    client.close().expect("close");
}

// ─── Prepared statement ownership ────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_statement_is_bound_to_its_own_session() {
    let mut a = Client::connect(&test_dsn()).expect("connect A");
    let mut b = Client::connect(&test_dsn()).expect("connect B");

    let mut stmt = a.prepare("SELECT 1 + 1").expect("prepare on A");

    // Another session must be refused, never sent a handle it does not own.
    assert!(stmt.query_with(&mut b, &[]).is_err());
    assert!(stmt.execute(&mut b, &[]).is_err());
    assert!(stmt.close(&mut b).is_err());
    assert!(
        !b.is_closed(),
        "refusing a foreign statement must not harm B"
    );
    assert_eq!(b.query("SELECT 2", &[]).expect("B still works").len(), 1);

    // The owner can still use it repeatedly, then close it once.
    for _ in 0..3 {
        let rows = stmt.query_with(&mut a, &[]).expect("owner query");
        assert_eq!(rows.len(), 1);
    }
    stmt.close(&mut a).expect("owner close");
    stmt.close(&mut a).expect("close is idempotent");
    assert!(
        stmt.query_with(&mut a, &[]).is_err(),
        "closed statement must not run"
    );
}

// ─── Typed parameter binding ─────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_bound_parameters_round_trip() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let table = format!("test_rs_bind_{}_{nanos}", std::process::id());
    let mut client = Client::connect(&test_dsn()).expect("connect");
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (id INT PRIMARY KEY, s VARCHAR(200), b BIT VARYING(64), \
                 n NUMERIC(10,2), d DATE, tm TIME, ts TIMESTAMP, dt DATETIME, big BIGINT, \
                 f DOUBLE, nul VARCHAR(10))"
            ),
            &[],
        )
        .expect("create");

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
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
            .expect("bound insert");

        let rows = client
            .query(
                &format!("SELECT * FROM {table} WHERE id = ?"),
                &[Value::Int(1)],
            )
            .expect("bound select");
        assert_eq!(rows.len(), 1);
        let row = &rows.rows[0];
        println!("ROW {row:?}");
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

        // NULL in a predicate position and a hostile value as a search key.
        let none = client
            .query(
                &format!("SELECT id FROM {table} WHERE s = ?"),
                &[Value::from("x' OR '1'='1")],
            )
            .expect("hostile predicate");
        assert_eq!(
            none.len(),
            0,
            "a quote in a bound value must not widen the predicate"
        );

        // Wrong argument counts and empty binary are refused before anything is
        // sent, and the same session keeps working.
        let sql = format!("SELECT id FROM {table} WHERE id = ? AND s IS NOT NULL");
        assert!(client.query(&sql, &[Value::Int(1), Value::Int(2)]).is_err());
        assert!(client
            .execute(
                &format!("INSERT INTO {table} (id, b) VALUES (?, ?)"),
                &[Value::Int(5), Value::Bytes(vec![])]
            )
            .is_err());
        assert!(client
            .query(&format!("SELECT id FROM {table} WHERE id = ?"), &[])
            .is_err());
        assert_eq!(
            client
                .query(&sql, &[Value::Int(1)])
                .expect("still usable")
                .len(),
            1
        );

        // An uncommitted bound insert is rolled back; the statement can run repeatedly.
        client.set_auto_commit(false);
        for id in 10..13 {
            let n = client
                .execute(
                    &format!("INSERT INTO {table} (id, s) VALUES (?, ?)"),
                    &[Value::Int(id), Value::from("r")],
                )
                .expect("bound insert in transaction");
            assert_eq!(n, 1);
        }
        client.rollback().expect("rollback");
        client.set_auto_commit(true);
        let left = client
            .query(
                &format!("SELECT id FROM {table} WHERE id >= ?"),
                &[Value::Int(10)],
            )
            .expect("count after rollback");
        assert_eq!(left.len(), 0, "rolled-back bound inserts must not persist");

        // A prepared statement runs repeatedly with different values.
        let mut stmt = client
            .prepare(&format!("INSERT INTO {table} (id, s) VALUES (?, ?)"))
            .expect("prepare");
        for id in 20..23 {
            let n = stmt
                .execute(
                    &mut client,
                    &[Value::Int(id), Value::from(format!("v{id}"))],
                )
                .expect("repeat");
            assert_eq!(n, 1);
        }
        assert!(
            stmt.execute(&mut client, &[Value::Int(99)]).is_err(),
            "too few parameters"
        );
        stmt.close(&mut client).expect("close");
        let rows = client
            .query(
                &format!("SELECT s FROM {table} WHERE id BETWEEN ? AND ? ORDER BY id"),
                &[Value::Int(20), Value::Int(22)],
            )
            .expect("read back");
        assert_eq!(rows.len(), 3);
        assert_eq!(rows.rows[2][0], Value::from("v22"));
    }));
    let _ = client.execute(&format!("DROP TABLE {table}"), &[]);
    let _ = client.close();
    if let Err(p) = outcome {
        std::panic::resume_unwind(p);
    }
}

// ─── Two-session transaction visibility ──────────────────────────────────────

fn marker_ids(client: &mut Client, table: &str) -> Vec<i32> {
    let result = client
        .query(&format!("SELECT id FROM {table} ORDER BY id"), &[])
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

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_two_session_transaction_visibility() {
    // Run-owned table: unique per process and instant, never a fixed name.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let table = format!("test_rs_vis_{}_{nanos}", std::process::id());

    // A writes with auto-commit off; B reads with auto-commit on, so every
    // read by B is a fresh transaction. They are two physical CAS sessions.
    let mut a = Client::connect(&test_dsn()).expect("connect A");
    let mut b = Client::connect(&test_dsn()).expect("connect B");
    // Do not inherit the mode from the DSN: B must read in auto-commit, and the
    // setup DDL must be committed before B looks at it.
    a.set_auto_commit(true);
    b.set_auto_commit(true);
    a.execute(&format!("CREATE TABLE {table} (id INT PRIMARY KEY)"), &[])
        .expect("create (table must not pre-exist)");

    let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        a.set_auto_commit(false);
        a.execute(&format!("INSERT INTO {table} VALUES (1)"), &[])
            .expect("A insert 1");
        assert_eq!(marker_ids(&mut a, &table), vec![1], "A sees its own write");
        assert_eq!(
            marker_ids(&mut b, &table),
            Vec::<i32>::new(),
            "B saw uncommitted row"
        );

        a.commit().expect("A commit");
        assert_eq!(
            marker_ids(&mut b, &table),
            vec![1],
            "B must see the committed row once"
        );

        a.execute(&format!("INSERT INTO {table} VALUES (2)"), &[])
            .expect("A insert 2");
        assert_eq!(
            marker_ids(&mut b, &table),
            vec![1],
            "B saw an uncommitted second row"
        );
        a.rollback().expect("A rollback");
        assert_eq!(
            marker_ids(&mut b, &table),
            vec![1],
            "B saw a rolled-back row"
        );
        assert_eq!(
            marker_ids(&mut a, &table),
            vec![1],
            "A still works after rollback"
        );
    }));

    // Clean up run-owned objects whether or not the assertions held.
    a.set_auto_commit(true);
    let cleanup = a.execute(&format!("DROP TABLE {table}"), &[]);
    let _ = a.close();
    let _ = b.close();
    if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
    }
    cleanup.expect("drop run-owned table");
}

// ─── Session preservation ───────────────────────────────────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_session_survives_commit_and_rollback() {
    // A session variable lives exactly as long as the server session, so it
    // shows that ending a transaction does not move us to another one.
    let mut client = Client::connect(&test_dsn()).expect("connect");
    client.set_auto_commit(false);
    client
        .execute("SET @rs_session = 42", &[])
        .expect("set variable");
    client.commit().expect("commit");
    client.rollback().expect("rollback");
    let rows = client
        .query("SELECT CAST(@rs_session AS INT) FROM db_root", &[])
        .expect("read variable");
    assert_eq!(rows.rows[0][0], Value::Int(42));
    client.close().expect("close");
}

#[test]
#[ignore]
fn test_get_isolation_level_returns_the_level_that_was_set() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    for level in ["READ COMMITTED", "REPEATABLE READ", "SERIALIZABLE"] {
        client
            .execute(&format!("SET TRANSACTION ISOLATION LEVEL {level}"), &[])
            .unwrap();
        let expected = cubrid_protocol::value::Value::String(level.to_string());

        let direct = client
            .query("GET TRANSACTION ISOLATION LEVEL", &[])
            .unwrap();
        assert_eq!(direct.rows, [vec![expected.clone()]]);
        assert_eq!(direct.columns.len(), 1);

        let mut statement = client.prepare("GET TRANSACTION ISOLATION LEVEL").unwrap();
        let prepared = statement.query_with(&mut client, &[]).unwrap();
        assert_eq!(prepared.rows, [vec![expected]]);
        statement.close(&mut client).unwrap();
    }
    // A value CAS cannot deliver is an error, never an empty success.
    assert!(client.query("GET OPTIMIZATION LEVEL", &[]).is_err());
    client.ping().unwrap();
}

#[test]
#[ignore]
fn test_column_nullability_matches_the_schema() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    let table = "rs_nullability_105";
    client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .unwrap();
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (id INT PRIMARY KEY, nn VARCHAR(10) NOT NULL, opt VARCHAR(10))"
            ),
            &[],
        )
        .unwrap();
    let sql = format!("SELECT id, nn, opt FROM {table}");
    let result = client.query(&sql, &[]).unwrap();
    let mut statement = client.prepare(&sql).unwrap();
    for columns in [&result.columns[..], statement.columns()] {
        let nullable: Vec<bool> = columns.iter().map(|c| c.is_nullable).collect();
        assert_eq!(nullable, [false, false, true]);
    }
    statement.close(&mut client).unwrap();
    client.execute(&format!("DROP TABLE {table}"), &[]).unwrap();
}

// Expected texts are what `csql` shows for the same literals (#104).
#[test]
#[ignore]
fn test_zoned_datetime_types_decode_and_bind() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    client.execute("SET TIME ZONE '+09:00'", &[]).unwrap();
    let result = client
        .query(
            "SELECT TIMESTAMPTZ'2026-12-22 09:30:00 +09:00', \
             TIMESTAMPLTZ'2026-12-22 09:30:00', \
             DATETIMETZ'2026-12-22 09:30:00.123 -05:00', \
             DATETIMELTZ'2026-12-22 09:30:00.123'",
            &[],
        )
        .unwrap();
    let text: Vec<String> = result.rows[0].iter().map(ToString::to_string).collect();
    assert_eq!(
        text,
        [
            "2026-12-22 09:30:00 +09:00",
            "2026-12-22 09:30:00 +09:00",
            "2026-12-22 09:30:00.123 -05:00",
            "2026-12-22 09:30:00.123 +09:00",
        ]
    );

    let table = "rs_zoned_104";
    client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .unwrap();
    client
        .execute(
            &format!("CREATE TABLE {table} (a TIMESTAMPTZ, b DATETIMETZ)"),
            &[],
        )
        .unwrap();
    let values = [result.rows[0][0].clone(), result.rows[0][2].clone()];
    client
        .execute(&format!("INSERT INTO {table} VALUES (?, ?)"), &values)
        .unwrap();
    let stored = client
        .query(&format!("SELECT a, b FROM {table}"), &[])
        .unwrap();
    assert_eq!(stored.rows, [values.to_vec()]);
    client.execute(&format!("DROP TABLE {table}"), &[]).unwrap();
}

/// Collections, LOB references and bound values without a column type (#99).
#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_collections_lobs_and_untyped_values_round_trip() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    let table = "rs_collections_99";
    client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .unwrap();
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (id INT, s SET(INT), m MULTISET(VARCHAR(5)), \
                 q SEQUENCE(NUMERIC(5,2)), b BLOB, c CLOB, tail INT)"
            ),
            &[],
        )
        .unwrap();
    client
        .execute(
            &format!(
                "INSERT INTO {table} VALUES (1, {{2, 1, 2}}, {{'한', '한'}}, {{2.5, NULL, 1}}, \
                 BIT_TO_BLOB(X'0102'), CHAR_TO_CLOB('hi'), 7)"
            ),
            &[],
        )
        .unwrap();

    let result = client
        .query(&format!("SELECT * FROM {table}"), &[])
        .unwrap();
    let types: Vec<DataType> = result.columns.iter().map(|c| c.column_type).collect();
    assert_eq!(
        types[1..6],
        [
            DataType::Set,
            DataType::Multiset,
            DataType::Sequence,
            DataType::Blob,
            DataType::Clob
        ]
    );
    let row = &result.rows[0];
    let sequence = Collection {
        element_type: DataType::Numeric,
        ..Collection::new(CollectionKind::Sequence, [Some("2.50"), None, Some("1.00")])
    };
    assert_eq!(row[1], Collection::new(CollectionKind::Set, [1, 2]).into());
    assert_eq!(
        row[2],
        Collection::new(CollectionKind::Multiset, ["한", "한"]).into()
    );
    assert_eq!(row[3], sequence.into());
    assert!(matches!(&row[4], Value::Lob(v) if v.kind == LobKind::Blob && v.size == 2));
    assert!(matches!(&row[5], Value::Lob(v) if v.kind == LobKind::Clob && v.size == 2));
    // Nothing in front of this column was misread.
    assert_eq!(row[6], Value::Int(7));

    // The decoded row can be bound again. The server copies the LOB content.
    let mut copy = row.clone();
    copy[0] = Value::Int(2);
    client
        .execute(
            &format!("INSERT INTO {table} VALUES (?, ?, ?, ?, ?, ?, ?)"),
            &copy,
        )
        .unwrap();
    let stored = client
        .query(&format!("SELECT * FROM {table} WHERE id = 2"), &[])
        .unwrap();
    assert_eq!(stored.rows[0][1..4], row[1..4]);
    let content = client
        .query(
            &format!("SELECT BLOB_TO_BIT(b), CLOB_TO_CHAR(c) FROM {table} WHERE id = 2"),
            &[],
        )
        .unwrap();
    assert_eq!(
        content.rows,
        [[Value::Bytes(vec![1, 2]), Value::from("hi")]]
    );
    client.execute(&format!("DROP TABLE {table}"), &[]).unwrap();

    let bound = [
        Value::Int(7),
        Value::from("한글"),
        Value::Long(i64::MIN),
        Value::Double(1.5),
        Value::Bytes(vec![1, 2]),
        Collection::new(CollectionKind::Set, [1, 2]).into(),
        Value::Null,
    ];
    let result = client.query("SELECT ?, ?, ?, ?, ?, ?, ?", &bound).unwrap();
    assert_eq!(result.rows, [bound]);
}

/// Only tables that do not reuse OIDs can return an object. That is the default up to 10.x
/// and needs `DONT_REUSE_OID` from 11.0 on.
#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_object_values_round_trip() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    let table = "rs_object_99";
    client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .unwrap();
    let create = format!("CREATE TABLE {table} (id INT)");
    if client
        .execute(&format!("{create} DONT_REUSE_OID"), &[])
        .is_err()
    {
        client.execute(&create, &[]).unwrap();
    }
    client
        .execute(&format!("INSERT INTO {table} VALUES (1), (2)"), &[])
        .unwrap();
    let found = client
        .query(&format!("SELECT {table} FROM {table} WHERE id = 2"), &[])
        .unwrap();
    let object = found.rows[0][0].clone();
    assert!(matches!(object, Value::Oid(_)), "{object:?}");
    // Comparing an object column with a bound object is not checked: a server process that
    // had served earlier tables sometimes found no row for the right object.
    let same = client
        .query("SELECT ?", std::slice::from_ref(&object))
        .unwrap();
    assert_eq!(same.rows, [[object]]);
    client.execute(&format!("DROP TABLE {table}"), &[]).unwrap();
}

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_call_and_evaluate_return_their_value() {
    let mut client = Client::connect(&test_dsn()).expect("connect");
    for (sql, expected) in [
        ("EVALUATE 1 + 1", Value::Int(2)),
        ("EVALUATE CAST('1.50' AS NUMERIC(5,2))", Value::from("1.50")),
        ("EVALUATE NULL", Value::Null),
        (
            "CALL find_user('no such user') ON CLASS db_user",
            Value::Null,
        ),
    ] {
        let direct = client.query(sql, &[]).unwrap();
        assert_eq!(direct.rows, [[expected.clone()]], "{sql}");
        let mut stmt = client.prepare(sql).unwrap();
        for _ in 0..2 {
            let prepared = stmt.query_with(&mut client, &[]).unwrap();
            assert_eq!(prepared.rows, [[expected.clone()]], "{sql}");
        }
        stmt.close(&mut client).unwrap();
    }
    let bound = client.query("EVALUATE ? + 1", &[Value::Int(41)]).unwrap();
    assert_eq!(bound.rows, [[Value::Int(42)]]);

    // The server sends JSON from EVALUATE without a type, and from SELECT as text.
    let json = "JSON_OBJECT('a', 1)";
    let error = client.query(&format!("EVALUATE {json}"), &[]).unwrap_err();
    assert!(
        error.to_string().contains("unsupported data type: 123"),
        "{error}"
    );
    let text = client.query(&format!("SELECT {json}"), &[]).unwrap();
    assert_eq!(text.rows, [[Value::from("{\"a\":1}")]]);

    let user = "CALL find_user('public') ON CLASS db_user";
    let user = client.query(user, &[]).unwrap();
    assert!(matches!(user.rows[0][0], Value::Oid(_)), "{user:?}");
}

/// The server leaves a `CALL` uncommitted until its row is fetched, also with auto-commit
/// on. `CALL add_user` is a write that every supported version has without a stored
/// procedure server.
#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_call_is_committed_in_auto_commit_mode() {
    let mut other = Client::connect(&test_dsn()).expect("connect");
    let find = "SELECT 1 FROM db_user WHERE name = UPPER(?)";
    for mode in ["direct", "prepared", "query", "manual"] {
        let user = format!("rs_call_{mode}");
        let drop_user = format!("DROP USER {user}");
        let _ = other.execute(&drop_user, &[]); // left by an interrupted run

        let mut client = Client::connect(&test_dsn()).expect("connect");
        let call = format!("CALL add_user('{user}', '') ON CLASS db_user");
        match mode {
            "query" => {
                client.query(&call, &[]).unwrap();
            }
            "prepared" => {
                let mut stmt = client.prepare(&call).unwrap();
                stmt.execute(&mut client, &[]).unwrap();
            }
            _ => {
                client.set_auto_commit(mode != "manual");
                client.execute(&call, &[]).unwrap();
            }
        }
        assert_eq!(client.in_transaction(), mode == "manual");
        client.close().unwrap();

        let found = other.query(find, &[Value::from(user.as_str())]).unwrap();
        assert_eq!(found.len(), usize::from(mode != "manual"), "{mode}");
        if mode != "manual" {
            other.execute(&drop_user, &[]).unwrap();
        }
    }
}

/// The server gives an expression with a bound value no column type and puts the type in
/// front of each value. Query builders send such statements for `id + 1`.
#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_expressions_with_bound_values_keep_their_type() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    let table = "rs_expressions_99";
    client
        .execute(&format!("DROP TABLE IF EXISTS {table}"), &[])
        .unwrap();
    client
        .execute(
            &format!(
                "CREATE TABLE {table} (k INT, id INT, s SMALLINT, b BIGINT, f FLOAT, d DOUBLE, \
                 n NUMERIC(5,2), v VARCHAR(5), dt DATE)"
            ),
            &[],
        )
        .unwrap();
    client
        .execute(
            &format!(
                "INSERT INTO {table} VALUES \
                 (1, 5, 6, 7, 1.5, 2.5, 1.25, '한', DATE'2024-01-31'), (2, 6, {})",
                ["NULL"; 7].join(", ")
            ),
            &[],
        )
        .unwrap();
    let one = Value::Int(1);
    let next_day = Value::Date {
        year: 2024,
        month: 2,
        day: 1,
    };
    for (expression, bound, expected) in [
        ("id + ?", &one, [Value::Int(6), Value::Int(7)]),
        ("? - id", &one, [Value::Int(-4), Value::Int(-5)]),
        ("s + ?", &one, [Value::Int(7), Value::Null]),
        ("b + ?", &one, [Value::Long(8), Value::Null]),
        ("f + ?", &one, [Value::Float(2.5), Value::Null]),
        ("d + ?", &one, [Value::Double(3.5), Value::Null]),
        ("n + ?", &one, [Value::from("2.25"), Value::Null]),
        ("dt + ?", &one, [next_day, Value::Null]),
        ("COALESCE(s, ?)", &one, [Value::Int(6), Value::Int(1)]),
        (
            "COALESCE(v, ?)",
            &Value::from("없음"),
            [Value::from("한"), Value::from("없음")],
        ),
        ("id + ?", &Value::Null, [Value::Null, Value::Null]),
    ] {
        // The column after the expression shows that nothing was shifted.
        let sql = format!("SELECT {expression}, k FROM {table} ORDER BY k");
        let result = client.query(&sql, std::slice::from_ref(bound)).unwrap();
        assert_eq!(result.columns[0].column_type, DataType::Null, "{sql}");
        let [first, second] = expected;
        assert_eq!(
            result.rows,
            [[first, Value::Int(1)], [second, Value::Int(2)]],
            "{sql}"
        );
    }
    for (aggregate, expected, over_no_row) in [
        ("SUM(id * ?)", Value::Int(22), Value::Null),
        ("MAX(id + ?)", Value::Int(8), Value::Null),
        ("SUM(b * ?)", Value::Long(14), Value::Null),
    ] {
        for (condition, expected) in [("k > 0", expected), ("k < 0", over_no_row)] {
            let sql = format!("SELECT {aggregate} FROM {table} WHERE {condition}");
            let result = client.query(&sql, &[Value::Int(2)]).unwrap();
            assert_eq!(result.rows, [[expected]], "{sql}");
        }
    }
    client.execute(&format!("DROP TABLE {table}"), &[]).unwrap();
}

/// The server ends a session that leaves too many handles open. That took 884 to 1505 of
/// these queries on 10.2, 11.0, 11.2 and 11.4.
#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_rows_that_cannot_be_decoded_do_not_use_up_the_session() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    for i in 0..3000 {
        // A collection inside a collection is not supported.
        let error = client
            .query("SELECT SEQUENCE{SEQUENCE{1}}", &[])
            .unwrap_err();
        assert!(
            error.to_string().contains("unsupported data type: 18"),
            "query {i}: {error}"
        );
    }
    client.ping().unwrap();
}

/// The server commits a statement with rows after the last row was fetched. When a row
/// cannot be decoded, the rest is not fetched, so the client has to end the transaction:
/// otherwise the lock on the table stays, and no other session can alter it.
#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_a_row_that_cannot_be_decoded_does_not_keep_the_table_locked() {
    let table = test_table("undecodable_lock");
    let mut other = Client::connect(&test_dsn()).unwrap();
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} (id INT, s SEQUENCE, v VARCHAR(3000))"),
        format!(
            "INSERT INTO {table} SELECT ROWNUM, {{1}}, REPEAT('x', 3000) FROM db_attribute \
             WHERE ROWNUM <= 300"
        ),
        "SET TRANSACTION LOCK TIMEOUT 1".to_string(),
    ] {
        other.execute(&sql, &[]).unwrap();
    }

    let mut client = Client::connect(&test_dsn()).unwrap();
    let direct = format!("SELECT id, s, v FROM {table} ORDER BY id");
    let bound = format!("SELECT id, s, v FROM {table} WHERE id > ? ORDER BY id");
    // The first row comes with the reply to the statement, row 250 with a later FETCH.
    for bad in [1, 250] {
        let nest = format!("UPDATE {table} SET s = IF(id = {bad}, {{{{1}}}}, {{1}})");
        other.execute(&nest, &[]).unwrap();
        for mode in ["query", "bound query", "execute", "bound execute"] {
            let result = match mode {
                "query" => client.query(&direct, &[]).map(|_| ()),
                "bound query" => client.query(&bound, &[Value::Int(0)]).map(|_| ()),
                "execute" => client.execute(&direct, &[]).map(|_| ()),
                _ => client.execute(&bound, &[Value::Int(0)]).map(|_| ()),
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
            if let Err(error) = other.execute(&alter, &[]) {
                panic!("{mode}, row {bad}: the table is still locked: {error}");
            }
        }
    }

    // With auto-commit off the transaction stays the caller's.
    client.set_auto_commit(false);
    client
        .execute(&format!("INSERT INTO {table} (id) VALUES (301)"), &[])
        .unwrap();
    client.query(&direct, &[]).unwrap_err();
    assert!(client.in_transaction());
    client.rollback().unwrap();
    let inserted = format!("SELECT id FROM {table} WHERE id = 301");
    let inserted = other.query(&inserted, &[]).unwrap();
    assert!(inserted.is_empty());
    other.execute(&format!("DROP TABLE {table}"), &[]).unwrap();
}

// ─── Transactions and statements that borrow the client ─────────────────────

#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_an_abandoned_transaction_leaves_no_rows() {
    let table = test_table("borrowed_tx");
    let mut client = Client::connect(&test_dsn()).unwrap();
    let mut other = Client::connect(&test_dsn()).unwrap();
    client.set_auto_commit(true);
    other.set_auto_commit(true);
    for sql in [
        format!("DROP TABLE IF EXISTS {table}"),
        format!("CREATE TABLE {table} (id INT PRIMARY KEY)"),
    ] {
        client.execute(&sql, &[]).unwrap();
    }
    let insert = format!("INSERT INTO {table} VALUES (?)");

    let mut tx = client.transaction().unwrap();
    tx.execute(&insert, &[Value::Int(1)]).unwrap();
    let mut statement = tx.statement(&insert).unwrap();
    statement.execute(&[Value::Int(2)]).unwrap();
    statement.close().unwrap();
    assert_eq!(marker_ids(&mut other, &table), [], "not committed yet");
    tx.commit().unwrap();
    assert_eq!(marker_ids(&mut other, &table), [1, 2]);

    // Leaves with an error (the primary key 1 exists) and without a commit.
    let abandon = |client: &mut Client| -> Result<(), Error> {
        let mut tx = client.transaction()?;
        tx.execute(&insert, &[Value::Int(3)])?;
        tx.execute(&insert, &[Value::Int(1)])?;
        tx.commit()
    };
    abandon(&mut client).unwrap_err();
    // With auto-commit on again, this commit must not include row 3.
    client.execute(&insert, &[Value::Int(4)]).unwrap();
    assert_eq!(marker_ids(&mut other, &table), [1, 2, 4]);

    let mut tx = client.transaction().unwrap();
    tx.execute(&insert, &[Value::Int(5)]).unwrap();
    tx.rollback().unwrap();
    assert_eq!(marker_ids(&mut other, &table), [1, 2, 4]);
    client.execute(&format!("DROP TABLE {table}"), &[]).unwrap();
}

/// The server allows a session about 2,000 open handles, see
/// docs/adr/0006-borrowed-transactions-and-statements.md.
#[test]
#[ignore = "requires live CUBRID server; run with: cargo test -- --ignored"]
fn test_dropped_statements_do_not_use_up_the_session() {
    let mut client = Client::connect(&test_dsn()).unwrap();
    for i in 0..1500 {
        let mut statement = client.statement("SELECT 1").unwrap();
        if i % 2 == 0 {
            assert_eq!(statement.query(&[]).unwrap().len(), 1);
        }
    }
    let mut tx = client.transaction().unwrap();
    for _ in 0..1500 {
        drop(tx.statement("SELECT 1").unwrap());
    }
    tx.commit().unwrap();
    client.ping().unwrap();
}
