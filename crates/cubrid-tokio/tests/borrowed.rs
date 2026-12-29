//! The transaction and statement types that borrow the client: what they send, that owed
//! cleanup goes first, and that nothing is sent twice. The async counterpart of
//! `cubrid-client/tests/borrowed.rs`.

#[path = "../../cubrid-client/tests/support/scripted_cas.rs"]
mod scripted_cas;

use std::time::Duration;

use cubrid_protocol::request::write_prepare_and_execute;
use cubrid_protocol::value::Value;
use cubrid_protocol::ProtocolError;
use cubrid_tokio::{Client, Error, Statement};
use scripted_cas::*;

/// The statement behind the recorded replies. A transaction treats it like an `INSERT`.
const SQL: &str = "EVALUATE 1.50";

fn assert_refused<T: std::fmt::Debug>(result: Result<T, Error>) {
    match result {
        Err(Error::Protocol(ProtocolError::ServerError { code: -68, .. })) => {}
        other => panic!("expected the error of the server, got {other:?}"),
    }
}

async fn assert_closed(client: &mut Client) {
    assert!(client.is_closed());
    let result = client.execute(SQL, &[]).await;
    assert!(matches!(result, Err(Error::ConnectionClosed)), "{result:?}");
}

/// The body of a PREPARE_AND_EXECUTE request, from the function code on.
fn body(auto_commit: bool) -> Vec<u8> {
    write_prepare_and_execute(SQL, auto_commit, &[0; 4])[8..].to_vec()
}

/// Run one statement in a transaction and drop it: the client now owes a ROLLBACK.
async fn abandon(client: &mut Client) {
    let mut tx = client.transaction().unwrap();
    tx.execute(SQL, &[]).await.unwrap();
}

#[tokio::test]
async fn a_committed_transaction_runs_with_auto_commit_off_and_restores_it() {
    let mut replies = vec![EVALUATED, DONE_IN_TRANSACTION, DONE];
    // With auto-commit on, `execute` sends a COMMIT of its own here.
    replies.extend([EVALUATED, DONE_IN_TRANSACTION, DONE, DONE]);
    for before in [true, false] {
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        client.set_auto_commit(before);
        let mut tx = client.transaction().unwrap();
        tx.execute(SQL, &[]).await.unwrap();
        tx.commit().await.unwrap();
        assert!(!client.in_transaction());
        assert_eq!(client.auto_commit(), before);

        client.execute(SQL, &[]).await.unwrap();
        client.commit().await.unwrap();
        client.close().await.unwrap();
        let bodies = peer.bodies();
        assert_eq!(bodies[0], body(false), "in the transaction");
        assert_eq!(bodies[3], body(before), "after the transaction");
    }
}

#[tokio::test]
async fn a_transaction_without_statements_sends_nothing() {
    let peer = start(&[DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    drop(client.transaction().unwrap());
    assert!(client.auto_commit() && !client.in_transaction());
    // Nothing goes before the next request. Its reply does not matter here.
    let _ = client.ping().await;
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [GET_DB_VERSION]);
}

#[tokio::test]
async fn an_early_return_rolls_back_before_the_next_statement() {
    async fn work(client: &mut Client) -> Result<(), Error> {
        let mut tx = client.transaction()?;
        tx.execute(SQL, &[]).await?;
        tx.execute("no SQL", &[]).await?;
        tx.commit().await
    }
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, REFUSED, DONE, REFUSED]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    assert_refused(work(&mut client).await);
    assert!(client.auto_commit() && client.in_transaction());
    assert_refused(client.execute(SQL, &[]).await);
    assert!(!client.in_transaction());
    client.close().await.unwrap();
    let bodies = peer.bodies();
    assert_eq!(bodies[4], body(true));
    let codes: Vec<u8> = bodies.iter().map(|body| code(body)).collect();
    assert_eq!(
        codes,
        [
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            PREPARE_AND_EXECUTE,
            ROLLED_BACK,
            PREPARE_AND_EXECUTE
        ]
    );
}

#[tokio::test]
async fn an_explicit_rollback_is_sent_at_once_and_once() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut tx = client.transaction().unwrap();
    tx.execute(SQL, &[]).await.unwrap();
    tx.rollback().await.unwrap();
    assert!(client.auto_commit() && !client.in_transaction());
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, ROLLED_BACK]
    );
}

#[tokio::test]
async fn a_transaction_does_not_adopt_earlier_work() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    client.set_auto_commit(false);
    client.execute(SQL, &[]).await.unwrap();
    client.set_auto_commit(true);
    let error = client.transaction().err().unwrap().to_string();
    assert!(error.contains("open transaction"), "{error}");
    assert!(client.auto_commit() && client.in_transaction());

    client.rollback().await.unwrap();
    drop(client.transaction().unwrap());
    client.close().await.unwrap();
    assert!(matches!(
        client.transaction().err(),
        Some(Error::ConnectionClosed)
    ));
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, ROLLED_BACK]
    );
}

#[tokio::test]
async fn an_owed_rollback_is_sent_before_the_first_statement_of_the_next_transaction() {
    let peer = start(&[
        EVALUATED,
        DONE_IN_TRANSACTION,
        DONE,
        EVALUATED,
        DONE_IN_TRANSACTION,
        DONE,
    ]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    abandon(&mut client).await;
    // One that sends nothing leaves the debt as it is.
    drop(client.transaction().unwrap());
    assert!(client.in_transaction());

    let mut tx = client.transaction().unwrap();
    tx.execute(SQL, &[]).await.unwrap();
    tx.commit().await.unwrap();
    assert!(!client.in_transaction());
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            ROLLED_BACK,
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            END_TRAN
        ]
    );
}

/// Every public function that sends a request, with the function code of its first request.
const REQUESTS: [(&str, u8); 19] = [
    ("execute", PREPARE_AND_EXECUTE),
    ("execute with parameters", PREPARE),
    ("query", PREPARE_AND_EXECUTE),
    ("query with parameters", PREPARE),
    ("prepare", PREPARE),
    ("statement", PREPARE),
    ("commit", END_TRAN),
    ("rollback", ROLLED_BACK),
    ("ping", GET_DB_VERSION),
    ("last_insert_id", PREPARE_AND_EXECUTE),
    ("Statement::execute", EXECUTE),
    ("Statement::query_with", EXECUTE),
    ("Statement::close", CLOSE_HANDLE),
    ("Transaction::execute", PREPARE_AND_EXECUTE),
    ("Transaction::query", PREPARE_AND_EXECUTE),
    ("Transaction::statement", PREPARE),
    ("Transaction::last_insert_id", PREPARE_AND_EXECUTE),
    ("Transaction::commit", END_TRAN),
    ("Transaction::rollback", ROLLED_BACK),
];

async fn request(name: &str, client: &mut Client, old: &mut Statement) -> Result<(), Error> {
    let value = [Value::Int(1)];
    match name {
        "execute" => client.execute(SQL, &[]).await.map(drop),
        "execute with parameters" => client.execute(SQL, &value).await.map(drop),
        "query" => client.query(SQL, &[]).await.map(drop),
        "query with parameters" => client.query(SQL, &value).await.map(drop),
        "prepare" => client.prepare(SQL).await.map(drop),
        "statement" => client.statement(SQL).await.map(drop),
        "commit" => client.commit().await,
        "rollback" => client.rollback().await,
        "ping" => client.ping().await.map(drop),
        "last_insert_id" => client.last_insert_id().await.map(drop),
        "Statement::execute" => old.execute(client, &[]).await.map(drop),
        "Statement::query_with" => old.query_with(client, &[]).await.map(drop),
        "Statement::close" => old.close(client).await,
        _ => {
            let mut tx = client.transaction()?;
            match name {
                "Transaction::execute" => tx.execute(SQL, &[]).await.map(drop),
                "Transaction::query" => tx.query(SQL, &[]).await.map(drop),
                "Transaction::statement" => tx.statement(SQL).await.map(drop),
                "Transaction::last_insert_id" => tx.last_insert_id().await.map(drop),
                "Transaction::commit" => tx.commit().await,
                "Transaction::rollback" => tx.rollback().await,
                other => panic!("no request named {other}"),
            }
        }
    }
}

/// Without this, the next statement with auto-commit on would commit the abandoned work.
#[tokio::test]
async fn every_request_sends_the_owed_rollback_first() {
    for (name, first) in REQUESTS {
        let setup = [PREPARED, EVALUATED, DONE_IN_TRANSACTION];
        let peer = start(&[&setup[..], &[DONE]].concat());
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        let mut old = client.prepare(SQL).await.unwrap();
        abandon(&mut client).await;
        assert!(client.in_transaction() && client.auto_commit());
        // The peer closes the socket when it has read the request.
        let _ = request(name, &mut client, &mut old).await;
        drop(client);
        assert_eq!(
            peer.requests(),
            [
                PREPARE,
                PREPARE_AND_EXECUTE,
                CLOSE_HANDLE,
                ROLLED_BACK,
                first
            ],
            "{name}"
        );

        // The server refuses the ROLLBACK, or closes the socket instead of answering it.
        for rollback in [Some(REFUSED), None] {
            let mut replies = setup.to_vec();
            replies.extend(rollback);
            let peer = start(&replies);
            let mut client = Client::connect(&peer.dsn).await.unwrap();
            let mut old = client.prepare(SQL).await.unwrap();
            abandon(&mut client).await;
            let result = request(name, &mut client, &mut old).await;
            if rollback.is_some() {
                assert_refused(result);
            } else {
                assert!(matches!(result, Err(Error::Io(_))), "{name}: {result:?}");
            }
            assert!(client.in_transaction(), "{name}");
            assert_closed(&mut client).await;
            assert_eq!(
                peer.requests(),
                [PREPARE, PREPARE_AND_EXECUTE, CLOSE_HANDLE, ROLLED_BACK],
                "{name} must not be sent"
            );
        }
    }
}

#[tokio::test]
async fn closing_the_client_sends_no_rollback() {
    // The server rolls back when the connection closes.
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    abandon(&mut client).await;
    client.close().await.unwrap();
    assert_closed(&mut client).await;
    assert_eq!(peer.requests(), [PREPARE_AND_EXECUTE, CLOSE_HANDLE]);
}

#[tokio::test]
async fn a_refused_commit_is_rolled_back() {
    // The server accepts the ROLLBACK, refuses it, or closes the socket instead.
    for rollback in [Some(DONE), Some(REFUSED), None] {
        let mut replies = vec![EVALUATED, DONE_IN_TRANSACTION, COMMIT_REFUSED];
        replies.extend(rollback);
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        let mut tx = client.transaction().unwrap();
        tx.execute(SQL, &[]).await.unwrap();
        assert_refused(tx.commit().await);
        assert!(client.auto_commit());
        if rollback == Some(DONE) {
            assert!(!client.is_closed() && !client.in_transaction());
            client.close().await.unwrap();
        } else {
            assert_closed(&mut client).await;
        }
        assert_eq!(
            peer.requests(),
            [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN, ROLLED_BACK]
        );
    }
}

#[tokio::test]
async fn a_lost_commit_reply_closes_the_client_and_nothing_is_replayed() {
    // The socket is closed, the reply does not come in time, or it makes no sense.
    for reply in [None, Some(NO_REPLY), Some("00fffffb00")] {
        let mut replies = vec![EVALUATED, DONE_IN_TRANSACTION];
        replies.extend(reply);
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        let mut tx = client.transaction().unwrap();
        tx.execute(SQL, &[]).await.unwrap();
        tx.commit().await.unwrap_err();
        assert!(client.auto_commit());
        assert_closed(&mut client).await;
        assert_eq!(
            peer.requests(),
            [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN]
        );
    }
}

#[tokio::test]
async fn a_commit_or_rollback_dropped_half_way_closes_the_client() {
    for (commit, sent) in [(true, END_TRAN), (false, ROLLED_BACK)] {
        let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, NO_REPLY]);
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        let mut tx = client.transaction().unwrap();
        tx.execute(SQL, &[]).await.unwrap();
        let end = async {
            if commit {
                tx.commit().await
            } else {
                tx.rollback().await
            }
        };
        let ended = tokio::time::timeout(Duration::from_millis(200), end).await;
        assert!(ended.is_err(), "it must still wait for the reply");
        assert!(client.auto_commit() && client.in_transaction());
        assert_closed(&mut client).await;
        assert_eq!(peer.requests(), [PREPARE_AND_EXECUTE, CLOSE_HANDLE, sent]);
    }
}

#[tokio::test]
async fn a_commit_dropped_before_it_starts_is_a_rollback() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, DONE, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut tx = client.transaction().unwrap();
    tx.execute(SQL, &[]).await.unwrap();
    drop(tx.commit()); // never polled
    assert!(client.auto_commit() && client.in_transaction() && !client.is_closed());
    let _ = client.ping().await;
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            ROLLED_BACK,
            GET_DB_VERSION
        ]
    );
}

#[tokio::test]
async fn a_borrowed_statement_closes_its_handle_once() {
    let peer = start(&[
        PREPARED,
        EXECUTED,
        EVALUATED_ROW,
        EXECUTED,
        EVALUATED_ROW,
        DONE,
        PREPARED,
        DONE,
        PREPARED,
        DONE,
    ]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut statement = client.statement(SQL).await.unwrap();
    for _ in 0..2 {
        assert_eq!(statement.query(&[]).await.unwrap().len(), 1);
    }
    statement.close().await.unwrap();
    // Closed before the next PREPARE.
    drop(client.statement(SQL).await.unwrap());
    let statement = client.statement(SQL).await.unwrap();
    statement.close().await.unwrap();
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [
            PREPARE,
            EXECUTE,
            FETCH,
            EXECUTE,
            FETCH,
            CLOSE_HANDLE,
            PREPARE,
            CLOSE_HANDLE,
            PREPARE,
            CLOSE_HANDLE
        ]
    );
}

#[tokio::test]
async fn an_owed_rollback_goes_before_an_owed_close() {
    let peer = start(&[PREPARED, DONE, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut tx = client.transaction().unwrap();
    let mut statement = tx.statement(SQL).await.unwrap();
    // One value for a statement without placeholders: refused before it is sent.
    statement.execute(&[Value::Int(1)]).await.unwrap_err();
    drop(statement);
    drop(tx);
    // PREPARE alone already opens the transaction on the server.
    assert!(client.in_transaction());
    let _ = client.ping().await;
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE, ROLLED_BACK, CLOSE_HANDLE, GET_DB_VERSION]
    );
}

#[tokio::test]
async fn a_statement_in_a_transaction_closes_before_the_commit() {
    let peer = start(&[PREPARED, EXECUTED, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut tx = client.transaction().unwrap();
    let mut statement = tx.statement(SQL).await.unwrap();
    assert_eq!(statement.execute(&[]).await.unwrap(), 1);
    drop(statement);
    tx.commit().await.unwrap();
    client.close().await.unwrap();
    assert_eq!(peer.requests(), [PREPARE, EXECUTE, CLOSE_HANDLE, END_TRAN]);
}

/// The peer closes the socket instead of answering the close request, refuses it, or sends a
/// reply that makes no sense. The handle may still be open, so the session ends.
const FAILED_CLOSE: [Option<&str>; 3] = [None, Some(REFUSED), Some("00fffffb00")];

fn is_connection_closed<T>(result: &Result<T, Error>) -> bool {
    matches!(result, Err(Error::ConnectionClosed))
}

#[tokio::test]
async fn a_request_is_not_sent_when_the_owed_close_fails() {
    for reply in FAILED_CLOSE {
        let mut replies = vec![PREPARED];
        replies.extend(reply);
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        drop(client.statement(SQL).await.unwrap());
        assert!(!client.is_closed());
        // The caller sees why its request was not sent.
        let result = client.execute(SQL, &[]).await;
        assert!(
            result.is_err() && !is_connection_closed(&result),
            "{result:?}"
        );
        assert_closed(&mut client).await;
        assert_eq!(peer.requests(), [PREPARE, CLOSE_HANDLE]);
    }
}

#[tokio::test]
async fn a_failed_explicit_close_closes_the_client() {
    for reply in FAILED_CLOSE {
        let mut replies = vec![PREPARED];
        replies.extend(reply);
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        let statement = client.statement(SQL).await.unwrap();
        statement.close().await.unwrap_err();
        assert_closed(&mut client).await;
        assert_eq!(peer.requests(), [PREPARE, CLOSE_HANDLE]);
    }
}

#[tokio::test]
async fn a_transaction_is_not_committed_after_a_failed_close() {
    let peer = start(&[PREPARED, EXECUTED, REFUSED]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut tx = client.transaction().unwrap();
    let mut statement = tx.statement(SQL).await.unwrap();
    statement.execute(&[]).await.unwrap();
    drop(statement);
    assert_refused(tx.commit().await);
    assert_closed(&mut client).await;
    // The server rolls back when the socket closes.
    assert_eq!(peer.requests(), [PREPARE, EXECUTE, CLOSE_HANDLE]);
}

#[tokio::test]
async fn a_failed_close_of_a_statement_from_prepare_leaves_the_client_open() {
    let peer = start(&[PREPARED, REFUSED, REFUSED]);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut statement = client.prepare(SQL).await.unwrap();
    statement.close(&mut client).await.unwrap();
    assert!(!client.is_closed());
    assert_refused(client.execute(SQL, &[]).await);
    client.close().await.unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE, CLOSE_HANDLE, PREPARE_AND_EXECUTE]
    );
}
