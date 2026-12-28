//! An in-process CAS peer that sends given replies and records the requests. Shared by the
//! sync and Tokio suites, so both clients face the same bytes.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// Replies recorded from CUBRID 11.4.7, starting at CAS_INFO. The first byte is 1 while a
/// transaction is open on the session.
///
/// PREPARE_AND_EXECUTE of `EVALUATE 1.50`: one row, one column without a type. The server
/// does not send the row here, and does not commit, although auto-commit is on.
pub const EVALUATED: &str = "01fffffb00000001ffffffff0e0000000000000000018500000000000000000000\
    010000000001000000000100000000000100000000000000000000000100000000010e00000001000000000000\
    0000000000000000000000fffffffe";
/// FETCH of its row. The value carries its own type, NUMERIC. The server has now committed.
pub const EVALUATED_ROW: &str =
    "00fffffb0000000000000001000000010000000000000000000000078507312e35300001";
/// PREPARE of the same statement.
pub const PREPARED: &str = "01fffffb00000001ffffffff0e00000000000000000185000000000000000000000\
    1000000000100000000010000000000010000000000000000";
/// EXECUTE of the prepared statement: the end of `EVALUATED`, from the row count on.
pub const EXECUTED: &str =
    "01fffffb0000000100000000010e000000010000000000000000000000000000000000fffffffe";
/// Success of a request that returns nothing, with a transaction open and without.
pub const DONE_IN_TRANSACTION: &str = "01fffffb00000000";
pub const DONE: &str = "00fffffb00000000";
/// COMMIT refused: `[negative reply code] [error code] [message]`.
pub const COMMIT_REFUSED: &str = "00fffffbfffffffeffffffbc6e6f00";

/// Function codes of the requests that the tests expect.
pub const END_TRAN: u8 = 1;
pub const PREPARE: u8 = 2;
pub const EXECUTE: u8 = 3;
pub const CLOSE_HANDLE: u8 = 6;
pub const FETCH: u8 = 8;
pub const PREPARE_AND_EXECUTE: u8 = 41;

pub struct Peer {
    pub dsn: String,
    requests: mpsc::Receiver<Vec<u8>>,
}

impl Peer {
    /// The function codes received, once the client has closed the socket. CON_CLOSE is
    /// left out.
    pub fn requests(self) -> Vec<u8> {
        self.requests
            .recv_timeout(Duration::from_secs(5))
            .expect("the client closes the socket")
    }
}

fn unhex(text: &str) -> Vec<u8> {
    (0..text.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&text[i..i + 2], 16).unwrap())
        .collect()
}

/// Accept one client, answer request `n` with `replies[n]`, then close.
pub fn start(replies: &[&str]) -> Peer {
    let replies: Vec<Vec<u8>> = replies.iter().map(|r| unhex(r)).collect();
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dsn = format!(
        "cubrid://dba:@127.0.0.1:{}/testdb?timeout=2",
        listener.local_addr().unwrap().port()
    );
    let (tx, requests) = mpsc::channel();
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        sock.read_exact(&mut [0; 10]).unwrap(); // broker handshake
        sock.write_all(&[0; 4]).unwrap(); // no redirect
        sock.read_exact(&mut [0; 628]).unwrap(); // OPEN_DATABASE
        let mut opened = vec![0, 0, 0, 24, 0, 255, 255, 251, 0, 0, 0, 0];
        opened.extend_from_slice(&[0, 0, 0, 0, 0x47]); // broker information, protocol 7
        opened.extend_from_slice(&[0; 11]);
        opened.extend_from_slice(&[0, 0, 0, 1]); // session id
        sock.write_all(&opened).unwrap();

        let mut codes = Vec::new();
        let mut replies = replies.into_iter();
        let mut head = [0; 8];
        while sock.read_exact(&mut head).is_ok() {
            let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
            let mut body = vec![0; length as usize];
            if sock.read_exact(&mut body).is_err() || body[0] == 31 {
                break; // 31 is CON_CLOSE
            }
            codes.push(body[0]);
            let Some(reply) = replies.next() else { break };
            let length = (reply.len() - 4) as u32;
            sock.write_all(&length.to_be_bytes()).unwrap();
            sock.write_all(&reply).unwrap();
        }
        let _ = tx.send(codes);
    });
    Peer { dsn, requests }
}
