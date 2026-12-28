//! A reply that cannot be decoded is an error, but the server has already opened a query
//! handle for it. The client must close that handle, and the session stays usable.
//! The async counterpart of `cubrid-client/tests/undecodable.rs`.

#[path = "../../cubrid-client/tests/support/scripted_cas.rs"]
mod scripted_cas;

use cubrid_protocol::ProtocolError;
use cubrid_tokio::{Client, Error};
use scripted_cas::*;

fn assert_nested<T: std::fmt::Debug>(result: Result<T, Error>) {
    match result {
        Err(Error::Protocol(ProtocolError::UnsupportedType(18))) => {}
        other => panic!("expected the decoding error, got {other:?}"),
    }
}

#[tokio::test]
async fn the_handle_is_closed_when_the_first_reply_cannot_be_decoded() {
    let peer = start(&[NESTED, DONE, NESTED, DONE, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_nested(client.query("SELECT SEQUENCE{SEQUENCE{1}}", &[]).await);
    assert_nested(client.execute("SELECT SEQUENCE{SEQUENCE{1}}", &[]).await);
    client.commit().await.unwrap();
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            END_TRAN
        ]
    );
}

#[tokio::test]
async fn the_handle_is_closed_when_a_fetched_row_cannot_be_decoded() {
    let peer = start(&[FIRST_ROW, NESTED_SECOND_ROW, DONE, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_nested(client.query("SELECT s FROM t ORDER BY id", &[]).await);
    client.commit().await.unwrap();
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, FETCH, CLOSE_HANDLE, END_TRAN]
    );
}

#[tokio::test]
async fn the_handle_is_closed_when_a_prepare_reply_cannot_be_decoded() {
    let peer = start(&[PREPARED_CUT_SHORT, DONE, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let result = client.prepare("SELECT SEQUENCE{SEQUENCE{1}}").await;
    assert!(matches!(result, Err(Error::Protocol(_))));
    client.commit().await.unwrap();
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [PREPARE, CLOSE_HANDLE, END_TRAN]);
}

/// The server waits for a FETCH of the remaining rows before it commits. The client does not
/// send one after a decoding error, so it has to end the transaction itself.
#[tokio::test]
async fn the_transaction_ends_when_the_first_reply_cannot_be_decoded() {
    let nested = in_transaction(NESTED);
    let peer = start(&[
        &nested,
        DONE_IN_TRANSACTION,
        DONE,
        &nested,
        DONE_IN_TRANSACTION,
        DONE,
    ]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_nested(client.query("SELECT s FROM t", &[]).await);
    assert_nested(client.execute("SELECT s FROM t", &[]).await);
    client.close().await.unwrap();
    let direct = [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN];
    assert_eq!(peer.requests(), [direct, direct].concat());

    let nested = in_transaction(NESTED_EXECUTED);
    let peer = start(&[NESTED_PREPARED, &nested, DONE, &nested, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut statement = client.prepare("SELECT s FROM t").await.unwrap();
    assert_nested(statement.query_with(&mut client, &[]).await);
    assert_nested(statement.execute(&mut client, &[]).await);
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE, EXECUTE, END_TRAN, EXECUTE, END_TRAN]
    );
}

#[tokio::test]
async fn the_transaction_ends_when_a_fetched_row_cannot_be_decoded() {
    let (first, second) = (in_transaction(FIRST_ROW), in_transaction(NESTED_SECOND_ROW));
    let peer = start(&[&first, &second, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_nested(client.query("SELECT s FROM t ORDER BY id", &[]).await);
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, FETCH, CLOSE_HANDLE, END_TRAN]
    );

    // The value of a prepared EVALUATE, once with the transaction open and once without.
    let open = in_transaction(EVALUATED_JSON_ROW);
    let peer = start(&[
        PREPARED,
        EXECUTED,
        &open,
        DONE,
        EXECUTED,
        EVALUATED_JSON_ROW,
    ]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut statement = client
        .prepare("EVALUATE JSON_OBJECT('a', 1)")
        .await
        .unwrap();
    statement.query_with(&mut client, &[]).await.unwrap_err();
    statement.query_with(&mut client, &[]).await.unwrap_err();
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE, EXECUTE, FETCH, END_TRAN, EXECUTE, FETCH]
    );
}

#[tokio::test]
async fn the_transaction_stays_open_with_auto_commit_off() {
    let nested = in_transaction(NESTED);
    let peer = start(&[&nested, DONE_IN_TRANSACTION]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    client.set_auto_commit(false);
    assert_nested(client.query("SELECT s FROM t", &[]).await);
    assert!(client.in_transaction());
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [PREPARE_AND_EXECUTE, CLOSE_HANDLE]);
}

#[tokio::test]
async fn the_decoding_error_is_returned_when_the_commit_fails() {
    let nested = in_transaction(NESTED);
    let peer = start(&[&nested, DONE_IN_TRANSACTION, COMMIT_REFUSED]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_nested(client.query("SELECT s FROM t", &[]).await);
    assert!(!client.is_closed() && client.in_transaction());

    let (first, second) = (in_transaction(FIRST_ROW), in_transaction(NESTED_SECOND_ROW));
    let peer = start(&[&first, &second, DONE_IN_TRANSACTION, COMMIT_REFUSED]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_nested(client.query("SELECT s FROM t ORDER BY id", &[]).await);
    assert!(!client.is_closed() && client.in_transaction());

    // The peer closes the socket instead of answering COMMIT.
    let peer = start(&[&nested, DONE_IN_TRANSACTION]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_nested(client.query("SELECT s FROM t", &[]).await);
    assert!(client.is_closed());
}
