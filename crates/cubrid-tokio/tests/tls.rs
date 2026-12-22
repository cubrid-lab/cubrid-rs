//! Tokio counterpart of `cubrid-client/tests/tls.rs`: TLS behaviour against an in-process broker, plus an opt-in live check.
//!
//! `cargo test --features tls` runs the offline cases. The live case needs a
//! broker prepared by `scripts/tls_broker.sh`.

use cubrid_tokio::{Client, Error};

#[cfg(not(feature = "tls"))]
#[tokio::test]
async fn ssl_without_the_feature_is_refused_before_connecting() {
    // Port 9 is never contacted: the error is about configuration.
    let dsn = "cubrid://dba:@127.0.0.1:9/testdb?ssl=true";
    assert!(matches!(
        Client::connect(dsn).await,
        Err(Error::InvalidDsn(_))
    ));
}

#[cfg(feature = "tls")]
use tokio_rustls::rustls as tls_lib;
#[cfg(feature = "tls")]
#[path = "../../cubrid-client/tests/support/fake_tls.rs"]
mod fake_tls;

#[cfg(feature = "tls")]
mod enabled {
    use super::*;
    use crate::fake_tls::{fixture, start, Broker, PASSWORD};

    async fn refused(broker: Broker, options: &str) -> Error {
        let peer = start(broker);
        let error = match Client::connect(&peer.dsn(options)).await {
            Ok(_) => panic!("the connection must be refused"),
            Err(error) => error,
        };
        let clear = peer.clear_bytes();
        assert!(
            clear.starts_with(b"CUBRS"),
            "the capture saw the connection"
        );
        let leaked = clear
            .windows(PASSWORD.len())
            .any(|w| w == PASSWORD.as_bytes());
        assert!(!leaked, "credentials left the client in clear text");
        error
    }

    fn trusting(ca: &str) -> String {
        format!("&ssl=true&ssl_ca={}", fixture(ca))
    }

    #[tokio::test]
    async fn a_trusted_certificate_connects_and_works() {
        let peer = start(Broker::Good);
        let mut client = Client::connect(&peer.dsn(&trusting("ca.pem")))
            .await
            .unwrap();
        client.commit().await.unwrap();
        client.close().await.unwrap();
        assert_eq!(&peer.clear_bytes()[..5], b"CUBRS");
    }

    #[tokio::test]
    async fn untrusted_or_misnamed_certificates_are_refused() {
        for (broker, options) in [
            (Broker::Good, trusting("other-ca.pem")),
            (Broker::Good, "&ssl=true".to_string()), // public roots only
            (Broker::WrongName, trusting("ca.pem")),
        ] {
            match refused(broker, &options).await {
                Error::Io(e) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidData, "{e}"),
                other => panic!("expected a certificate error, got {other:?}"),
            }
        }
    }

    #[tokio::test]
    async fn a_broker_without_tls_is_never_used_in_clear_text() {
        assert!(matches!(
            refused(Broker::NoSsl, &trusting("ca.pem")).await,
            Error::ServerError { code: -1103, .. }
        ));
        assert!(matches!(
            refused(Broker::Plaintext, &trusting("ca.pem")).await,
            Error::Io(_)
        ));
    }

    #[tokio::test]
    async fn a_stalled_tls_handshake_is_bounded() {
        match refused(Broker::Silent, &trusting("ca.pem")).await {
            Error::Io(e) => assert_eq!(e.kind(), std::io::ErrorKind::TimedOut),
            other => panic!("expected a timeout, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn a_missing_or_empty_ca_file_is_an_error() {
        for path in ["/nonexistent/ca.pem".to_string(), fixture("README.md")] {
            let dsn = format!("cubrid://dba:@127.0.0.1:9/testdb?ssl=true&ssl_ca={path}");
            match Client::connect(&dsn).await {
                Err(Error::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::InvalidInput),
                Err(other) => panic!("unexpected error {other:?}"),
                Ok(_) => panic!("connected without trust roots"),
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_blocking_ca_file_does_not_stall_the_runtime() {
        // A FIFO with no writer blocks whoever opens it.
        let fifo = std::env::temp_dir().join(format!("cubrid-ca-fifo-{}", std::process::id()));
        let made = std::process::Command::new("mkfifo").arg(&fifo).status();
        assert!(made.expect("mkfifo").success());
        let dsn = format!(
            "cubrid://dba:@127.0.0.1:9/testdb?timeout=1&ssl=true&ssl_ca={}",
            fifo.display()
        );
        // On this single-threaded runtime the deadline can only fire if the
        // read happens elsewhere.
        let result = Client::connect(&dsn).await;
        // Release the blocked reader so the runtime can shut down.
        drop(std::fs::OpenOptions::new().write(true).open(&fifo));
        let _ = std::fs::remove_file(&fifo);
        match result {
            Err(Error::Io(e)) => assert_eq!(e.kind(), std::io::ErrorKind::TimedOut),
            Err(other) => panic!("expected a timeout, got {other:?}"),
            Ok(_) => panic!("connected without trust roots"),
        }
    }

    #[tokio::test]
    #[ignore = "requires a TLS broker; see scripts/tls_broker.sh"]
    async fn live_tls_broker() {
        let url = std::env::var("CUBRID_TLS_URL").expect("CUBRID_TLS_URL with ssl=true&ssl_ca=...");
        let mut client = Client::connect(&url)
            .await
            .expect("verified TLS connection");
        let rows = client
            .query("SELECT 1 + 1 FROM db_root WHERE 1 = ?", &[1.into()])
            .await
            .expect("query over TLS");
        assert_eq!(rows.len(), 1);
        client.commit().await.expect("commit over TLS");
        client.close().await.expect("close");

        // The same target without any option.
        let plain = url.split('?').next().unwrap().to_string();
        assert!(
            matches!(
                Client::connect(&plain).await,
                Err(Error::ServerError { code: -1103, .. })
            ),
            "an SSL=ON broker rejects plain clients"
        );
        let public_roots = format!("{plain}?ssl=true");
        assert!(
            matches!(Client::connect(&public_roots).await, Err(Error::Io(_))),
            "a private CA is not trusted by default"
        );
    }
}
