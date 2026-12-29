//! An in-process CAS peer that sends given replies and records the requests. Shared by the
//! sync and Tokio suites, so both clients face the same bytes.

// Each suite uses only some of the replies and function codes.
#![allow(dead_code)]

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
/// The same two replies for `EVALUATE JSON_OBJECT('a', 1)`. The server sends the JSON text
/// without a type, so the value cannot be decoded. It has committed here too.
pub const EVALUATED_JSON: &str =
    "01fffffb00000007ffffffff0e0000000000000000018500000000000000000000010000000001000000\
    000100000000000100000000000000000000000100000000010e00000001000000000000000000000000\
    0000000000fffffffe";
pub const EVALUATED_JSON_ROW: &str =
    "00fffffb0000000000000001000000010000000000000000000000087b2261223a317d0001";
/// Success of a request that returns nothing, with a transaction open and without.
pub const DONE_IN_TRANSACTION: &str = "01fffffb00000000";
pub const DONE: &str = "00fffffb00000000";
/// COMMIT refused: `[negative reply code] [error code] [message]`.
pub const COMMIT_REFUSED: &str = "00fffffbfffffffeffffffbc6e6f00";
/// The same for any other request, which the server refuses in the same form.
pub const REFUSED: &str = COMMIT_REFUSED;
/// Not a reply: the peer keeps the socket open and never answers this request.
pub const NO_REPLY: &str = "";
/// PREPARE_AND_EXECUTE of `SELECT SEQUENCE{SEQUENCE{1}}`. The row holds a collection inside
/// a collection, which the decoder refuses.
pub const NESTED: &str =
    "00fffffb00000004ffffffff15000000000000000001e012000000000000000000067b7b317d7d000000\
    000100000000010000000000010000000000000000000000010000000001150000000100000000000000\
    00000000000000000000fffffffe00000000000000010000000100000000000000000000001612000000\
    010000000d0800000001000000040000000101";
/// PREPARE of the same statement, and EXECUTE of the prepared statement.
pub const NESTED_PREPARED: &str =
    "01fffffb00000001ffffffff15000000000000000001e012000000000000000000067b7b317d7d000000\
    000100000000010000000000010000000000000000";
pub const NESTED_EXECUTED: &str =
    "00fffffb00000001000000000115000000010000000000000000000000000000000000fffffffe000000\
    00000000010000000100000000000000000000001612000000010000000d080000000100000004000000\
    0101";
/// PREPARE of the same statement, with the end of its column description missing.
pub const PREPARED_CUT_SHORT: &str =
    "01fffffb00000004ffffffff15000000000000000001e012000000000000000000067b7b317d7d0000";
/// PREPARE_AND_EXECUTE of `SELECT s FROM t ORDER BY id` with the rows `{1}` and `{{1}}`. The
/// recorded reply held both. Here the second row was moved to a FETCH reply, as the server
/// does for a result that is too large for one reply.
pub const FIRST_ROW: &str =
    "00fffffb00000005ffffffff15000000000000000001e500000000000000000000027300000000010000\
    0000116462612e72735f70726f62655f3131380000000000054e554c4c00000000000000000000000200\
    0000000115000000020000000000000000000000000000000000fffffffe000000000000000100000001\
    00000000000000000000000d08000000010000000400000001";
pub const NESTED_SECOND_ROW: &str =
    "00fffffb00000000000000010000000200000000000000000000001612000000010000000d0800000001\
    000000040000000101";

/// The same reply with a transaction still open. The server sends it like this when more
/// rows remain to be fetched.
pub fn in_transaction(reply: &str) -> String {
    format!("01{}", &reply[2..])
}

/// Function codes of the requests that the tests expect.
pub const END_TRAN: u8 = 1;
/// Recorded for an END_TRAN that rolls back, so `END_TRAN` in a test means COMMIT.
pub const ROLLED_BACK: u8 = 101;
pub const PREPARE: u8 = 2;
pub const EXECUTE: u8 = 3;
pub const CLOSE_HANDLE: u8 = 6;
pub const FETCH: u8 = 8;
pub const GET_DB_VERSION: u8 = 15;
pub const PREPARE_AND_EXECUTE: u8 = 41;

pub struct Peer {
    pub dsn: String,
    requests: mpsc::Receiver<Vec<Vec<u8>>>,
}

impl Peer {
    /// The function codes received, once the client has closed the socket. CON_CLOSE is
    /// left out.
    pub fn requests(self) -> Vec<u8> {
        self.bodies().iter().map(|body| code(body)).collect()
    }

    /// The same requests, each from its function code on.
    pub fn bodies(self) -> Vec<Vec<u8>> {
        self.requests
            .recv_timeout(Duration::from_secs(5))
            .expect("the client closes the socket, and only the handle that is open")
    }
}

/// The function code of a request, or `ROLLED_BACK`.
pub fn code(body: &[u8]) -> u8 {
    match body[0] {
        // The argument of END_TRAN follows the code and a length: 1 commits, 2 rolls back.
        END_TRAN if body[5] != 1 => ROLLED_BACK,
        code => code,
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

        let mut bodies = Vec::new();
        let mut replies = replies.into_iter();
        let mut head = [0; 8];
        let mut open_handle = Vec::new();
        while sock.read_exact(&mut head).is_ok() {
            let length = u32::from_be_bytes([head[0], head[1], head[2], head[3]]);
            let mut body = vec![0; length as usize];
            if sock.read_exact(&mut body).is_err() || body[0] == 31 {
                break; // 31 is CON_CLOSE
            }
            bodies.push(body.clone());
            let Some(reply) = replies.next() else { break };
            if reply.is_empty() {
                continue; // NO_REPLY
            }
            match body[0] {
                // The handle follows CAS_INFO in the reply that opens it.
                PREPARE | PREPARE_AND_EXECUTE => open_handle = reply[4..8].to_vec(),
                // It is the first argument, after the function code and a length.
                CLOSE_HANDLE => assert_eq!(body[5..9], open_handle),
                _ => {}
            }
            let length = (reply.len() - 4) as u32;
            // One write: a second one would wait for the delayed ACK of the first.
            sock.write_all(&[&length.to_be_bytes(), &reply[..]].concat())
                .unwrap();
        }
        let _ = tx.send(bodies);
    });
    Peer { dsn, requests }
}
