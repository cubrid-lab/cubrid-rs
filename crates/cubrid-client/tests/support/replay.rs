//! Serves a recorded CAS session, checking every request byte and fragmenting
//! every reply. Shared by the sync and Tokio replay tests.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

const SESSION: &str = include_str!("../fixtures/session-11.4.hex");

/// What the scenario must observe, identically in both clients.
pub const EXPECTED: &[&str] = &[
    "insert 1",
    "insert 1",
    "insert 1",
    r#"rows [[Int(1), String("alpha"), Double(1.5)], [Int(2), String("o'quote ?"), Null], [Int(3), Null, Double(-2.25)]]"#,
    "fetched 60 last id Some(Int(60))",
    "server error -493",
    "server error -670",
    "dropped",
];

/// Replies of the broker handshake and open-database, before any SQL.
pub const HANDSHAKE_REPLIES: usize = 2;

#[derive(Clone, Copy, PartialEq)]
pub enum Fault {
    None,
    /// Send half of reply number `n`, then end the stream.
    Cut(usize),
    /// Send half of reply number `n`, then stay silent.
    Stall(usize),
}

fn chunks() -> Vec<(bool, Vec<u8>)> {
    SESSION
        .lines()
        .map(|line| {
            let (side, hex) = line.split_once(' ').expect("`C <hex>` or `S <hex>`");
            let bytes = (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex"))
                .collect();
            (side == "S", bytes)
        })
        .collect()
}

/// Number of replies in the recording.
pub fn replies() -> usize {
    chunks().iter().filter(|(server, _)| *server).count()
}

pub struct Peer {
    pub dsn: String,
    outcome: mpsc::Receiver<Result<usize, String>>,
}

impl Peer {
    /// Wait for the client to close the socket. Fails if a request differed
    /// from the recording; returns the bytes sent after the last replayed one.
    pub fn extra_bytes(&self) -> usize {
        self.outcome
            .recv_timeout(Duration::from_secs(10))
            .expect("replay peer finished")
            .expect("request matches the recording")
    }
}

pub fn start(fault: Fault) -> Peer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dsn = format!(
        "cubrid://dba:@127.0.0.1:{}/testdb?timeout=2",
        listener.local_addr().unwrap().port()
    );
    let (tx, outcome) = mpsc::channel();
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        let _ = tx.send(serve(&mut sock, fault));
    });
    Peer { dsn, outcome }
}

fn serve(sock: &mut TcpStream, fault: Fault) -> Result<usize, String> {
    sock.set_nodelay(true).map_err(|e| e.to_string())?;
    let mut reply = 0;
    for (index, (from_server, bytes)) in chunks().into_iter().enumerate() {
        if !from_server {
            let mut got = vec![0; bytes.len()];
            sock.read_exact(&mut got)
                .map_err(|e| format!("chunk {index}: {e}"))?;
            if got != bytes {
                return Err(format!(
                    "chunk {index}: sent {got:02x?}, recorded {bytes:02x?}"
                ));
            }
            continue;
        }
        let number = reply;
        reply += 1;
        if fault == Fault::Cut(number) || fault == Fault::Stall(number) {
            let _ = sock.write_all(&bytes[..bytes.len() / 2]);
            if fault == Fault::Cut(number) {
                let _ = sock.shutdown(std::net::Shutdown::Write);
            }
            break;
        }
        // Split the length prefix and header into tiny pieces, the rest into
        // larger ones, so no read can assume one segment per frame.
        let (head, tail) = bytes.split_at(bytes.len().min(24));
        for piece in head.chunks(3).chain(tail.chunks(997)) {
            sock.write_all(piece).map_err(|e| e.to_string())?;
            sock.flush().map_err(|e| e.to_string())?;
        }
    }
    let mut rest = Vec::new();
    let _ = sock.read_to_end(&mut rest);
    Ok(rest.len())
}
