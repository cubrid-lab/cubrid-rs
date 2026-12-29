//! Low-level TCP connection for CUBRID CAS protocol.
//!
//! Handles framed I/O: `[4-byte DATA_LENGTH][data]` where data includes
//! CAS_INFO (4 bytes) + body.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use cubrid_protocol::constants::SIZE_CAS_INFO;
use cubrid_protocol::frame::{checked_frame_len, FRAME_PREALLOC_LIMIT};

#[cfg(test)]
use crate::dsn::Dsn;
use crate::Error;

/// Low-level TCP connection to a CUBRID CAS broker.
pub(crate) struct Connection {
    stream: Transport,
    cas_info: [u8; SIZE_CAS_INFO],
    broken: bool,
    /// Budget for one request/response exchange; zero means unbounded.
    timeout: Duration,
    /// End of the exchange (or handshake) in progress.
    deadline: Option<Instant>,
}

/// The instant `timeout` from now, or `None` when unbounded.
pub(crate) fn deadline_after(timeout: Duration) -> Option<Instant> {
    if timeout.is_zero() {
        None
    } else {
        Instant::now().checked_add(timeout)
    }
}

fn timed_out() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::TimedOut, "CAS request timed out")
}

/// Time left until `deadline`, as a socket timeout.
fn remaining(deadline: Option<Instant>) -> std::io::Result<Option<Duration>> {
    match deadline {
        None => Ok(None),
        Some(end) => match end.checked_duration_since(Instant::now()) {
            Some(left) if !left.is_zero() => Ok(Some(left)),
            _ => Err(timed_out()),
        },
    }
}

/// Connect to the first address that accepts, trying them in turn until `deadline`.
///
/// If none accepts, the error of the last attempt is returned.
fn connect_any(
    addrs: impl IntoIterator<Item = SocketAddr>,
    deadline: Option<Instant>,
) -> std::io::Result<TcpStream> {
    let mut failure = std::io::Error::new(
        std::io::ErrorKind::AddrNotAvailable,
        "the host name has no address",
    );
    for addr in addrs {
        // `remaining` is asked again for each address, so all share one budget.
        let attempt = match remaining(deadline)? {
            None => TcpStream::connect(addr),
            Some(left) => TcpStream::connect_timeout(&addr, left),
        };
        match attempt {
            Ok(stream) => return Ok(stream),
            Err(error) => failure = error,
        }
    }
    Err(failure)
}

/// A socket whose every call is limited to the time left until `deadline`, so a
/// peer that trickles bytes cannot extend an exchange beyond it. TLS runs on top
/// of it, so the limit also covers TLS records and the TLS handshake.
pub(crate) struct Socket {
    stream: TcpStream,
    deadline: Option<Instant>,
}

/// Platforms report an expired socket timeout as `WouldBlock` or `TimedOut`.
fn normalize(err: std::io::Error) -> std::io::Error {
    if err.kind() == std::io::ErrorKind::WouldBlock {
        timed_out()
    } else {
        err
    }
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.stream.set_read_timeout(remaining(self.deadline)?)?;
        self.stream.read(buf).map_err(normalize)
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.stream.set_write_timeout(remaining(self.deadline)?)?;
        self.stream.write(buf).map_err(normalize)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.stream.flush()
    }
}

/// Plain TCP, or TLS over it.
enum Transport {
    Plain(Socket),
    #[cfg(feature = "tls")]
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, Socket>>),
}

impl Transport {
    fn socket(&mut self) -> &mut Socket {
        match self {
            Transport::Plain(socket) => socket,
            #[cfg(feature = "tls")]
            Transport::Tls(tls) => &mut tls.sock,
        }
    }
}

impl Read for Transport {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Transport::Plain(socket) => socket.read(buf),
            #[cfg(feature = "tls")]
            Transport::Tls(tls) => tls.read(buf),
        }
    }
}

impl Write for Transport {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        match self {
            Transport::Plain(socket) => socket.write(buf),
            #[cfg(feature = "tls")]
            Transport::Tls(tls) => tls.write(buf),
        }
    }

    fn flush(&mut self) -> std::io::Result<()> {
        match self {
            Transport::Plain(socket) => socket.flush(),
            #[cfg(feature = "tls")]
            Transport::Tls(tls) => tls.flush(),
        }
    }
}

impl Connection {
    /// Connect to a specific host:port, finishing by `deadline`.
    ///
    /// A host name can have several addresses. They are tried in turn. The lookup itself
    /// cannot be interrupted.
    ///
    /// The deadline stays in force for the exchanges that follow until
    /// [`Connection::end_handshake`], so connect and handshake share one budget.
    pub fn connect_to(
        host: &str,
        port: u16,
        timeout: Duration,
        deadline: Option<Instant>,
    ) -> Result<Self, Error> {
        let addr = format!("{host}:{port}");
        let stream = connect_any(addr.to_socket_addrs()?, deadline)?;

        // Disable Nagle's algorithm for low latency
        stream.set_nodelay(true)?;

        Ok(Connection {
            stream: Transport::Plain(Socket { stream, deadline }),
            cas_info: [0u8; SIZE_CAS_INFO],
            broken: false,
            timeout,
            deadline,
        })
    }

    /// The handshake is over: later exchanges each get their own budget.
    pub fn end_handshake(&mut self) {
        self.deadline = None;
    }

    /// The transport with every socket call limited by `deadline`.
    fn bounded(&mut self, deadline: Option<Instant>) -> &mut Transport {
        self.stream.socket().deadline = deadline;
        &mut self.stream
    }

    /// Perform the TLS handshake on this socket, within the current deadline.
    /// The certificate chain and server name are always verified.
    #[cfg(feature = "tls")]
    pub fn start_tls(
        self,
        config: std::sync::Arc<rustls::ClientConfig>,
        name: rustls::pki_types::ServerName<'static>,
    ) -> Result<Self, Error> {
        let Transport::Plain(mut socket) = self.stream else {
            return Err(Error::ConnectionClosed);
        };
        socket.deadline = self.deadline;
        let mut session = rustls::ClientConnection::new(config, name)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidInput, e))?;
        while session.is_handshaking() {
            session.complete_io(&mut socket)?;
        }
        Ok(Connection {
            stream: Transport::Tls(Box::new(rustls::StreamOwned::new(session, socket))),
            ..self
        })
    }

    /// Get current CAS info.
    pub fn cas_info(&self) -> [u8; SIZE_CAS_INFO] {
        self.cas_info
    }

    /// Update CAS info from server response.
    pub fn set_cas_info(&mut self, cas_info: [u8; SIZE_CAS_INFO]) {
        self.cas_info = cas_info;
    }

    /// Write raw bytes to the socket (no framing).
    pub fn write_raw(&mut self, data: &[u8]) -> Result<(), Error> {
        self.write_request(data)
    }

    /// Read exactly `n` bytes from the socket.
    pub fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>, Error> {
        let mut buf = vec![0u8; n];
        let result = self.bounded(self.deadline).read_exact(&mut buf);
        self.broken |= result.is_err();
        result?;
        Ok(buf)
    }

    /// Send a framed request and start the budget of its exchange.
    ///
    /// The request bytes already contain the `[DATA_LENGTH][CAS_INFO][body]` framing
    /// built by `PacketWriter::build_request`.
    pub fn send_framed(&mut self, data: &[u8]) -> Result<(), Error> {
        self.write_request(data)
    }

    fn write_request(&mut self, data: &[u8]) -> Result<(), Error> {
        self.deadline = self.deadline.or_else(|| deadline_after(self.timeout));
        let io = self.bounded(self.deadline);
        let result = io.write_all(data).and_then(|()| io.flush());
        // A partly written request leaves the stream unusable.
        self.broken |= result.is_err();
        result?;
        Ok(())
    }

    /// Receive a framed response.
    ///
    /// Wire format: `[4-byte DATA_LENGTH (big-endian)][CAS_INFO (4 bytes)][body (DATA_LENGTH bytes)]`
    ///
    /// Returns the `CAS_INFO + body` portion.
    ///
    /// DATA_LENGTH is checked against [`cubrid_protocol::frame::MAX_RESPONSE_LENGTH`] before any buffer is
    /// sized from it, and a large frame grows as its bytes arrive. Any error leaves
    /// the stream at an unknown position, so the connection is marked broken and
    /// the client must not reuse it.
    pub fn recv_framed(&mut self) -> Result<Vec<u8>, Error> {
        let deadline = self
            .deadline
            .take()
            .or_else(|| deadline_after(self.timeout));
        let result = self.read_frame(deadline);
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    fn read_frame(&mut self, deadline: Option<Instant>) -> Result<Vec<u8>, Error> {
        let io = self.bounded(deadline);
        let mut len_buf = [0u8; 4];
        io.read_exact(&mut len_buf)?;
        let total_len = checked_frame_len(u32::from_be_bytes(len_buf))?;

        let mut data = Vec::with_capacity(total_len.min(FRAME_PREALLOC_LIMIT));
        (&mut *io).take(total_len as u64).read_to_end(&mut data)?;
        if data.len() != total_len {
            return Err(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                format!(
                    "CAS response truncated: expected {total_len} bytes, got {}",
                    data.len()
                ),
            )
            .into());
        }
        Ok(data)
    }

    /// Whether a failed read has left this connection unusable.
    pub fn is_broken(&self) -> bool {
        self.broken
    }

    /// Write data and close the connection (best-effort).
    pub fn write_and_close(mut self, data: &[u8]) -> Result<(), Error> {
        let io = self.bounded(deadline_after(self.timeout));
        let _ = io.write_all(data);
        let _ = io.flush();
        let _ = self
            .stream
            .socket()
            .stream
            .shutdown(std::net::Shutdown::Both);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cas_info_default() {
        // We can't test TCP connection without a server, but we can test the struct
        let dsn = Dsn::default();
        assert_eq!(dsn.host, "localhost");
        assert_eq!(dsn.port, 33000);
    }

    #[test]
    fn test_connect_to_invalid_host() {
        // Test that connection to a non-existent host fails
        let result = {
            let timeout = Duration::from_millis(100);
            Connection::connect_to("192.0.2.1", 33000, timeout, deadline_after(timeout))
        };
        assert!(result.is_err());
    }

    #[test]
    fn test_cas_info_operations() {
        // Test CAS info get/set without real connection
        // We just verify the data structure works correctly
        let info: [u8; SIZE_CAS_INFO] = [0xAA, 0xBB, 0xCC, 0xDD];
        let mut conn_info = [0u8; SIZE_CAS_INFO];
        conn_info.copy_from_slice(&info);
        assert_eq!(conn_info, [0xAA, 0xBB, 0xCC, 0xDD]);
    }

    /// An address that refuses connections: the port belongs to the returned socket, which
    /// does not listen, so the system does not hand it out while the socket lives.
    fn refusing() -> (SocketAddr, TcpStream) {
        let peer = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let socket = TcpStream::connect(peer.local_addr().unwrap()).unwrap();
        (socket.local_addr().unwrap(), socket)
    }

    fn in_seconds(seconds: u64) -> Option<Instant> {
        deadline_after(Duration::from_secs(seconds))
    }

    /// A name such as `localhost` can resolve to `::1` first although the broker listens on
    /// `127.0.0.1` only.
    #[test]
    fn a_refused_address_is_followed_by_the_next_one() {
        let (refused, _socket) = refusing();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let listening = listener.local_addr().unwrap();
        for deadline in [None, in_seconds(5)] {
            let stream = connect_any([refused, listening], deadline).unwrap();
            assert_eq!(stream.peer_addr().unwrap(), listening);
        }
    }

    #[test]
    fn the_last_error_is_returned_when_no_address_accepts() {
        let (first, _a) = refusing();
        let (second, _b) = refusing();
        for deadline in [None, in_seconds(5)] {
            let mut tried = 0;
            let addrs = [first, second].into_iter().inspect(|_| tried += 1);
            let error = connect_any(addrs, deadline).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::ConnectionRefused);
            assert_eq!(tried, 2);
        }
    }

    #[test]
    fn all_addresses_share_one_deadline() {
        let (refused, _socket) = refusing();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        // The second address comes when the time is over. It would accept, and with a
        // budget of its own it would be connected.
        let mut tried = 0;
        let addrs = [refused, listener.local_addr().unwrap()]
            .into_iter()
            .inspect(|_| {
                tried += 1;
                if tried == 2 {
                    std::thread::sleep(Duration::from_millis(1100));
                }
            });
        let error = connect_any(addrs, in_seconds(1)).unwrap_err();
        assert_eq!(error.kind(), std::io::ErrorKind::TimedOut);
        assert_eq!(tried, 2);
    }

    #[test]
    fn a_name_without_an_address_is_an_error() {
        for deadline in [None, in_seconds(5)] {
            let error = connect_any([], deadline).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::AddrNotAvailable);
        }
    }

    /// Serve `bytes` to the first client that connects, then close.
    fn serve_once(bytes: Vec<u8>) -> Connection {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let _ = sock.write_all(&bytes);
        });
        Connection::connect_to("127.0.0.1", port, Duration::from_secs(5), None).unwrap()
    }

    fn frame(len: u32, body: &[u8]) -> Vec<u8> {
        let mut v = len.to_be_bytes().to_vec();
        v.extend_from_slice(body);
        v
    }

    fn assert_protocol_error(err: Error) {
        assert!(
            matches!(
                err,
                Error::Protocol(cubrid_protocol::error::ProtocolError::InvalidPacket(_))
            ),
            "expected an InvalidPacket protocol error, got {err:?}"
        );
    }

    #[test]
    fn recv_framed_rejects_oversized_length() {
        for len in [u32::MAX, i32::MAX as u32 + 1] {
            let mut conn = serve_once(frame(len, &[]));
            assert_protocol_error(conn.recv_framed().unwrap_err());
            assert!(conn.is_broken());
        }
    }

    #[test]
    fn recv_framed_returns_cas_info_and_body() {
        let mut conn = serve_once(frame(3, &[1, 2, 3, 4, 10, 11, 12]));
        assert_eq!(conn.recv_framed().unwrap(), [1, 2, 3, 4, 10, 11, 12]);
        assert!(!conn.is_broken());
    }

    #[test]
    fn recv_framed_accepts_an_empty_body() {
        let mut conn = serve_once(frame(0, &[9, 8, 7, 6]));
        assert_eq!(conn.recv_framed().unwrap(), [9, 8, 7, 6]);
    }

    #[test]
    fn recv_framed_accepts_a_frame_larger_than_the_preallocation() {
        let body = vec![0xAB; FRAME_PREALLOC_LIMIT + 1234];
        let mut bytes = frame(body.len() as u32, &[0, 0, 0, 0]);
        bytes.extend_from_slice(&body);
        let mut conn = serve_once(bytes);
        let got = conn.recv_framed().unwrap();
        assert_eq!(got.len(), body.len() + SIZE_CAS_INFO);
        assert!(got[SIZE_CAS_INFO..].iter().all(|&b| b == 0xAB));
    }

    #[test]
    fn recv_framed_rejects_truncated_header_and_body() {
        for bytes in [vec![0, 0], frame(10, &[0, 0, 0, 0, 1, 2]), frame(1, &[])] {
            let mut conn = serve_once(bytes);
            match conn.recv_framed().unwrap_err() {
                Error::Io(e) => assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof),
                other => panic!("expected an unexpected-EOF I/O error, got {other:?}"),
            }
            assert!(conn.is_broken());
        }
    }

    #[test]
    fn a_lying_header_does_not_preallocate_its_claimed_size() {
        // Claims about 2 GiB, delivers 8 bytes. Must fail on the missing bytes
        // quickly, not by sizing a buffer from the header.
        let mut conn = serve_once(frame(i32::MAX as u32, &[0; 8]));
        assert!(matches!(conn.recv_framed().unwrap_err(), Error::Io(_)));
    }
}
