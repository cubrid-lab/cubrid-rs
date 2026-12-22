//! A CAS broker with TLS, for the offline TLS tests of both clients.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{mpsc, Arc};
use std::thread;

use crate::tls_lib as rustls;
use rustls::pki_types::pem::PemObject;
use rustls::pki_types::{CertificateDer, PrivateKeyDer};

pub const PASSWORD: &str = "s3cret-password";

#[derive(Clone, Copy)]
pub enum Broker {
    /// TLS with the certificate for localhost; answers open-database and one request.
    Good,
    /// A certificate signed by the right CA, but for another host name.
    WrongName,
    /// Configured with `SSL=OFF`: rejects the TLS magic.
    NoSsl,
    /// Accepts the magic, then does not speak TLS.
    Plaintext,
    /// Accepts the magic, then never starts the TLS handshake.
    Silent,
}

pub fn fixture(name: &str) -> String {
    // Both crates include this file, so resolve from the workspace.
    format!(
        "{}/../cubrid-client/tests/fixtures/tls/{name}",
        env!("CARGO_MANIFEST_DIR")
    )
}

pub struct Peer {
    pub port: u16,
    /// Every byte the client put on the wire, as read below TLS.
    clear: mpsc::Receiver<Vec<u8>>,
}

impl Peer {
    pub fn dsn(&self, options: &str) -> String {
        format!(
            "cubrid://dba:{PASSWORD}@127.0.0.1:{}/testdb?timeout=2{options}",
            self.port
        )
    }

    pub fn clear_bytes(&self) -> Vec<u8> {
        self.clear
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("broker finished")
    }
}

pub fn start(broker: Broker) -> Peer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, clear) = mpsc::channel();
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = tx.send(serve(&mut sock, broker));
    });
    Peer { port, clear }
}

/// The broker's socket, remembering everything that arrives on it.
struct Tap {
    sock: TcpStream,
    seen: Vec<u8>,
}

impl Read for Tap {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.sock.read(buf)?;
        self.seen.extend_from_slice(&buf[..n]);
        Ok(n)
    }
}

impl Write for Tap {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.sock.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.sock.flush()
    }
}

fn drain(sock: &mut TcpStream, mut seen: Vec<u8>) -> Vec<u8> {
    let _ = sock.read_to_end(&mut seen);
    seen
}

fn serve(sock: &mut TcpStream, broker: Broker) -> Vec<u8> {
    let mut hello = [0u8; 10];
    sock.read_exact(&mut hello).unwrap();
    let seen = hello.to_vec();
    let certificate = match broker {
        Broker::NoSsl => {
            sock.write_all(&(-1103i32).to_be_bytes()).unwrap();
            return drain(sock, seen);
        }
        Broker::Plaintext => {
            sock.write_all(&[0; 4]).unwrap();
            let _ = sock.write_all(b"this is not a TLS server hello\r\n");
            let _ = sock.shutdown(std::net::Shutdown::Write);
            return drain(sock, seen);
        }
        Broker::Silent => {
            sock.write_all(&[0; 4]).unwrap();
            return drain(sock, seen);
        }
        Broker::Good => "server",
        Broker::WrongName => "wrong-name",
    };
    sock.write_all(&[0; 4]).unwrap(); // no redirect

    let certs = CertificateDer::pem_file_iter(fixture(&format!("{certificate}.pem")))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    let key = PrivateKeyDer::from_pem_file(fixture(&format!("{certificate}.key"))).unwrap();
    #[allow(deprecated)]
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .unwrap();
    let session = rustls::ServerConnection::new(Arc::new(config)).unwrap();
    let tap = Tap {
        sock: sock.try_clone().unwrap(),
        seen,
    };
    let mut tls = rustls::StreamOwned::new(session, tap);

    let mut open_db = [0u8; 628];
    if tls.read_exact(&mut open_db).is_err() {
        // The client refused the certificate. Keep whatever else it sends.
        let _ = tls.sock.sock.shutdown(std::net::Shutdown::Write);
        return drain(&mut tls.sock.sock, tls.sock.seen);
    }
    let password = &open_db[64..64 + PASSWORD.len()];
    assert_eq!(
        password,
        PASSWORD.as_bytes(),
        "credentials arrive inside TLS"
    );
    let mut reply = vec![0, 0, 0, 24, 1, 0, 0, 0, 0, 0, 0, 0];
    let mut info = [0u8; 16];
    info[4] = 0x47;
    reply.extend_from_slice(&info);
    reply.extend_from_slice(&1i32.to_be_bytes());
    tls.write_all(&reply).unwrap();

    // One COMMIT and its reply.
    let mut len = [0u8; 4];
    if tls.read_exact(&mut len).is_ok() {
        let mut body = vec![0; u32::from_be_bytes(len) as usize + 4];
        tls.read_exact(&mut body).unwrap();
        tls.write_all(&[0, 0, 0, 4, 1, 0, 0, 0, 0, 0, 0, 0])
            .unwrap();
    }
    let mut rest = Vec::new();
    let _ = tls.read_to_end(&mut rest);
    tls.sock.seen
}
