//! Async TCP connection for CUBRID CAS protocol.
//!
//! Uses `tokio::net::TcpStream` with `AsyncRead`/`AsyncWrite` for non-blocking I/O.
//! Handles framed protocol: `[4-byte DATA_LENGTH][CAS_INFO + body]`.

use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, ToSocketAddrs};

use cubrid_protocol::constants::SIZE_CAS_INFO;
use cubrid_protocol::frame::{checked_frame_len, FRAME_PREALLOC_LIMIT};

use crate::Error;

/// Async TCP connection to a CUBRID CAS broker.
pub(crate) struct AsyncConnection {
    stream: Box<dyn Transport>,
    cas_info: [u8; SIZE_CAS_INFO],
    broken: bool,
    /// Budget for one request/response exchange; zero means unbounded.
    timeout: Duration,
}

/// Plain TCP, or TLS over it.
trait Transport: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + Sync {}
impl<T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + Sync> Transport for T {}

/// Run `future` within `timeout`; zero means unbounded.
pub(crate) async fn bounded<T>(
    timeout: Duration,
    future: impl std::future::Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    if timeout.is_zero() {
        return future.await;
    }
    tokio::time::timeout(timeout, future)
        .await
        .map_err(|_| std::io::Error::new(std::io::ErrorKind::TimedOut, "CAS request timed out"))?
}

impl AsyncConnection {
    /// Connect to host:port with optional timeout.
    pub async fn connect(host: &str, port: u16, timeout: Duration) -> Result<Self, Error> {
        Self::connect_any(format!("{host}:{port}"), timeout).await
    }

    /// Connect to the first address that accepts. Tokio tries them in turn, and `timeout`
    /// covers all attempts together.
    async fn connect_any(addrs: impl ToSocketAddrs, timeout: Duration) -> Result<Self, Error> {
        let stream = bounded(timeout, async { Ok(TcpStream::connect(addrs).await?) }).await?;

        // Disable Nagle's algorithm for low latency
        stream.set_nodelay(true)?;

        Ok(AsyncConnection {
            stream: Box::new(stream),
            cas_info: [0u8; SIZE_CAS_INFO],
            broken: false,
            timeout,
        })
    }

    /// Perform the TLS handshake on this connection. The certificate chain and
    /// server name are always verified. The caller bounds the time.
    #[cfg(feature = "tls")]
    pub async fn start_tls(
        self,
        config: std::sync::Arc<tokio_rustls::rustls::ClientConfig>,
        name: tokio_rustls::rustls::pki_types::ServerName<'static>,
    ) -> Result<Self, Error> {
        let stream = tokio_rustls::TlsConnector::from(config)
            .connect(name, self.stream)
            .await?;
        Ok(AsyncConnection {
            stream: Box::new(stream),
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
    pub async fn write_raw(&mut self, data: &[u8]) -> Result<(), Error> {
        self.stream.write_all(data).await?;
        self.stream.flush().await?;
        Ok(())
    }

    /// Read exactly `n` bytes from the socket.
    pub async fn read_exact_bytes(&mut self, n: usize) -> Result<Vec<u8>, Error> {
        let mut buf = vec![0u8; n];
        self.stream.read_exact(&mut buf).await?;
        Ok(buf)
    }

    /// Send a framed request.
    ///
    /// The request bytes already contain the `[DATA_LENGTH][CAS_INFO][body]` framing
    /// built by `PacketWriter::build_request`.
    pub async fn send_framed(&mut self, data: &[u8]) -> Result<(), Error> {
        self.stream.write_all(data).await?;
        self.stream.flush().await?;
        Ok(())
    }

    /// Send one request and read its response.
    ///
    /// The connection is marked broken before any I/O and cleared only once the
    /// whole response has been read. If this future is dropped part-way (a
    /// `tokio::time::timeout`, `select!` or task abort), the request may be
    /// partly written or its response unread, so the stream cannot be reused:
    /// the next request would send into a half-written frame or read the
    /// previous response as its own. A future dropped before it is first polled
    /// does no I/O and leaves the connection usable. Nothing is replayed.
    pub async fn round_trip(&mut self, data: &[u8]) -> Result<Vec<u8>, Error> {
        self.broken = true;
        // On expiry the exchange is dropped part-way and `broken` stays set.
        let response = bounded(self.timeout, async {
            self.send_framed(data).await?;
            self.recv_framed().await
        })
        .await?;
        self.broken = false;
        Ok(response)
    }

    /// Receive a framed response.
    ///
    /// Wire format: `[4-byte DATA_LENGTH (big-endian)][CAS_INFO (4 bytes)][body (DATA_LENGTH bytes)]`
    ///
    /// Returns the `CAS_INFO + body` portion.
    ///
    /// DATA_LENGTH is checked against [`cubrid_protocol::frame::MAX_RESPONSE_LENGTH`]
    /// before any buffer is sized from it, and a large frame grows as its bytes
    /// arrive. Any error leaves the stream at an unknown position, so the connection
    /// is marked broken and the client must not reuse it.
    pub async fn recv_framed(&mut self) -> Result<Vec<u8>, Error> {
        let result = self.read_frame().await;
        if result.is_err() {
            self.broken = true;
        }
        result
    }

    async fn read_frame(&mut self) -> Result<Vec<u8>, Error> {
        let mut len_buf = [0u8; 4];
        self.stream.read_exact(&mut len_buf).await?;
        let total_len = checked_frame_len(u32::from_be_bytes(len_buf))?;

        let mut data = Vec::with_capacity(total_len.min(FRAME_PREALLOC_LIMIT));
        (&mut self.stream)
            .take(total_len as u64)
            .read_to_end(&mut data)
            .await?;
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
    pub async fn write_and_close(mut self, data: &[u8]) -> Result<(), Error> {
        let _ = bounded(self.timeout, async {
            self.stream.write_all(data).await?;
            self.stream.flush().await?;
            self.stream.shutdown().await?;
            Ok(())
        })
        .await;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_connect_invalid_host() {
        let result = AsyncConnection::connect("192.0.2.1", 33000, Duration::from_millis(100)).await;
        assert!(result.is_err());
    }

    #[test]
    fn test_cas_info_default() {
        let info = [0u8; SIZE_CAS_INFO];
        assert_eq!(info, [0, 0, 0, 0]);
    }

    #[test]
    fn test_cas_info_operations() {
        let info: [u8; SIZE_CAS_INFO] = [0xAA, 0xBB, 0xCC, 0xDD];
        let mut conn_info = [0u8; SIZE_CAS_INFO];
        conn_info.copy_from_slice(&info);
        assert_eq!(conn_info, [0xAA, 0xBB, 0xCC, 0xDD]);
    }

    /// The same contract as in the sync client: a refused address is followed by the next.
    #[tokio::test]
    async fn a_refused_address_is_followed_by_the_next_one() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let listening = listener.local_addr().unwrap();
        // The port belongs to a socket that does not listen, so it refuses connections.
        let socket = TcpStream::connect(listening).await.unwrap();
        let refused = socket.local_addr().unwrap();
        for timeout in [Duration::ZERO, Duration::from_secs(5)] {
            AsyncConnection::connect_any(&[refused, listening][..], timeout)
                .await
                .unwrap();
            let result = AsyncConnection::connect_any(&[refused, refused][..], timeout).await;
            match result.err() {
                Some(Error::Io(e)) => {
                    assert_eq!(e.kind(), std::io::ErrorKind::ConnectionRefused)
                }
                other => panic!("expected a refused connection, got {other:?}"),
            }
        }
    }

    /// Serve `bytes` to the first client that connects, then close.
    async fn serve_once(bytes: Vec<u8>) -> AsyncConnection {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = sock.write_all(&bytes).await;
        });
        AsyncConnection::connect("127.0.0.1", port, Duration::from_secs(5))
            .await
            .unwrap()
    }

    fn frame(len: u32, body: &[u8]) -> Vec<u8> {
        let mut v = len.to_be_bytes().to_vec();
        v.extend_from_slice(body);
        v
    }

    #[tokio::test]
    async fn recv_framed_rejects_oversized_length() {
        for len in [u32::MAX, i32::MAX as u32 + 1] {
            let mut conn = serve_once(frame(len, &[])).await;
            let err = conn.recv_framed().await.unwrap_err();
            assert!(
                matches!(
                    err,
                    Error::Protocol(cubrid_protocol::error::ProtocolError::InvalidPacket(_))
                ),
                "expected an InvalidPacket protocol error, got {err:?}"
            );
            assert!(conn.is_broken());
        }
    }

    #[tokio::test]
    async fn recv_framed_returns_cas_info_and_body() {
        let mut conn = serve_once(frame(3, &[1, 2, 3, 4, 10, 11, 12])).await;
        assert_eq!(conn.recv_framed().await.unwrap(), [1, 2, 3, 4, 10, 11, 12]);
        assert!(!conn.is_broken());
    }

    #[tokio::test]
    async fn recv_framed_accepts_an_empty_body() {
        let mut conn = serve_once(frame(0, &[9, 8, 7, 6])).await;
        assert_eq!(conn.recv_framed().await.unwrap(), [9, 8, 7, 6]);
    }

    #[tokio::test]
    async fn recv_framed_accepts_a_frame_larger_than_the_preallocation() {
        let body = vec![0xAB; FRAME_PREALLOC_LIMIT + 1234];
        let mut bytes = frame(body.len() as u32, &[0, 0, 0, 0]);
        bytes.extend_from_slice(&body);
        let mut conn = serve_once(bytes).await;
        let got = conn.recv_framed().await.unwrap();
        assert_eq!(got.len(), body.len() + SIZE_CAS_INFO);
        assert!(got[SIZE_CAS_INFO..].iter().all(|&b| b == 0xAB));
    }

    #[tokio::test]
    async fn recv_framed_rejects_truncated_header_and_body() {
        for bytes in [vec![0, 0], frame(10, &[0, 0, 0, 0, 1, 2]), frame(1, &[])] {
            let mut conn = serve_once(bytes).await;
            match conn.recv_framed().await.unwrap_err() {
                Error::Io(e) => assert_eq!(e.kind(), std::io::ErrorKind::UnexpectedEof),
                other => panic!("expected an unexpected-EOF I/O error, got {other:?}"),
            }
            assert!(conn.is_broken());
        }
    }

    #[tokio::test]
    async fn a_lying_header_does_not_preallocate_its_claimed_size() {
        let mut conn = serve_once(frame(i32::MAX as u32, &[0; 8])).await;
        assert!(matches!(
            conn.recv_framed().await.unwrap_err(),
            Error::Io(_)
        ));
    }
}
