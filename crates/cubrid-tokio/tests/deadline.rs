//! Tokio counterpart of the sync deadline tests: same peer, same expectations.

#[path = "../../cubrid-client/tests/support/fake_cas.rs"]
mod fake_cas;

use std::time::{Duration, Instant};

use cubrid_tokio::{Client, Error};
use fake_cas::{start, Script};

fn assert_timed_out<T>(started: Instant, result: Result<T, Error>) {
    let elapsed = started.elapsed();
    match result {
        Err(Error::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::TimedOut),
        Err(other) => panic!("expected a TimedOut I/O error, got {other:?}"),
        Ok(_) => panic!("expected a timeout"),
    }
    assert!(
        elapsed >= Duration::from_millis(900),
        "too early: {elapsed:?}"
    );
    assert!(elapsed < Duration::from_secs(3), "not bounded: {elapsed:?}");
}

#[tokio::test]
async fn a_stalled_handshake_is_bounded() {
    for script in [Script::SilentHandshake, Script::TrickledOpen] {
        let peer = start(script);
        let started = Instant::now();
        assert_timed_out(started, Client::connect(&peer.dsn).await);
    }
}

#[tokio::test]
async fn a_stalled_request_retires_the_session_without_replay() {
    for script in [
        Script::SilentRequest,
        Script::PartialResponse,
        Script::SilentFetch,
    ] {
        let peer = start(script);
        let mut client = Client::connect(&peer.dsn).await.expect("handshake");
        let started = Instant::now();
        assert_timed_out(started, client.query("SELECT id FROM t", &[]).await);

        assert!(client.is_closed(), "a timed-out session must be retired");
        assert!(matches!(
            client.commit().await,
            Err(Error::ConnectionClosed)
        ));
        let extra = peer.extra_bytes.recv_timeout(Duration::from_secs(5));
        assert_eq!(extra.expect("socket closed"), 0, "nothing may follow");
    }
}
