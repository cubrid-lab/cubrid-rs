//! Replays a session recorded from CUBRID 11.4 (see docs/DEVELOPMENT_SETUP.md).
//! Same fixture and expectations as `cubrid-client/tests/replay.rs`.

#[path = "../../cubrid-client/tests/support/replay.rs"]
mod replay;
#[path = "support/scenario.rs"]
mod scenario;

use cubrid_protocol::value::Value;
use cubrid_tokio::{Client, Error};
use replay::{replies, start, Fault, EXPECTED, HANDSHAKE_REPLIES};

#[tokio::test]
async fn the_recorded_session_replays() {
    let peer = start(Fault::None);
    let mut client = Client::connect(&peer.dsn).await.unwrap();
    let mut log = Vec::new();
    scenario::run(&mut client, &mut log).await.unwrap();
    client.close().await.unwrap();
    assert_eq!(log, EXPECTED);
    assert_eq!(peer.extra_bytes(), 0);
}

#[tokio::test]
async fn a_reply_cut_anywhere_retires_the_session_without_retry() {
    for n in 0..replies() {
        let peer = start(Fault::Cut(n));
        let client = Client::connect(&peer.dsn).await;
        if n < HANDSHAKE_REPLIES {
            assert!(client.is_err(), "reply {n}");
        } else {
            let mut client = client.unwrap();
            let mut log = Vec::new();
            // A lost reply to a cleanup request is not an error by itself, so
            // the last one may let the scenario finish.
            let result = scenario::run(&mut client, &mut log).await;
            assert!(result.is_err() || n == replies() - 1, "reply {n}");
            assert_eq!(log, EXPECTED[..log.len()], "reply {n}");
            assert!(client.is_closed(), "reply {n}");
            assert!(matches!(
                client.commit().await,
                Err(Error::ConnectionClosed)
            ));
        }
        assert_eq!(peer.extra_bytes(), 0, "reply {n}: nothing may follow");
    }
}

#[tokio::test]
async fn a_statement_from_an_interrupted_session_sends_nothing() {
    // Replies 2..=6: DROP, its close, CREATE, its close, PREPARE; 7 is EXECUTE.
    for (fault, kind) in [
        (Fault::Cut(7), std::io::ErrorKind::UnexpectedEof),
        (Fault::Stall(7), std::io::ErrorKind::TimedOut),
    ] {
        let peer = start(fault);
        let mut client = Client::connect(&peer.dsn).await.unwrap();
        client
            .execute("DROP TABLE IF EXISTS replay_t", &[])
            .await
            .unwrap();
        client
            .execute(
                "CREATE TABLE replay_t (id INT PRIMARY KEY, name VARCHAR(40), score DOUBLE)",
                &[],
            )
            .await
            .unwrap();
        let mut insert = client
            .prepare("INSERT INTO replay_t VALUES (?, ?, ?)")
            .await
            .unwrap();
        let row = [Value::Int(1), Value::from("alpha"), Value::Double(1.5)];
        match insert.execute(&mut client, &row).await {
            Err(Error::Io(e)) => assert_eq!(e.kind(), kind),
            other => panic!("expected {kind:?}, got {other:?}"),
        }
        assert!(matches!(
            insert.execute(&mut client, &row).await,
            Err(Error::ConnectionClosed)
        ));
        insert.close(&mut client).await.unwrap();
        drop(client);
        assert_eq!(peer.extra_bytes(), 0, "no retry and no stale close");
    }
}
