//! Offline tests of statements that return one value without a type of its own in the
//! column description (`CALL` and `EVALUATE`), and of their commit in auto-commit mode.
//! Same bytes and expectations as `cubrid-client/tests/call.rs`.

#[path = "../../cubrid-client/tests/support/scripted_cas.rs"]
mod scripted_cas;

use cubrid_protocol::value::Value;
use cubrid_tokio::{Client, Error};
use scripted_cas::*;

const SQL: &str = "EVALUATE 1.50";

#[tokio::test]
async fn a_query_fetches_the_value() {
    let peer = start(&[EVALUATED, EVALUATED_ROW, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let result = client.query(SQL, &[]).await.unwrap();
    assert_eq!(result.rows, [[Value::from("1.50")]]);
    client.close().await.unwrap();
    // The server committed after the last row, so no COMMIT follows.
    assert_eq!(peer.requests(), [PREPARE_AND_EXECUTE, FETCH, CLOSE_HANDLE]);
}

#[tokio::test]
async fn a_prepared_query_fetches_the_value() {
    let peer = start(&[PREPARED, EXECUTED, EVALUATED_ROW]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut statement = client.prepare(SQL).await.unwrap();
    let result = statement.query_with(&mut client, &[]).await.unwrap();
    assert_eq!(result.rows, [[Value::from("1.50")]]);
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [PREPARE, EXECUTE, FETCH]);
}

#[tokio::test]
async fn execute_commits_what_the_server_left_open() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_eq!(client.execute(SQL, &[]).await.unwrap(), 1);
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN]
    );

    let peer = start(&[PREPARED, EXECUTED, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut statement = client.prepare(SQL).await.unwrap();
    assert_eq!(statement.execute(&mut client, &[]).await.unwrap(), 1);
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [PREPARE, EXECUTE, END_TRAN]);
}

#[tokio::test]
async fn execute_does_not_commit_with_auto_commit_off() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    client.set_auto_commit(false);
    assert_eq!(client.execute(SQL, &[]).await.unwrap(), 1);
    assert!(client.in_transaction());
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [PREPARE_AND_EXECUTE, CLOSE_HANDLE]);
}

#[tokio::test]
async fn a_failed_commit_is_an_error_and_nothing_is_repeated() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, COMMIT_REFUSED]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    match client.execute(SQL, &[]).await {
        Err(Error::Protocol(cubrid_protocol::ProtocolError::ServerError { code, .. })) => {
            assert_eq!(code, -68)
        }
        other => panic!("expected the server's error, got {other:?}"),
    }
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN]
    );

    // The peer closes the socket instead of answering COMMIT.
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert!(matches!(client.execute(SQL, &[]).await, Err(Error::Io(_))));
    assert!(client.is_closed());
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN]
    );
}

/// The server commits with the reply that holds the value, so the error comes too late to
/// stop the work of the statement.
#[tokio::test]
async fn a_value_that_cannot_be_decoded_is_an_error_after_the_commit() {
    let peer = start(&[EVALUATED_JSON, EVALUATED_JSON_ROW, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let error = client
        .query("EVALUATE JSON_OBJECT('a', 1)", &[])
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("unsupported data type: 123"),
        "{error}"
    );
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [PREPARE_AND_EXECUTE, FETCH, CLOSE_HANDLE]);
}
