//! Replays a session recorded from CUBRID 11.4 (see docs/DEVELOPMENT_SETUP.md).
//! `cubrid-tokio/tests/replay.rs` is the async counterpart.

#[path = "support/replay.rs"]
mod replay;
#[path = "support/scenario.rs"]
mod scenario;

use cubrid_client::{Client, Error};
use cubrid_protocol::value::Value;
use replay::{replies, start, Fault, EXPECTED, HANDSHAKE_REPLIES};

#[test]
fn the_recorded_session_replays() {
    let peer = start(Fault::None);
    let mut client = Client::connect(&peer.dsn).unwrap();
    let mut log = Vec::new();
    scenario::run(&mut client, &mut log).unwrap();
    client.close().unwrap();
    assert_eq!(log, EXPECTED);
    assert_eq!(peer.extra_bytes(), 0);
}

#[test]
fn a_reply_cut_anywhere_retires_the_session_without_retry() {
    for n in 0..replies() {
        let peer = start(Fault::Cut(n));
        let client = Client::connect(&peer.dsn);
        if n < HANDSHAKE_REPLIES {
            assert!(client.is_err(), "reply {n}");
        } else {
            let mut client = client.unwrap();
            let mut log = Vec::new();
            // A lost reply to a cleanup request is not an error by itself, so
            // the last one may let the scenario finish.
            let result = scenario::run(&mut client, &mut log);
            assert!(result.is_err() || n == replies() - 1, "reply {n}");
            assert_eq!(log, EXPECTED[..log.len()], "reply {n}");
            assert!(client.is_closed(), "reply {n}");
            assert!(matches!(client.commit(), Err(Error::ConnectionClosed)));
        }
        assert_eq!(peer.extra_bytes(), 0, "reply {n}: nothing may follow");
    }
}

#[test]
fn a_statement_from_an_interrupted_session_sends_nothing() {
    // Replies 2..=6: DROP, its close, CREATE, its close, PREPARE; 7 is EXECUTE.
    for (fault, kind) in [
        (Fault::Cut(7), std::io::ErrorKind::UnexpectedEof),
        (Fault::Stall(7), std::io::ErrorKind::TimedOut),
    ] {
        let peer = start(fault);
        let mut client = Client::connect(&peer.dsn).unwrap();
        client
            .execute("DROP TABLE IF EXISTS replay_t", &[])
            .unwrap();
        client
            .execute(
                "CREATE TABLE replay_t (id INT PRIMARY KEY, name VARCHAR(40), score DOUBLE)",
                &[],
            )
            .unwrap();
        let mut insert = client
            .prepare("INSERT INTO replay_t VALUES (?, ?, ?)")
            .unwrap();
        let row = [Value::Int(1), Value::from("alpha"), Value::Double(1.5)];
        match insert.execute(&mut client, &row) {
            Err(Error::Io(e)) => assert_eq!(e.kind(), kind),
            other => panic!("expected {kind:?}, got {other:?}"),
        }
        assert!(matches!(
            insert.execute(&mut client, &row),
            Err(Error::ConnectionClosed)
        ));
        insert.close(&mut client).unwrap();
        drop(client);
        assert_eq!(peer.extra_bytes(), 0, "no retry and no stale close");
    }
}
