//! The transaction and statement types that borrow the client: what they send, when they
//! clean up, and that nothing is sent twice.

#[path = "support/scripted_cas.rs"]
mod scripted_cas;

use std::time::{Duration, Instant};

use cubrid_client::{Client, Error};
use cubrid_protocol::request::write_prepare_and_execute;
use cubrid_protocol::value::Value;
use cubrid_protocol::ProtocolError;
use scripted_cas::*;

/// The statement behind the recorded replies. A transaction treats it like an `INSERT`.
const SQL: &str = "EVALUATE 1.50";

fn assert_refused<T: std::fmt::Debug>(result: Result<T, Error>) {
    match result {
        Err(Error::Protocol(ProtocolError::ServerError { code: -68, .. })) => {}
        other => panic!("expected the error of the server, got {other:?}"),
    }
}

fn assert_closed(client: &mut Client) {
    assert!(client.is_closed());
    let result = client.execute(SQL, &[]);
    assert!(matches!(result, Err(Error::ConnectionClosed)), "{result:?}");
}

/// The body of a PREPARE_AND_EXECUTE request, from the function code on.
fn body(auto_commit: bool) -> Vec<u8> {
    write_prepare_and_execute(SQL, auto_commit, &[0; 4])[8..].to_vec()
}

#[test]
fn a_committed_transaction_runs_with_auto_commit_off_and_restores_it() {
    let mut replies = vec![EVALUATED, DONE_IN_TRANSACTION, DONE];
    // With auto-commit on, `execute` sends a COMMIT of its own here.
    replies.extend([EVALUATED, DONE_IN_TRANSACTION, DONE, DONE]);
    for before in [true, false] {
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).unwrap();
        client.set_auto_commit(before);
        let mut tx = client.transaction().unwrap();
        tx.execute(SQL, &[]).unwrap();
        tx.commit().unwrap();
        assert!(!client.in_transaction());
        assert_eq!(client.auto_commit(), before);

        client.execute(SQL, &[]).unwrap();
        client.commit().unwrap();
        client.close().unwrap();
        let bodies = peer.bodies();
        assert_eq!(bodies[0], body(false), "in the transaction");
        assert_eq!(bodies[3], body(before), "after the transaction");
    }
}

#[test]
fn a_transaction_without_statements_sends_nothing() {
    let peer = start(&[]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    drop(client.transaction().unwrap());
    assert!(client.auto_commit() && !client.in_transaction());
    drop(client.transaction().unwrap());
    client.close().unwrap();
    assert_eq!(peer.requests(), []);
}

#[test]
fn an_early_return_rolls_back_before_the_next_statement() {
    fn work(client: &mut Client) -> Result<(), Error> {
        let mut tx = client.transaction()?;
        tx.execute(SQL, &[])?;
        tx.execute("no SQL", &[])?;
        tx.commit()
    }
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, REFUSED, DONE, REFUSED]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    assert_refused(work(&mut client));
    assert!(client.auto_commit() && !client.in_transaction());
    assert_refused(client.execute(SQL, &[]));
    client.close().unwrap();
    assert_eq!(
        peer.requests(),
        [
            PREPARE_AND_EXECUTE,
            CLOSE_HANDLE,
            PREPARE_AND_EXECUTE,
            ROLLED_BACK,
            PREPARE_AND_EXECUTE
        ]
    );
}

#[test]
fn an_explicit_rollback_is_sent_once() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut tx = client.transaction().unwrap();
    tx.execute(SQL, &[]).unwrap();
    tx.rollback().unwrap();
    assert!(client.auto_commit() && !client.in_transaction());
    client.close().unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, ROLLED_BACK]
    );
}

#[test]
fn a_transaction_does_not_adopt_earlier_work() {
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, DONE]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    client.set_auto_commit(false);
    client.execute(SQL, &[]).unwrap();
    client.set_auto_commit(true);
    let error = client.transaction().err().unwrap().to_string();
    assert!(error.contains("open transaction"), "{error}");
    assert!(client.auto_commit() && client.in_transaction());

    client.rollback().unwrap();
    drop(client.transaction().unwrap());
    client.close().unwrap();
    assert!(matches!(
        client.transaction().err(),
        Some(Error::ConnectionClosed)
    ));
    assert_eq!(
        peer.requests(),
        [PREPARE_AND_EXECUTE, CLOSE_HANDLE, ROLLED_BACK]
    );
}

#[test]
fn a_refused_commit_is_rolled_back() {
    // The server accepts the ROLLBACK, refuses it, or closes the socket instead.
    for rollback in [Some(DONE), Some(REFUSED), None] {
        let mut replies = vec![EVALUATED, DONE_IN_TRANSACTION, COMMIT_REFUSED];
        replies.extend(rollback);
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).unwrap();
        let mut tx = client.transaction().unwrap();
        tx.execute(SQL, &[]).unwrap();
        assert_refused(tx.commit());
        assert!(client.auto_commit());
        if rollback == Some(DONE) {
            assert!(!client.is_closed() && !client.in_transaction());
            client.close().unwrap();
        } else {
            assert_closed(&mut client);
        }
        assert_eq!(
            peer.requests(),
            [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN, ROLLED_BACK]
        );
    }
}

#[test]
fn a_lost_commit_reply_closes_the_client_and_nothing_is_replayed() {
    // The socket is closed, the reply does not come in time, or it makes no sense.
    for reply in [None, Some(NO_REPLY), Some("00fffffb00")] {
        let mut replies = vec![EVALUATED, DONE_IN_TRANSACTION];
        replies.extend(reply);
        let peer = start(&replies);
        let mut client = Client::connect(&peer.dsn).unwrap();
        let mut tx = client.transaction().unwrap();
        tx.execute(SQL, &[]).unwrap();
        tx.commit().unwrap_err();
        assert!(client.auto_commit());
        assert_closed(&mut client);
        assert_eq!(
            peer.requests(),
            [PREPARE_AND_EXECUTE, CLOSE_HANDLE, END_TRAN]
        );
    }
}

#[test]
fn a_failed_rollback_closes_the_client() {
    for reply in [None, Some(REFUSED)] {
        for explicit in [true, false] {
            let mut replies = vec![EVALUATED, DONE_IN_TRANSACTION];
            replies.extend(reply);
            let peer = start(&replies);
            let mut client = Client::connect(&peer.dsn).unwrap();
            let mut tx = client.transaction().unwrap();
            tx.execute(SQL, &[]).unwrap();
            if explicit {
                tx.rollback().unwrap_err();
            } else {
                drop(tx);
            }
            assert_closed(&mut client);
            assert_eq!(
                peer.requests(),
                [PREPARE_AND_EXECUTE, CLOSE_HANDLE, ROLLED_BACK]
            );
        }
    }
}

#[test]
fn drop_waits_no_longer_than_the_timeout() {
    // The DSN of the peer has `timeout=2`.
    let peer = start(&[EVALUATED, DONE_IN_TRANSACTION, NO_REPLY]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut tx = client.transaction().unwrap();
    tx.execute(SQL, &[]).unwrap();
    let started = Instant::now();
    drop(tx);
    let waited = started.elapsed();
    assert!(
        (Duration::from_millis(1500)..Duration::from_secs(4)).contains(&waited),
        "{waited:?}"
    );
    assert_closed(&mut client);
}

#[test]
fn a_borrowed_statement_closes_its_handle_once() {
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
        REFUSED,
    ]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut statement = client.statement(SQL).unwrap();
    for _ in 0..2 {
        assert_eq!(statement.query(&[]).unwrap().len(), 1);
    }
    statement.close().unwrap();
    drop(client.statement(SQL).unwrap());
    // `close` reports the error that `drop` ignores.
    assert_refused(client.statement(SQL).unwrap().close());
    client.close().unwrap();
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

#[test]
fn a_failed_close_of_a_borrowed_statement_closes_the_client() {
    // The server refuses the request, or its reply makes no sense. `drop` cannot report
    // either, so the session must not be used again.
    for reply in [REFUSED, "00fffffb00"] {
        for explicit in [true, false] {
            let peer = start(&[PREPARED, reply]);
            let mut client = Client::connect(&peer.dsn).unwrap();
            let statement = client.statement(SQL).unwrap();
            if explicit {
                statement.close().unwrap_err();
            } else {
                drop(statement);
            }
            assert_closed(&mut client);
            assert_eq!(peer.requests(), [PREPARE, CLOSE_HANDLE]);
        }
    }
}

#[test]
fn a_transaction_is_not_committed_after_a_failed_close() {
    let peer = start(&[PREPARED, EXECUTED, REFUSED]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut tx = client.transaction().unwrap();
    let mut statement = tx.statement(SQL).unwrap();
    statement.execute(&[]).unwrap();
    drop(statement);
    assert!(matches!(tx.commit(), Err(Error::ConnectionClosed)));
    assert_closed(&mut client);
    // The server rolls back when the socket closes.
    assert_eq!(peer.requests(), [PREPARE, EXECUTE, CLOSE_HANDLE]);
}

#[test]
fn a_failed_close_of_a_statement_from_prepare_leaves_the_client_open() {
    let peer = start(&[PREPARED, REFUSED, REFUSED]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut statement = client.prepare(SQL).unwrap();
    statement.close(&mut client).unwrap();
    assert!(!client.is_closed());
    assert_refused(client.execute(SQL, &[]));
    client.close().unwrap();
    assert_eq!(
        peer.requests(),
        [PREPARE, CLOSE_HANDLE, PREPARE_AND_EXECUTE]
    );
}

#[test]
fn a_statement_in_a_transaction_closes_before_the_transaction_ends() {
    let peer = start(&[
        PREPARED,
        EXECUTED,
        DONE_IN_TRANSACTION,
        DONE,
        PREPARED,
        DONE_IN_TRANSACTION,
        DONE,
    ]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut tx = client.transaction().unwrap();
    let mut statement = tx.statement(SQL).unwrap();
    assert_eq!(statement.execute(&[]).unwrap(), 1);
    drop(statement);
    tx.commit().unwrap();

    // PREPARE alone already opens the transaction on the server.
    let mut tx = client.transaction().unwrap();
    let mut statement = tx.statement(SQL).unwrap();
    // One value for a statement without placeholders: refused before it is sent.
    statement.execute(&[Value::Int(1)]).unwrap_err();
    drop(statement);
    drop(tx);
    assert!(!client.in_transaction());
    client.close().unwrap();
    assert_eq!(
        peer.requests(),
        [
            PREPARE,
            EXECUTE,
            CLOSE_HANDLE,
            END_TRAN,
            PREPARE,
            CLOSE_HANDLE,
            ROLLED_BACK
        ]
    );
}

#[test]
fn no_cleanup_is_sent_after_a_lost_reply() {
    // The peer closes the socket instead of answering EXECUTE.
    let peer = start(&[PREPARED]);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut tx = client.transaction().unwrap();
    let mut statement = tx.statement(SQL).unwrap();
    statement.execute(&[]).unwrap_err();
    drop(statement);
    drop(tx);
    assert_closed(&mut client);
    assert_eq!(peer.requests(), [PREPARE, EXECUTE]);
}
