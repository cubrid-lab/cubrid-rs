//! A minimal in-process CAS peer for deadline tests. Shared by the sync and
//! Tokio suites so both face the same bytes.

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

/// What the peer does once the client has connected.
#[derive(Clone, Copy)]
pub enum Script {
    /// Never answer the broker handshake.
    SilentHandshake,
    /// Answer the redirect, then trickle the open-database reply.
    TrickledOpen,
    /// Complete the handshake, then never answer a request.
    SilentRequest,
    /// Complete the handshake, then send half a response frame.
    PartialResponse,
    /// Return one row of two for the query, then never answer the FETCH.
    SilentFetch,
}

/// A running peer: its DSN (with `timeout=1`) and, once the client closes the
/// socket, the number of bytes it sent after the stalled request.
pub struct Peer {
    pub dsn: String,
    pub extra_bytes: mpsc::Receiver<usize>,
}

pub fn start(script: Script) -> Peer {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let dsn = format!(
        "cubrid://dba:@127.0.0.1:{}/testdb?timeout=1",
        listener.local_addr().unwrap().port()
    );
    let (tx, extra_bytes) = mpsc::channel();
    thread::spawn(move || {
        let (mut sock, _) = listener.accept().unwrap();
        serve(&mut sock, script);
        let mut rest = Vec::new();
        let _ = sock.read_to_end(&mut rest);
        let _ = tx.send(rest.len());
    });
    Peer { dsn, extra_bytes }
}

fn read_request(sock: &mut TcpStream) {
    let mut len = [0u8; 4];
    sock.read_exact(&mut len).unwrap();
    let mut body = vec![0u8; u32::from_be_bytes(len) as usize + 4];
    sock.read_exact(&mut body).unwrap();
}

fn serve(sock: &mut TcpStream, script: Script) {
    let mut hello = [0u8; 10];
    sock.read_exact(&mut hello).unwrap();
    if matches!(script, Script::SilentHandshake) {
        return;
    }
    sock.write_all(&[0, 0, 0, 0]).unwrap(); // no redirect
    let mut open_db = [0u8; 628];
    sock.read_exact(&mut open_db).unwrap();

    let mut reply = vec![0, 0, 0, 24, 1, 0, 0, 0, 0, 0, 0, 0];
    let mut broker = [0u8; 16];
    broker[4] = 0x47; // protocol version 7
    reply.extend_from_slice(&broker);
    reply.extend_from_slice(&1i32.to_be_bytes()); // session id
    if matches!(script, Script::TrickledOpen) {
        // Every byte arrives well inside the timeout; the whole reply does not.
        for byte in reply {
            thread::sleep(Duration::from_millis(200));
            if sock.write_all(&[byte]).is_err() {
                return;
            }
        }
        return;
    }
    sock.write_all(&reply).unwrap();

    match script {
        Script::SilentRequest => read_request(sock),
        Script::PartialResponse => {
            read_request(sock);
            sock.write_all(&[0, 0, 0, 8, 0, 0, 0, 0, 1, 2]).unwrap();
        }
        Script::SilentFetch => {
            read_request(sock);
            sock.write_all(&first_batch()).unwrap();
            read_request(sock); // FETCH
        }
        Script::SilentHandshake | Script::TrickledOpen => unreachable!(),
    }
}

/// PREPARE_AND_EXECUTE reply: a SELECT of one INT column with 2 rows in total,
/// of which only the first is included.
fn first_batch() -> Vec<u8> {
    fn int(out: &mut Vec<u8>, v: i32) {
        out.extend_from_slice(&v.to_be_bytes());
    }
    fn text(out: &mut Vec<u8>, v: &str) {
        int(out, v.len() as i32 + 1);
        out.extend_from_slice(v.as_bytes());
        out.push(0);
    }
    let mut body = Vec::new();
    int(&mut body, 7); // query handle
    int(&mut body, 0); // result cache lifetime
    body.push(21); // SELECT
    int(&mut body, 0); // bind count
    body.push(0); // updatable
    int(&mut body, 1); // column count
    body.push(8); // INT
    body.extend_from_slice(&0i16.to_be_bytes()); // scale
    int(&mut body, 10); // precision
    text(&mut body, "id");
    text(&mut body, "id");
    text(&mut body, "t");
    body.push(1); // nullable
    text(&mut body, ""); // default
    body.extend_from_slice(&[0; 7]); // auto-increment .. shared flags
    int(&mut body, 2); // total tuple count
    body.push(0); // cache reusable
    int(&mut body, 0); // result infos
    body.push(0); // includes column info
    int(&mut body, 0); // shard id
    int(&mut body, 0); // fetch code
    int(&mut body, 1); // tuples in this batch
    int(&mut body, 1); // row index
    body.extend_from_slice(&[0; 8]); // OID
    int(&mut body, 4); // value size
    int(&mut body, 42);

    let mut frame = (body.len() as u32).to_be_bytes().to_vec();
    frame.extend_from_slice(&[0; 4]); // CAS_INFO
    frame.extend_from_slice(&body);
    frame
}
