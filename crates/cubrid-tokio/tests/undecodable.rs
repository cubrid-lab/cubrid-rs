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
