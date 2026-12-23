//! Connection pool for CUBRID clients.
//!
//! Provides connection pooling for both synchronous (`cubrid-client`) and
//! async (`cubrid-tokio`) CUBRID clients.
//!
//! # Sync Pool Example
//!
//! ```rust,no_run
//! use cubrid_pool::{SyncPool, PoolConfig};
//!
//! let config = PoolConfig::new("cubrid://dba:@localhost:33000/demodb")
//!     .max_size(10)
//!     .min_idle(2);
//!
//! let pool = SyncPool::new(config)?;
//!
//! // Get a connection from the pool
//! let mut conn = pool.get()?;
//! let rows = conn.query("SELECT 1 + 1", &[])?;
//! drop(conn); // Returns connection to pool
//!
//! pool.close();
//! # Ok::<(), cubrid_pool::Error>(())
//! ```
//!
//! # Async Pool Example
//!
//! ```rust,no_run
//! use cubrid_pool::{AsyncPool, PoolConfig};
//!
//! # #[tokio::main]
//! # async fn main() -> Result<(), cubrid_pool::Error> {
//! let config = PoolConfig::new("cubrid://dba:@localhost:33000/demodb")
//!     .max_size(10)
//!     .min_idle(2);
//!
//! let pool = AsyncPool::new(config).await?;
//!
//! // Get a connection from the pool
//! let mut conn = pool.get().await?;
//! let rows = conn.query("SELECT 1 + 1", &[]).await?;
//! drop(conn); // Returns connection to pool
//!
//! pool.close().await;
//! # Ok(())
//! # }
//! ```

#![deny(unsafe_code)]
#![warn(missing_docs)]
#![warn(clippy::all)]

use std::collections::VecDeque;
use std::ops::{Deref, DerefMut};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use thiserror::Error;

/// Pool errors.
#[derive(Debug, Error)]
pub enum Error {
    /// Sync client error.
    #[error("client error: {0}")]
    Client(#[from] cubrid_client::Error),

    /// Async client error.
    #[error("async client error: {0}")]
    AsyncClient(#[from] cubrid_tokio::Error),

    /// Pool exhausted — no available connections and at max capacity.
    #[error("pool exhausted: max {max} connections")]
    PoolExhausted {
        /// Maximum pool size.
        max: usize,
    },

    /// Pool is closed.
    #[error("pool closed")]
    PoolClosed,

    /// Invalid configuration.
    #[error("invalid config: {0}")]
    InvalidConfig(String),
}

/// Configuration for the connection pool.
#[derive(Clone)]
pub struct PoolConfig {
    /// DSN string for CUBRID connection.
    pub dsn: String,
    /// Maximum number of connections in the pool.
    pub max_size: usize,
    /// Minimum number of idle connections to maintain.
    pub min_idle: usize,
}

// The DSN holds the password: show it parsed (which redacts it) or not at all.
impl std::fmt::Debug for PoolConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut out = f.debug_struct("PoolConfig");
        match cubrid_client::Dsn::parse(&self.dsn) {
            Ok(dsn) => out.field("dsn", &dsn),
            Err(_) => out.field("dsn", &"<invalid DSN>"),
        };
        out.field("max_size", &self.max_size)
            .field("min_idle", &self.min_idle)
            .finish()
    }
}

impl PoolConfig {
    /// Create a new pool config with the given DSN.
    pub fn new(dsn: &str) -> Self {
        Self {
            dsn: dsn.to_string(),
            max_size: 10,
            min_idle: 1,
        }
    }

    /// Set maximum pool size.
    pub fn max_size(mut self, max_size: usize) -> Self {
        self.max_size = max_size;
        self
    }

    /// Set minimum idle connections.
    pub fn min_idle(mut self, min_idle: usize) -> Self {
        self.min_idle = min_idle;
        self
    }

    fn validate(&self) -> Result<(), Error> {
        if self.dsn.is_empty() {
            return Err(Error::InvalidConfig("DSN cannot be empty".to_string()));
        }
        if self.max_size == 0 {
            return Err(Error::InvalidConfig(
                "max_size must be greater than 0".to_string(),
            ));
        }
        if self.min_idle > self.max_size {
            return Err(Error::InvalidConfig(
                "min_idle cannot exceed max_size".to_string(),
            ));
        }
        Ok(())
    }
}

impl Default for PoolConfig {
    fn default() -> Self {
        Self {
            dsn: String::new(),
            max_size: 10,
            min_idle: 1,
        }
    }
}

// ─── Sync Pool ───────────────────────────────────────────────────────────────

struct SyncPoolInner {
    config: PoolConfig,
    idle: VecDeque<cubrid_client::Client>,
    active_count: usize,
    closed: bool,
}

/// A synchronous connection pool for `cubrid_client::Client`.
///
/// Thread-safe. Connections are returned to the pool when dropped.
pub struct SyncPool {
    inner: Arc<Mutex<SyncPoolInner>>,
}

impl SyncPool {
    /// Create a new sync connection pool.
    ///
    /// Pre-creates `min_idle` connections on construction.
    pub fn new(config: PoolConfig) -> Result<Self, Error> {
        config.validate()?;

        let mut idle = VecDeque::with_capacity(config.max_size);
        for _ in 0..config.min_idle {
            let client = cubrid_client::Client::connect(&config.dsn)?;
            idle.push_back(client);
        }

        Ok(SyncPool {
            inner: Arc::new(Mutex::new(SyncPoolInner {
                config,
                idle,
                active_count: 0,
                closed: false,
            })),
        })
    }

    /// Get a connection from the pool.
    ///
    /// If an idle connection is available, it is returned.
    /// If the pool hasn't reached `max_size`, a new connection is created.
    /// Otherwise, returns `Error::PoolExhausted`.
    pub fn get(&self) -> Result<SyncPooledConnection, Error> {
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(Error::PoolClosed);
        }

        // Try to get an idle connection
        if let Some(client) = inner.idle.pop_front() {
            inner.active_count += 1;
            return Ok(SyncPooledConnection::new(client, Arc::clone(&self.inner)));
        }

        // Create a new connection if under max
        let total = inner.active_count + inner.idle.len();
        if total < inner.config.max_size {
            let dsn = inner.config.dsn.clone();
            inner.active_count += 1;
            // Drop lock before connecting
            drop(inner);
            let connected = cubrid_client::Client::connect(&dsn);
            let mut inner = self.inner.lock().unwrap();
            match connected {
                // Closed while connecting: never hand out a lease after close.
                Ok(client) if !inner.closed => {
                    Ok(SyncPooledConnection::new(client, Arc::clone(&self.inner)))
                }
                Ok(_) => {
                    inner.active_count -= 1;
                    Err(Error::PoolClosed)
                }
                Err(e) => {
                    inner.active_count -= 1;
                    Err(e.into())
                }
            }
        } else {
            Err(Error::PoolExhausted {
                max: inner.config.max_size,
            })
        }
    }

    /// Get pool statistics.
    pub fn status(&self) -> PoolStatus {
        let inner = self.inner.lock().unwrap();
        PoolStatus {
            max_size: inner.config.max_size,
            idle_count: inner.idle.len(),
            active_count: inner.active_count,
            closed: inner.closed,
        }
    }

    /// Close the pool and all idle connections.
    pub fn close(&self) {
        let mut inner = self.inner.lock().unwrap();
        inner.closed = true;
        for mut client in inner.idle.drain(..) {
            let _ = client.close();
        }
    }
}

/// A connection from the sync pool.
///
/// Automatically returns to the pool when dropped.
/// Derefs to `cubrid_client::Client` for transparent usage.
pub struct SyncPooledConnection {
    client: Option<cubrid_client::Client>,
    /// Auto-commit mode the session had when it was checked out; restored on return.
    baseline_auto_commit: bool,
    pool: Arc<Mutex<SyncPoolInner>>,
}

impl SyncPooledConnection {
    fn new(client: cubrid_client::Client, pool: Arc<Mutex<SyncPoolInner>>) -> Self {
        Self {
            baseline_auto_commit: client.auto_commit(),
            client: Some(client),
            pool,
        }
    }
}

impl Deref for SyncPooledConnection {
    type Target = cubrid_client::Client;

    fn deref(&self) -> &Self::Target {
        self.client.as_ref().unwrap()
    }
}

impl DerefMut for SyncPooledConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.client.as_mut().unwrap()
    }
}

impl Drop for SyncPooledConnection {
    fn drop(&mut self) {
        if let Some(mut client) = self.client.take() {
            // Reset outside the pool lock: a rollback is a network round trip.
            client.set_auto_commit(self.baseline_auto_commit);
            let clean = !client.in_transaction() || client.rollback().is_ok();
            let mut inner = self.pool.lock().unwrap();
            inner.active_count -= 1;
            if !inner.closed && clean && !client.is_closed() {
                inner.idle.push_back(client);
            } else {
                // Dead, closed pool, or cleanliness unproven (failed rollback): discard
                drop(client);
            }
        }
    }
}

// ─── Async Pool ──────────────────────────────────────────────────────────────

struct AsyncPoolInner {
    config: PoolConfig,
    idle: VecDeque<cubrid_tokio::Client>,
    active_count: usize,
    closed: bool,
}

/// Lock the pool state. The guard is never held across an `.await`, so a plain
/// mutex is enough, and it can be taken from `Drop` on any thread with or
/// without a Tokio runtime. A panic elsewhere must not stop capacity from being
/// returned, so poisoning is ignored: the counters are always left consistent.
fn lock_async(inner: &Mutex<AsyncPoolInner>) -> MutexGuard<'_, AsyncPoolInner> {
    inner.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One unit of capacity reserved for a connection that is not yet usable.
///
/// Dropping it releases the reservation, so a `get()` future that is cancelled
/// while it connects gives its slot back exactly once.
struct Reservation {
    pool: Arc<Mutex<AsyncPoolInner>>,
}

impl Reservation {
    /// Turn the reservation into a lease, which now owns the slot.
    fn into_lease(self, client: cubrid_tokio::Client) -> AsyncPooledConnection {
        let pool = Arc::clone(&self.pool);
        std::mem::forget(self);
        AsyncPooledConnection::new(client, pool)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        release_slot(&mut lock_async(&self.pool));
    }
}

fn release_slot(inner: &mut AsyncPoolInner) {
    debug_assert!(inner.active_count > 0, "pool slot released twice");
    inner.active_count = inner.active_count.saturating_sub(1);
}

/// An async connection pool for `cubrid_tokio::Client`.
///
/// Connections are returned to the pool when dropped. Pool bookkeeping is
/// updated synchronously, so cancelling a `get()` or dropping a lease (even
/// outside a Tokio runtime) never leaks capacity.
pub struct AsyncPool {
    inner: Arc<Mutex<AsyncPoolInner>>,
}

impl AsyncPool {
    /// Create a new async connection pool.
    ///
    /// Pre-creates `min_idle` connections on construction.
    pub async fn new(config: PoolConfig) -> Result<Self, Error> {
        config.validate()?;

        let mut idle = VecDeque::with_capacity(config.max_size);
        for _ in 0..config.min_idle {
            let client = cubrid_tokio::Client::connect(&config.dsn).await?;
            idle.push_back(client);
        }

        Ok(AsyncPool {
            inner: Arc::new(Mutex::new(AsyncPoolInner {
                config,
                idle,
                active_count: 0,
                closed: false,
            })),
        })
    }

    /// Get a connection from the pool.
    ///
    /// If an idle connection is available, it is returned.
    /// If the pool hasn't reached `max_size`, a new connection is created.
    /// Otherwise, returns `Error::PoolExhausted`.
    ///
    /// Cancel-safe: if the returned future is dropped while it is connecting,
    /// its reserved slot is released. If the pool is closed while connecting,
    /// the new connection is discarded and `Error::PoolClosed` is returned.
    pub async fn get(&self) -> Result<AsyncPooledConnection, Error> {
        let dsn = {
            let mut inner = lock_async(&self.inner);
            if inner.closed {
                return Err(Error::PoolClosed);
            }

            // Try to get an idle connection
            if let Some(client) = inner.idle.pop_front() {
                inner.active_count += 1;
                return Ok(AsyncPooledConnection::new(client, Arc::clone(&self.inner)));
            }

            // Reserve a slot for a new connection if under max
            let total = inner.active_count + inner.idle.len();
            if total >= inner.config.max_size {
                return Err(Error::PoolExhausted {
                    max: inner.config.max_size,
                });
            }
            inner.active_count += 1;
            inner.config.dsn.clone()
        };
        let reservation = Reservation {
            pool: Arc::clone(&self.inner),
        };

        let client = cubrid_tokio::Client::connect(&dsn).await?;
        if lock_async(&self.inner).closed {
            // Closed while connecting: never hand out a lease after close.
            return Err(Error::PoolClosed);
        }
        Ok(reservation.into_lease(client))
    }

    /// Get pool statistics.
    pub async fn status(&self) -> PoolStatus {
        let inner = lock_async(&self.inner);
        PoolStatus {
            max_size: inner.config.max_size,
            idle_count: inner.idle.len(),
            active_count: inner.active_count,
            closed: inner.closed,
        }
    }

    /// Close the pool and all idle connections.
    pub async fn close(&self) {
        let idle: Vec<_> = {
            let mut inner = lock_async(&self.inner);
            inner.closed = true;
            inner.idle.drain(..).collect()
        };
        for mut client in idle {
            let _ = client.close().await;
        }
    }
}

/// A connection from the async pool.
///
/// Returns to the pool when dropped.
/// Derefs to `cubrid_tokio::Client` for transparent usage.
pub struct AsyncPooledConnection {
    client: Option<cubrid_tokio::Client>,
    /// Auto-commit mode the session had when it was checked out; restored on return.
    baseline_auto_commit: bool,
    pool: Arc<Mutex<AsyncPoolInner>>,
}

impl AsyncPooledConnection {
    fn new(client: cubrid_tokio::Client, pool: Arc<Mutex<AsyncPoolInner>>) -> Self {
        Self {
            baseline_auto_commit: client.auto_commit(),
            client: Some(client),
            pool,
        }
    }
}

impl Deref for AsyncPooledConnection {
    type Target = cubrid_tokio::Client;

    fn deref(&self) -> &Self::Target {
        self.client.as_ref().unwrap()
    }
}

impl DerefMut for AsyncPooledConnection {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.client.as_mut().unwrap()
    }
}

impl Drop for AsyncPooledConnection {
    fn drop(&mut self) {
        if let Some(mut client) = self.client.take() {
            client.set_auto_commit(self.baseline_auto_commit);
            let mut inner = lock_async(&self.pool);
            release_slot(&mut inner);
            // `drop` cannot await a rollback, so a session that may hold an open
            // transaction is discarded; closing its socket makes the server roll
            // it back. Only sessions proven clean return to the pool.
            if !inner.closed && !client.in_transaction() && !client.is_closed() {
                inner.idle.push_back(client);
            }
        }
    }
}

// ─── Pool Status ─────────────────────────────────────────────────────────────

/// Pool status information.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PoolStatus {
    /// Maximum pool size.
    pub max_size: usize,
    /// Number of idle connections.
    pub idle_count: usize,
    /// Number of active (checked out) connections.
    pub active_count: usize,
    /// Whether the pool is closed.
    pub closed: bool,
}

impl PoolStatus {
    /// Total connections (idle + active).
    pub fn total(&self) -> usize {
        self.idle_count + self.active_count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_pool_config_new() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb");
        assert_eq!(config.dsn, "cubrid://dba:@localhost:33000/testdb");
        assert_eq!(config.max_size, 10);
        assert_eq!(config.min_idle, 1);
    }

    #[test]
    fn test_pool_config_builder() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb")
            .max_size(20)
            .min_idle(5);
        assert_eq!(config.max_size, 20);
        assert_eq!(config.min_idle, 5);
    }

    #[test]
    fn test_pool_config_default() {
        let config = PoolConfig::default();
        assert!(config.dsn.is_empty());
        assert_eq!(config.max_size, 10);
        assert_eq!(config.min_idle, 1);
    }

    #[test]
    fn test_pool_config_validate_empty_dsn() {
        let config = PoolConfig::default();
        let err = config.validate().unwrap_err();
        assert!(err.to_string().contains("DSN cannot be empty"));
    }

    #[test]
    fn test_pool_config_validate_zero_max() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb").max_size(0);
        let err = config.validate().unwrap_err();
        assert!(err.to_string().contains("max_size must be greater than 0"));
    }

    #[test]
    fn test_pool_config_validate_min_exceeds_max() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb")
            .max_size(5)
            .min_idle(10);
        let err = config.validate().unwrap_err();
        assert!(err.to_string().contains("min_idle cannot exceed max_size"));
    }

    #[test]
    fn test_pool_config_validate_ok() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb")
            .max_size(10)
            .min_idle(2);
        assert!(config.validate().is_ok());
    }

    #[test]
    fn test_pool_config_clone() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb").max_size(20);
        let cloned = config.clone();
        assert_eq!(cloned.dsn, config.dsn);
        assert_eq!(cloned.max_size, config.max_size);
    }

    #[test]
    fn test_pool_config_debug() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb");
        let debug_str = format!("{config:?}");
        assert!(debug_str.contains("PoolConfig"));
        assert!(debug_str.contains("testdb"));
    }

    #[test]
    fn test_pool_status() {
        let status = PoolStatus {
            max_size: 10,
            idle_count: 3,
            active_count: 2,
            closed: false,
        };
        assert_eq!(status.total(), 5);
        assert!(!status.closed);
    }

    #[test]
    fn test_pool_status_clone() {
        let status = PoolStatus {
            max_size: 10,
            idle_count: 3,
            active_count: 2,
            closed: false,
        };
        let cloned = status;
        assert_eq!(cloned, status);
    }

    #[test]
    fn test_pool_status_debug() {
        let status = PoolStatus {
            max_size: 10,
            idle_count: 0,
            active_count: 0,
            closed: true,
        };
        let debug_str = format!("{status:?}");
        assert!(debug_str.contains("PoolStatus"));
        assert!(debug_str.contains("closed: true"));
    }

    #[test]
    fn test_error_display() {
        let err = Error::PoolExhausted { max: 10 };
        assert_eq!(err.to_string(), "pool exhausted: max 10 connections");

        let err = Error::PoolClosed;
        assert_eq!(err.to_string(), "pool closed");

        let err = Error::InvalidConfig("bad config".to_string());
        assert_eq!(err.to_string(), "invalid config: bad config");
    }

    // Sync pool tests (without real DB — test error handling and config)
    #[test]
    fn test_sync_pool_invalid_config() {
        let config = PoolConfig::default(); // empty DSN
        let result = SyncPool::new(config);
        assert!(result.is_err());
    }

    #[test]
    fn test_sync_pool_connect_failure() {
        // min_idle=0 so no connections made at construction
        let config = PoolConfig::new("cubrid://dba:@192.0.2.1:33000/testdb").min_idle(0);
        let pool = SyncPool::new(config).unwrap();

        let status = pool.status();
        assert_eq!(status.idle_count, 0);
        assert_eq!(status.active_count, 0);
        assert!(!status.closed);

        // Getting a connection will try to create one — should fail
        let result = pool.get();
        assert!(result.is_err());

        pool.close();
        let status = pool.status();
        assert!(status.closed);
    }

    #[test]
    fn test_sync_pool_closed_get_fails() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb").min_idle(0);
        let pool = SyncPool::new(config).unwrap();
        pool.close();

        let result = pool.get();
        assert!(matches!(result, Err(Error::PoolClosed)));
    }

    #[tokio::test]
    async fn test_async_pool_invalid_config() {
        let config = PoolConfig::default();
        let result = AsyncPool::new(config).await;
        assert!(result.is_err());
    }

    #[tokio::test]
    async fn test_async_pool_connect_failure() {
        let config = PoolConfig::new("cubrid://dba:@192.0.2.1:33000/testdb").min_idle(0);
        let pool = AsyncPool::new(config).await.unwrap();

        let status = pool.status().await;
        assert_eq!(status.idle_count, 0);
        assert_eq!(status.active_count, 0);

        // Getting a connection will try to create one — should fail (timeout)
        let result = pool.get().await;
        assert!(result.is_err());

        pool.close().await;
        let status = pool.status().await;
        assert!(status.closed);
    }

    #[tokio::test]
    async fn test_async_pool_closed_get_fails() {
        let config = PoolConfig::new("cubrid://dba:@localhost:33000/testdb").min_idle(0);
        let pool = AsyncPool::new(config).await.unwrap();
        pool.close().await;

        let result = pool.get().await;
        assert!(matches!(result, Err(Error::PoolClosed)));
    }

    // ─── Deterministic async-pool capacity tests (local fake CAS) ───────────

    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::{mpsc, oneshot};

    /// A local CAS that completes the broker handshake and OpenDatabase.
    /// If `gate` is given, the first connection waits for it after the
    /// client's first bytes arrive; `accepted` signals each arriving client.
    async fn fake_cas(
        gate: Option<oneshot::Receiver<()>>,
    ) -> (String, mpsc::UnboundedReceiver<()>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let dsn = format!(
            "cubrid://dba:@127.0.0.1:{}/testdb",
            listener.local_addr().unwrap().port()
        );
        let (accepted_tx, accepted_rx) = mpsc::unbounded_channel();
        tokio::spawn(async move {
            let mut gate = gate;
            loop {
                let (mut sock, _) = listener.accept().await.unwrap();
                let accepted = accepted_tx.clone();
                let gate = gate.take();
                tokio::spawn(async move {
                    let mut hello = [0u8; 10];
                    if sock.read_exact(&mut hello).await.is_err() {
                        return;
                    }
                    let _ = accepted.send(());
                    if let Some(gate) = gate {
                        let _ = gate.await;
                    }
                    let _ = sock.write_all(&[0, 0, 0, 0]).await; // no redirect
                    let mut open_db = [0u8; 628];
                    if sock.read_exact(&mut open_db).await.is_err() {
                        return;
                    }
                    let mut reply = vec![0, 0, 0, 24, 1, 0, 0, 0, 0, 0, 0, 0];
                    let mut broker = [0u8; 16];
                    broker[4] = 0x47;
                    reply.extend_from_slice(&broker);
                    reply.extend_from_slice(&[0, 0, 0, 1]); // session id
                    let _ = sock.write_all(&reply).await;
                    let mut rest = Vec::new();
                    let _ = sock.read_to_end(&mut rest).await;
                });
            }
        });
        (dsn, accepted_rx)
    }

    fn one_slot(dsn: String) -> PoolConfig {
        PoolConfig::new(&dsn).max_size(1).min_idle(0)
    }

    #[tokio::test]
    async fn a_closed_client_returns_its_slot_exactly_once() {
        let (dsn, _accepted) = fake_cas(None).await;
        let pool = AsyncPool::new(one_slot(dsn)).await.unwrap();

        let mut lease = pool.get().await.unwrap();
        lease.close().await.unwrap();
        drop(lease);

        let status = pool.status().await;
        assert_eq!((status.active_count, status.idle_count), (0, 0));
        // The slot is usable again.
        let again = pool.get().await.unwrap();
        assert_eq!(pool.status().await.active_count, 1);
        drop(again);
        let status = pool.status().await;
        assert_eq!((status.active_count, status.idle_count), (0, 1));
    }

    #[tokio::test]
    async fn a_cancelled_get_releases_its_reservation() {
        let (_never_opened, gate) = oneshot::channel::<()>();
        let (dsn, mut accepted) = fake_cas(Some(gate)).await;
        let pool = Arc::new(AsyncPool::new(one_slot(dsn)).await.unwrap());

        let attempt = {
            let pool = Arc::clone(&pool);
            tokio::spawn(async move { pool.get().await.map(|_| ()) })
        };
        accepted.recv().await.unwrap(); // the attempt is stalled in its handshake
        assert_eq!(pool.status().await.active_count, 1);

        attempt.abort();
        assert!(attempt.await.unwrap_err().is_cancelled());
        assert_eq!(pool.status().await.active_count, 0);
    }

    #[tokio::test]
    async fn a_lease_dropped_outside_a_runtime_is_returned() {
        let (dsn, _accepted) = fake_cas(None).await;
        let pool = AsyncPool::new(one_slot(dsn)).await.unwrap();
        let lease = pool.get().await.unwrap();

        std::thread::spawn(move || drop(lease)).join().unwrap();

        let status = pool.status().await;
        assert_eq!((status.active_count, status.idle_count), (0, 1));
    }

    #[tokio::test]
    async fn closing_while_connecting_hands_out_no_lease_and_leaks_nothing() {
        let (open, gate) = oneshot::channel();
        let (dsn, mut accepted) = fake_cas(Some(gate)).await;
        let pool = Arc::new(AsyncPool::new(one_slot(dsn)).await.unwrap());

        let attempt = {
            let pool = Arc::clone(&pool);
            tokio::spawn(async move { pool.get().await.map(|_| ()) })
        };
        accepted.recv().await.unwrap();
        pool.close().await;
        open.send(()).unwrap(); // let the handshake finish after the close

        assert!(matches!(attempt.await.unwrap(), Err(Error::PoolClosed)));
        let status = pool.status().await;
        assert_eq!((status.active_count, status.idle_count), (0, 0));
        assert!(status.closed);
    }

    #[tokio::test]
    async fn a_lease_returned_after_close_is_discarded() {
        let (dsn, _accepted) = fake_cas(None).await;
        let pool = AsyncPool::new(one_slot(dsn)).await.unwrap();
        let lease = pool.get().await.unwrap();
        pool.close().await;
        drop(lease);

        let status = pool.status().await;
        assert_eq!((status.active_count, status.idle_count), (0, 0));
        assert!(matches!(pool.get().await, Err(Error::PoolClosed)));
    }

    #[test]
    fn a_connect_that_finishes_after_close_yields_no_sync_lease() {
        use std::io::{Read, Write};

        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let dsn = format!(
            "cubrid://dba:@127.0.0.1:{}/testdb",
            listener.local_addr().unwrap().port()
        );
        let (accepted_tx, accepted) = std::sync::mpsc::channel();
        let (release, gate) = std::sync::mpsc::channel::<()>();
        let broker = std::thread::spawn(move || {
            let (mut sock, _) = listener.accept().unwrap();
            let mut hello = [0u8; 10];
            sock.read_exact(&mut hello).unwrap();
            accepted_tx.send(()).unwrap();
            gate.recv().unwrap(); // hold the handshake until the pool is closed
            sock.write_all(&[0, 0, 0, 0]).unwrap();
            let mut open_db = [0u8; 628];
            sock.read_exact(&mut open_db).unwrap();
            let mut reply = vec![0, 0, 0, 24, 1, 0, 0, 0, 0, 0, 0, 0];
            let mut info = [0u8; 16];
            info[4] = 0x47;
            reply.extend_from_slice(&info);
            reply.extend_from_slice(&[0, 0, 0, 1]);
            sock.write_all(&reply).unwrap();
            let _ = sock.read_to_end(&mut Vec::new());
        });

        let pool = std::sync::Arc::new(SyncPool::new(one_slot(dsn)).unwrap());
        let getter = {
            let pool = std::sync::Arc::clone(&pool);
            std::thread::spawn(move || pool.get().map(|_| ()))
        };
        accepted.recv().unwrap();
        pool.close();
        release.send(()).unwrap();

        assert!(matches!(getter.join().unwrap(), Err(Error::PoolClosed)));
        assert_eq!(pool.status().active_count, 0);
        broker.join().unwrap();
    }

    #[test]
    fn debug_output_of_the_config_redacts_the_password() {
        for dsn in [
            "cubrid://u:s3cret@127.0.0.1:33000/db",
            "cubrdi://u:s3cret@127.0.0.1:33000/db",
        ] {
            let text = format!("{:?}", PoolConfig::new(dsn));
            assert!(!text.contains("s3cret"), "{text}");
        }
    }
}
