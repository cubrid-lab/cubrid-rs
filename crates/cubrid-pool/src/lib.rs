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
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::Notify;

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
    /// Ping an idle connection before lending it.
    ping_idle: bool,
    /// Tickets of callers blocked in `get_timeout`, oldest first. Only the
    /// front one may take capacity, and `get` takes none while any wait.
    waiters: VecDeque<u64>,
    next_ticket: u64,
    /// Signalled when capacity or the front of `waiters` changes.
    changed: Arc<Condvar>,
}

impl SyncPoolInner {
    fn has_capacity(&self) -> bool {
        !self.idle.is_empty() || self.active_count < self.config.max_size
    }

    fn exhausted(&self) -> Error {
        Error::PoolExhausted {
            max: self.config.max_size,
        }
    }

    /// Give back the slot of a lease or of a connection attempt.
    fn release_slot(&mut self) {
        self.active_count -= 1;
        self.changed.notify_all();
    }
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
                ping_idle: false,
                waiters: VecDeque::new(),
                next_ticket: 0,
                changed: Arc::new(Condvar::new()),
            })),
        })
    }

    /// Check each idle connection with [`ping`](cubrid_client::Client::ping) before lending
    /// it, and replace one that does not answer. Off by default; it costs one
    /// round trip per checkout of an idle connection.
    ///
    /// Only the pool's own health check is sent: no statement is ever replayed.
    /// A connection that dies after the check still fails on first use. Each
    /// ping of a peer that never answers waits up to the DSN `timeout`, and idle
    /// connections are tried one after another, so a checkout can take that long
    /// once per idle connection. The `get_timeout` deadline does not cover it.
    pub fn ping_idle_on_checkout(self) -> Self {
        self.inner.lock().unwrap().ping_idle = true;
        self
    }

    /// Get a connection from the pool.
    ///
    /// If an idle connection is available, it is returned.
    /// If the pool hasn't reached `max_size`, a new connection is created.
    /// Otherwise, returns `Error::PoolExhausted` without waiting. It also does
    /// so while callers of [`get_timeout`](Self::get_timeout) are waiting, so
    /// that it cannot overtake them.
    pub fn get(&self) -> Result<SyncPooledConnection, Error> {
        let inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(Error::PoolClosed);
        }
        if !inner.waiters.is_empty() || !inner.has_capacity() {
            return Err(inner.exhausted());
        }
        self.take(inner)
    }

    /// Like [`get`](Self::get), but wait up to `timeout` for a lease to be
    /// returned instead of failing at once.
    ///
    /// Waiting callers are served in the order they started to wait. The
    /// timeout bounds the wait for capacity only, not the time to open a new
    /// connection. Returns `Error::PoolExhausted` when it expires and
    /// `Error::PoolClosed` if the pool is closed while waiting.
    pub fn get_timeout(&self, timeout: Duration) -> Result<SyncPooledConnection, Error> {
        let deadline = Instant::now().checked_add(timeout);
        let mut inner = self.inner.lock().unwrap();
        if inner.closed {
            return Err(Error::PoolClosed);
        }
        if inner.waiters.is_empty() && inner.has_capacity() {
            return self.take(inner);
        }

        let ticket = inner.next_ticket;
        inner.next_ticket += 1;
        inner.waiters.push_back(ticket);
        let changed = Arc::clone(&inner.changed);
        let outcome = loop {
            if inner.closed {
                break Err(Error::PoolClosed);
            }
            // Checked before claiming: capacity that frees up late is not ours.
            if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                break Err(inner.exhausted());
            }
            if inner.waiters.front() == Some(&ticket) && inner.has_capacity() {
                break Ok(());
            }
            // A deadline too far to represent means waiting without one.
            let Some(deadline) = deadline else {
                inner = changed.wait(inner).unwrap();
                continue;
            };
            let left = deadline.saturating_duration_since(Instant::now());
            inner = changed.wait_timeout(inner, left).unwrap().0;
        };
        inner.waiters.retain(|&waiting| waiting != ticket);
        changed.notify_all();
        outcome?;
        self.take(inner)
    }

    /// Lease an idle connection or open a new one. The caller has checked that
    /// the pool is open and has capacity.
    fn take<'a>(
        &'a self,
        mut inner: MutexGuard<'a, SyncPoolInner>,
    ) -> Result<SyncPooledConnection, Error> {
        inner.active_count += 1;
        while let Some(mut client) = inner.idle.pop_front() {
            if !inner.ping_idle {
                return Ok(SyncPooledConnection::new(client, Arc::clone(&self.inner)));
            }
            // A round trip: drop the lock. The slot stays counted meanwhile.
            drop(inner);
            // A dead one is dropped here, outside the lock: closing writes too.
            let answered = client.ping().is_ok().then_some(client);
            inner = self.inner.lock().unwrap();
            if inner.closed {
                inner.release_slot();
                return Err(Error::PoolClosed);
            }
            if let Some(client) = answered {
                return Ok(SyncPooledConnection::new(client, Arc::clone(&self.inner)));
            }
            // Dead: discard it and try the next one, or connect.
        }

        let dsn = inner.config.dsn.clone();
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
                inner.release_slot();
                Err(Error::PoolClosed)
            }
            Err(e) => {
                inner.release_slot();
                Err(e.into())
            }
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
        inner.changed.notify_all();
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
            inner.release_slot();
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
    /// Ping an idle connection before lending it.
    ping_idle: bool,
    /// Callers waiting in `get_timeout`, oldest first. Only the front one may
    /// take capacity, and `get` takes none while any wait.
    waiters: VecDeque<Arc<Notify>>,
}

/// A slot counted for a caller, with the idle connection that goes with it.
struct Claim {
    idle: Option<cubrid_tokio::Client>,
    dsn: String,
}

impl AsyncPoolInner {
    /// Count one more lease. The caller has checked for capacity.
    fn claim(&mut self) -> Claim {
        self.active_count += 1;
        Claim {
            idle: self.idle.pop_front(),
            dsn: self.config.dsn.clone(),
        }
    }

    fn has_capacity(&self) -> bool {
        !self.idle.is_empty() || self.active_count < self.config.max_size
    }

    fn exhausted(&self) -> Error {
        Error::PoolExhausted {
            max: self.config.max_size,
        }
    }

    /// Wake the longest-waiting caller. `notify_one` keeps a permit if it is
    /// not yet awaiting, so the wake-up cannot be lost.
    fn wake_front(&self) {
        if let Some(front) = self.waiters.front() {
            front.notify_one();
        }
    }
}

/// A place in the waiting line. Dropping it, also when a `get_timeout()` future
/// is cancelled, leaves the line and lets the next caller look for capacity.
struct Waiter {
    pool: Arc<Mutex<AsyncPoolInner>>,
    notify: Arc<Notify>,
}

impl Drop for Waiter {
    fn drop(&mut self) {
        let mut inner = lock_async(&self.pool);
        inner
            .waiters
            .retain(|other| !Arc::ptr_eq(other, &self.notify));
        inner.wake_front();
    }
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
    /// `None` once a lease has taken over the slot.
    pool: Option<Arc<Mutex<AsyncPoolInner>>>,
}

impl Reservation {
    /// Turn the reservation into a lease, which now owns the slot.
    fn into_lease(mut self, client: cubrid_tokio::Client) -> AsyncPooledConnection {
        let pool = self.pool.take().expect("reservation used once");
        AsyncPooledConnection::new(client, pool)
    }
}

impl Drop for Reservation {
    fn drop(&mut self) {
        if let Some(pool) = &self.pool {
            release_slot(&mut lock_async(pool));
        }
    }
}

fn release_slot(inner: &mut AsyncPoolInner) {
    debug_assert!(inner.active_count > 0, "pool slot released twice");
    inner.active_count = inner.active_count.saturating_sub(1);
    inner.wake_front();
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
                ping_idle: false,
                waiters: VecDeque::new(),
            })),
        })
    }

    /// Check each idle connection with [`ping`](cubrid_tokio::Client::ping) before lending
    /// it, and replace one that does not answer. Off by default; it costs one
    /// round trip per checkout of an idle connection.
    ///
    /// Only the pool's own health check is sent: no statement is ever replayed.
    /// A connection that dies after the check still fails on first use. Each
    /// ping of a peer that never answers waits up to the DSN `timeout`, and idle
    /// connections are tried one after another, so a checkout can take that long
    /// once per idle connection. The `get_timeout` deadline does not cover it.
    pub fn ping_idle_on_checkout(self) -> Self {
        lock_async(&self.inner).ping_idle = true;
        self
    }

    /// Get a connection from the pool.
    ///
    /// If an idle connection is available, it is returned.
    /// If the pool hasn't reached `max_size`, a new connection is created.
    /// Otherwise, returns `Error::PoolExhausted` without waiting. It also does
    /// so while callers of [`get_timeout`](Self::get_timeout) are waiting, so
    /// that it cannot overtake them.
    ///
    /// Cancel-safe: if the returned future is dropped while it is connecting,
    /// its reserved slot is released. If the pool is closed while connecting,
    /// the new connection is discarded and `Error::PoolClosed` is returned.
    pub async fn get(&self) -> Result<AsyncPooledConnection, Error> {
        let claim = {
            let mut inner = lock_async(&self.inner);
            if inner.closed {
                return Err(Error::PoolClosed);
            }
            if !inner.waiters.is_empty() || !inner.has_capacity() {
                return Err(inner.exhausted());
            }
            inner.claim()
        };
        self.lend(claim).await
    }

    /// Like [`get`](Self::get), but wait up to `timeout` for a lease to be
    /// returned instead of failing at once.
    ///
    /// Waiting callers are served in the order they started to wait. The
    /// timeout bounds the wait for capacity only, not the time to open a new
    /// connection. Returns `Error::PoolExhausted` when it expires and
    /// `Error::PoolClosed` if the pool is closed while waiting. Needs a Tokio
    /// runtime with the time driver enabled.
    ///
    /// Cancel-safe: a dropped future leaves the line and holds no capacity.
    pub async fn get_timeout(&self, timeout: Duration) -> Result<AsyncPooledConnection, Error> {
        // Check and claim under one lock: releasing it in between would let
        // another caller take the slot and fail this one without waiting.
        let arrival = {
            let mut inner = lock_async(&self.inner);
            if inner.closed {
                return Err(Error::PoolClosed);
            }
            if inner.waiters.is_empty() && inner.has_capacity() {
                Err(inner.claim())
            } else {
                let notify = Arc::new(Notify::new());
                inner.waiters.push_back(Arc::clone(&notify));
                Ok(Waiter {
                    pool: Arc::clone(&self.inner),
                    notify,
                })
            }
        };
        let waiter = match arrival {
            Ok(waiter) => waiter,
            Err(claim) => return self.lend(claim).await,
        };

        let deadline = tokio::time::Instant::now().checked_add(timeout);
        let turn = async {
            loop {
                {
                    let mut inner = lock_async(&self.inner);
                    if inner.closed {
                        return Err(Error::PoolClosed);
                    }
                    // `timeout` polls this before its timer, so check here too.
                    if deadline.is_some_and(|deadline| tokio::time::Instant::now() >= deadline) {
                        return Err(inner.exhausted());
                    }
                    let first = inner
                        .waiters
                        .front()
                        .is_some_and(|front| Arc::ptr_eq(front, &waiter.notify));
                    if first && inner.has_capacity() {
                        // Claim the slot before leaving the line.
                        return Ok(inner.claim());
                    }
                }
                waiter.notify.notified().await;
            }
        };
        let claimed = match tokio::time::timeout(timeout, turn).await {
            Ok(claimed) => claimed?,
            Err(_) => return Err(lock_async(&self.inner).exhausted()),
        };
        drop(waiter);
        self.lend(claimed).await
    }

    /// Turn a claimed slot into a lease: hand out the idle connection, after a
    /// ping if asked for, or open a new one.
    async fn lend(&self, claim: Claim) -> Result<AsyncPooledConnection, Error> {
        let Claim { mut idle, dsn } = claim;
        // Releases the slot if this future is cancelled or fails.
        let reservation = Reservation {
            pool: Some(Arc::clone(&self.inner)),
        };
        while let Some(mut client) = idle.take() {
            if !lock_async(&self.inner).ping_idle {
                return Ok(reservation.into_lease(client));
            }
            let alive = client.ping().await.is_ok();
            let mut inner = lock_async(&self.inner);
            if inner.closed {
                return Err(Error::PoolClosed);
            }
            if alive {
                drop(inner);
                return Ok(reservation.into_lease(client));
            }
            // Dead: discard it and try the next one, or connect.
            idle = inner.idle.pop_front();
        }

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
            for waiter in &inner.waiters {
                waiter.notify_one();
            }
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

    // A server that accepts TCP and never answers keeps a connect pending; a
    // closed port fails it at once. Neither needs CUBRID.
    fn refused_dsn() -> String {
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .unwrap()
            .local_addr()
            .unwrap()
            .port();
        format!("cubrid://dba:@127.0.0.1:{port}/testdb")
    }

    /// Pools of size one whose only slot is marked as leased.
    fn full_pools() -> (SyncPool, AsyncPool) {
        let config = PoolConfig::new(&refused_dsn()).max_size(1).min_idle(0);
        let sync = SyncPool::new(config.clone()).unwrap();
        sync.inner.lock().unwrap().active_count = 1;
        let pool = AsyncPool {
            inner: Arc::new(Mutex::new(AsyncPoolInner {
                config,
                idle: VecDeque::new(),
                active_count: 1,
                closed: false,
                ping_idle: false,
                waiters: VecDeque::new(),
            })),
        };
        (sync, pool)
    }

    fn until(ready: impl Fn() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !ready() {
            assert!(Instant::now() < deadline, "condition never became true");
            std::thread::sleep(Duration::from_millis(1));
        }
    }

    async fn until_async(ready: impl Fn() -> bool) {
        for _ in 0..5000 {
            if ready() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        panic!("condition never became true");
    }

    #[test]
    fn sync_get_timeout_expires_and_leaves_the_line() {
        let (pool, _) = full_pools();
        let started = Instant::now();
        let outcome = pool.get_timeout(Duration::from_millis(30));
        assert!(matches!(outcome, Err(Error::PoolExhausted { max: 1 })));
        assert!(started.elapsed() >= Duration::from_millis(30));
        assert!(pool.inner.lock().unwrap().waiters.is_empty());
    }

    /// A pool of size one, marked as leased, whose connects stay pending until
    /// the returned listener accepts and drops them.
    fn held_config() -> (std::net::TcpListener, PoolConfig) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let dsn = format!("cubrid://dba:@127.0.0.1:{port}/testdb");
        (listener, PoolConfig::new(&dsn).max_size(1).min_idle(0))
    }

    #[test]
    fn sync_waiters_are_served_in_order_and_get_does_not_overtake() {
        let (listener, config) = held_config();
        let pool = SyncPool::new(config).unwrap();
        pool.inner.lock().unwrap().active_count = 1;
        let line = || pool.inner.lock().unwrap().waiters.clone();
        std::thread::scope(|scope| {
            for id in 0..3 {
                let pool = &pool;
                scope.spawn(move || {
                    let outcome = pool.get_timeout(Duration::from_secs(5));
                    assert!(matches!(outcome, Err(Error::Client(_))));
                });
                until(|| line().len() == id + 1);
            }
            assert!(matches!(pool.get(), Err(Error::PoolExhausted { .. })));
            pool.inner.lock().unwrap().release_slot();
            // Tickets were handed out in start order; each failed connect
            // passes the slot to the next one.
            for left in [vec![1, 2], vec![2], vec![]] {
                until(|| line().len() == left.len());
                assert_eq!(line(), left);
                drop(listener.accept().unwrap());
            }
        });
        assert_eq!(pool.status().active_count, 0);
    }

    #[test]
    fn sync_close_wakes_waiters() {
        let (pool, _) = full_pools();
        std::thread::scope(|scope| {
            let waiting = scope.spawn(|| pool.get_timeout(Duration::from_secs(5)));
            until(|| pool.inner.lock().unwrap().waiters.len() == 1);
            pool.close();
            assert!(matches!(waiting.join().unwrap(), Err(Error::PoolClosed)));
        });
    }

    #[tokio::test]
    async fn async_get_timeout_expires_and_cancellation_leaves_the_line() {
        let (_, pool) = full_pools();
        let pool = Arc::new(pool);
        let outcome = pool.get_timeout(Duration::from_millis(30)).await;
        assert!(matches!(outcome, Err(Error::PoolExhausted { max: 1 })));

        let waiting = tokio::spawn({
            let pool = Arc::clone(&pool);
            async move { pool.get_timeout(Duration::from_secs(5)).await.map(|_| ()) }
        });
        until_async(|| lock_async(&pool.inner).waiters.len() == 1).await;
        assert!(matches!(pool.get().await, Err(Error::PoolExhausted { .. })));
        waiting.abort();
        assert!(waiting.await.unwrap_err().is_cancelled());
        let inner = lock_async(&pool.inner);
        assert!(inner.waiters.is_empty());
        assert_eq!(inner.active_count, 1);
    }

    #[tokio::test]
    async fn async_release_passes_down_the_line_and_close_wakes_waiters() {
        let (_, pool) = full_pools();
        let pool = Arc::new(pool);
        let spawn_waiter = || {
            let pool = Arc::clone(&pool);
            tokio::spawn(async move { pool.get_timeout(Duration::from_secs(5)).await.map(|_| ()) })
        };
        let first = spawn_waiter();
        until_async(|| lock_async(&pool.inner).waiters.len() == 1).await;
        let second = spawn_waiter();
        until_async(|| lock_async(&pool.inner).waiters.len() == 2).await;

        // One released slot reaches both: the first fails to connect to the
        // closed port and hands the slot on.
        release_slot(&mut lock_async(&pool.inner));
        assert!(matches!(first.await.unwrap(), Err(Error::AsyncClient(_))));
        assert!(matches!(second.await.unwrap(), Err(Error::AsyncClient(_))));
        assert_eq!(lock_async(&pool.inner).active_count, 0);

        lock_async(&pool.inner).active_count = 1;
        let third = spawn_waiter();
        until_async(|| lock_async(&pool.inner).waiters.len() == 1).await;
        pool.close().await;
        assert!(matches!(third.await.unwrap(), Err(Error::PoolClosed)));
    }

    // Two callers racing for the only slot: the loser must wait, not fail at
    // once. The server accepts TCP and never answers, so the winner keeps it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn async_get_timeout_waits_when_it_loses_the_race_for_a_slot() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let config = PoolConfig::new(&format!("cubrid://dba:@127.0.0.1:{port}/testdb"))
            .max_size(1)
            .min_idle(0);
        for _ in 0..200 {
            let pool = Arc::new(AsyncPool::new(config.clone()).await.unwrap());
            let start = Arc::new(tokio::sync::Barrier::new(2));
            let callers: Vec<_> = (0..2)
                .map(|_| {
                    let (pool, start) = (Arc::clone(&pool), Arc::clone(&start));
                    tokio::spawn(async move {
                        start.wait().await;
                        pool.get_timeout(Duration::from_secs(10)).await.map(|_| ())
                    })
                })
                .collect();
            tokio::time::sleep(Duration::from_millis(2)).await;
            assert!(callers.iter().all(|caller| !caller.is_finished()));
            for caller in callers {
                caller.abort();
                let _ = caller.await;
            }
        }
    }

    #[tokio::test]
    async fn async_waiters_claim_capacity_in_arrival_order() {
        let (_listener, config) = held_config();
        let pool = Arc::new(AsyncPool::new(config).await.unwrap());
        lock_async(&pool.inner).active_count = 1;
        let spawn_waiter = || {
            let pool = Arc::clone(&pool);
            tokio::spawn(async move { pool.get_timeout(Duration::from_secs(5)).await.map(|_| ()) })
        };
        let first = spawn_waiter();
        until_async(|| lock_async(&pool.inner).waiters.len() == 1).await;
        let _second = spawn_waiter();
        until_async(|| lock_async(&pool.inner).waiters.len() == 2).await;
        let second_place = Arc::clone(&lock_async(&pool.inner).waiters[1]);

        release_slot(&mut lock_async(&pool.inner));
        until_async(|| lock_async(&pool.inner).waiters.len() == 1).await;
        assert!(Arc::ptr_eq(
            &lock_async(&pool.inner).waiters[0],
            &second_place
        ));
        assert!(!first.is_finished(), "the first caller is connecting");
    }

    // Capacity that frees up after the deadline must not be claimed.
    #[tokio::test]
    async fn async_expired_waiter_does_not_claim_late_capacity() {
        let (_, pool) = full_pools();
        let pool = Arc::new(pool);
        let waiting = tokio::spawn({
            let pool = Arc::clone(&pool);
            async move {
                pool.get_timeout(Duration::from_millis(20))
                    .await
                    .map(|_| ())
            }
        });
        until_async(|| lock_async(&pool.inner).waiters.len() == 1).await;
        // Block the only runtime thread past the deadline, then free the slot.
        std::thread::sleep(Duration::from_millis(40));
        release_slot(&mut lock_async(&pool.inner));
        assert!(matches!(
            waiting.await.unwrap(),
            Err(Error::PoolExhausted { .. })
        ));
    }

    // A lease from a new connection must not keep the pool state alive for ever.
    #[test]
    fn reservation_gives_up_its_pool_reference() {
        let (_, pool) = full_pools();
        let reservation = Reservation {
            pool: Some(Arc::clone(&pool.inner)),
        };
        drop(reservation);
        assert_eq!(Arc::strong_count(&pool.inner), 1);
    }
}
