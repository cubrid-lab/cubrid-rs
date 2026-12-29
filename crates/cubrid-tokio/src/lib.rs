//! Async CUBRID database client built on tokio.
//!
//! Provides a non-blocking, async TCP client for CUBRID using the CAS
//! wire protocol with tokio for I/O.
//!
//! # Quick Start
//!
//! ```rust,no_run
//! use cubrid_tokio::Client;
//! use cubrid_protocol::value::Value;
//!
//! #[tokio::main]
//! async fn main() -> Result<(), cubrid_tokio::Error> {
//!     let mut client = Client::connect("cubrid://dba:@localhost:33000/demodb").await?;
//!
//!     // Execute a DDL/DML statement
//!     let affected = client.execute(
//!         "CREATE TABLE IF NOT EXISTS t (id INT AUTO_INCREMENT PRIMARY KEY, name VARCHAR(100))",
//!         &[],
//!     ).await?;
//!
//!     // Execute with parameters
//!     client.execute("INSERT INTO t (name) VALUES (?)", &[Value::from("hello")]).await?;
//!
//!     // Query rows
//!     let rows = client.query("SELECT id, name FROM t WHERE name = ?", &[Value::from("hello")]).await?;
//!     for row in &rows {
//!         println!("{:?}", row);
//!     }
//!
//!     // Transactions: rolled back when dropped without `commit`
//!     let mut tx = client.transaction()?;
//!     tx.execute("INSERT INTO t (name) VALUES (?)", &[Value::from("tx_test")]).await?;
//!     tx.commit().await?;
//!
//!     client.close().await?;
//!     Ok(())
//! }
//! ```

#![deny(unsafe_code)]
#![warn(missing_docs)]
#![warn(clippy::all)]

mod borrowed;
mod conn;

pub use borrowed::{BorrowedStatement, Transaction};
pub use cubrid_client::Dsn;

use cubrid_protocol::codec::PacketReader;
use cubrid_protocol::constants::*;
use cubrid_protocol::handshake;
use cubrid_protocol::request;
use cubrid_protocol::response;
use cubrid_protocol::types::*;
use cubrid_protocol::value::Value;
use cubrid_protocol::ProtocolError;

use conn::AsyncConnection;
use thiserror::Error;

/// Async client errors.
#[derive(Debug, Error)]
pub enum Error {
    /// Protocol-level error.
    #[error("protocol error: {0}")]
    Protocol(#[from] ProtocolError),

    /// I/O error.
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),

    /// Invalid DSN format.
    #[error("invalid DSN: {0}")]
    InvalidDsn(String),

    /// Connection is closed.
    #[error("connection closed")]
    ConnectionClosed,

    /// Server returned an error.
    #[error("server error {code}: {message}")]
    ServerError {
        /// CUBRID error code.
        code: i32,
        /// Error message from server.
        message: String,
    },
}

/// Hand out a process-unique id for each connected client.
///
/// A prepared handle is only valid on the CAS session that created it, so a
/// [`Statement`] records the id of its client and refuses any other.
fn next_session_id() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// An async CUBRID database client using tokio.
///
/// Connects to a CUBRID broker via TCP and communicates using the CAS
/// wire protocol. All operations are async.
///
/// # Connection Lifecycle
///
/// 1. [`Client::connect`] — parse DSN, TCP connect, broker handshake, open database
/// 2. Use [`Client::query`], [`Client::execute`] for SQL operations
/// 3. [`Client::close`] — send ConClose, drop TCP connection
pub struct Client {
    conn: Option<AsyncConnection>,
    auto_commit: bool,
    /// A statement was sent with auto-commit off and no COMMIT/ROLLBACK has completed since.
    in_transaction: bool,
    /// A dropped transaction still has to be rolled back; see [`Client::settle`].
    owes_rollback: bool,
    /// Handles of dropped statements that still have to be closed; see [`Client::settle`].
    owed_handles: Vec<i32>,
    /// Process-unique id; see [`next_session_id`].
    session: u64,
    proto_version: i32,
}

impl Client {
    /// Connect to a CUBRID database asynchronously.
    ///
    /// # DSN Format
    ///
    /// ```text
    /// cubrid://[user[:password]]@host[:port]/database[?autocommit=true&timeout=30]
    /// ```
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// use cubrid_tokio::Client;
    ///
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), cubrid_tokio::Error> {
    /// let mut client = Client::connect("cubrid://dba:@localhost:33000/demodb").await?;
    /// # Ok(())
    /// # }
    /// ```
    pub async fn connect(dsn: &str) -> Result<Self, Error> {
        let parsed = Dsn::parse(dsn).map_err(|e| Error::InvalidDsn(e.to_string()))?;
        Self::connect_with_dsn(&parsed).await
    }

    /// Connect using a pre-parsed [`Dsn`].
    pub async fn connect_with_dsn(dsn: &Dsn) -> Result<Self, Error> {
        // Connect, redirect and open-database share one deadline.
        conn::bounded(dsn.timeout, Self::handshake(dsn)).await
    }

    async fn handshake(dsn: &Dsn) -> Result<Self, Error> {
        #[cfg(not(feature = "tls"))]
        if dsn.ssl {
            return Err(Error::InvalidDsn(
                "ssl=true requires the `tls` cargo feature".to_string(),
            ));
        }
        // Load the trust roots before touching the network.
        // Reading `ssl_ca` can block (slow disk, FIFO): keep it off the executor,
        // where the connect deadline can still interrupt the wait.
        #[cfg(feature = "tls")]
        let tls = if dsn.ssl {
            let dsn = dsn.clone();
            let loaded =
                tokio::task::spawn_blocking(move || cubrid_client::tls::client_config(&dsn));
            Some(loaded.await.map_err(std::io::Error::other)??)
        } else {
            None
        };

        let mut conn = AsyncConnection::connect(&dsn.host, dsn.port, dsn.timeout).await?;

        // Step 1: Broker handshake — send ClientInfoExchange (10 bytes)
        let exchange = if dsn.ssl {
            handshake::write_ssl_client_info_exchange()
        } else {
            handshake::write_client_info_exchange()
        };
        conn.write_raw(&exchange).await?;

        // Step 2: Read 4-byte redirect port
        let port_bytes = conn.read_exact_bytes(BROKER_RESPONSE_SIZE).await?;
        let redirect_port =
            handshake::parse_client_info_exchange(port_bytes[..4].try_into().unwrap());

        if redirect_port < 0 {
            return Err(Error::ServerError {
                code: redirect_port,
                message: "broker rejected connection".to_string(),
            });
        }

        // Step 3: If redirect_port > 0, reconnect to the CAS port
        if redirect_port > 0 {
            conn = AsyncConnection::connect(&dsn.host, redirect_port as u16, dsn.timeout).await?;
        }

        // Nothing sensitive has been sent yet: credentials follow inside TLS.
        #[cfg(feature = "tls")]
        if let Some((config, name)) = tls {
            conn = conn.start_tls(config, name).await?;
        }

        // Step 4: Send OpenDatabase (628 bytes, unframed)
        let open_db = handshake::write_open_database(&dsn.database, &dsn.user, &dsn.password);
        conn.write_raw(&open_db).await?;

        // Step 5: Receive framed OpenDatabase response
        let response_data = conn.recv_framed().await?;
        let result = handshake::parse_open_database(&response_data)?;

        conn.set_cas_info(result.cas_info);

        Ok(Client {
            conn: Some(conn),
            auto_commit: dsn.auto_commit,
            in_transaction: false,
            owes_rollback: false,
            owed_handles: Vec::new(),
            session: next_session_id(),
            proto_version: result.proto_version,
        })
    }

    /// Execute a SQL statement and return the number of affected rows.
    ///
    /// Uses PrepareAndExecute (FC=41) for a single round trip.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use cubrid_tokio::Client;
    /// # use cubrid_protocol::value::Value;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), cubrid_tokio::Error> {
    /// # let mut client = Client::connect("cubrid://dba:@localhost:33000/demodb").await?;
    /// let affected = client.execute("INSERT INTO t (name) VALUES (?)", &[Value::from("hello")]).await?;
    /// assert_eq!(affected, 1);
    /// # Ok(())
    /// # }
    /// ```
    pub async fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, Error> {
        if !params.is_empty() {
            // Parameters travel as typed bind values, never as SQL text: prepare,
            // execute with the bound values, then release the handle.
            let mut stmt = self.prepare(sql).await?;
            let result = stmt.execute(self, params).await;
            let _ = stmt.close(self).await;
            return result;
        }
        self.settle().await?;
        let auto_commit = self.auto_commit;
        self.in_transaction |= !auto_commit;
        let proto_version = self.proto_version;
        let conn = self.conn_mut()?;

        let cas_info = conn.cas_info();
        let req = request::write_prepare_and_execute(sql, auto_commit, &cas_info);
        let resp = conn.round_trip(&req).await?;

        let parsed = response::parse_prepare_and_execute(&resp, proto_version);
        let result = match self.keep_or_close(&resp, parsed).await {
            Ok(result) => result,
            Err(error) => return Err(self.end_undecoded(&resp, error).await),
        };

        // Read this first: a lost reply to the cleanup below is not an error by itself.
        let uncommitted = self.auto_commit_is_pending();
        // Close the server-side query handle immediately
        if result.query_handle > 0 {
            self.close_query_handle(result.query_handle).await;
        }
        if uncommitted {
            self.commit_pending().await?;
        }

        let mut affected: u64 = 0;
        for info in &result.result_infos {
            // A negative count from the server must not wrap or overflow.
            affected = affected.saturating_add(u64::try_from(info.result_count).unwrap_or(0));
        }
        Ok(affected)
    }

    /// Execute a SQL query and return all rows.
    ///
    /// Uses PrepareAndExecute (FC=41) for a single round trip,
    /// then fetches remaining rows via Fetch (FC=8) if needed.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use cubrid_tokio::Client;
    /// # use cubrid_protocol::value::Value;
    /// # #[tokio::main]
    /// # async fn main() -> Result<(), cubrid_tokio::Error> {
    /// # let mut client = Client::connect("cubrid://dba:@localhost:33000/demodb").await?;
    /// let rows = client.query("SELECT * FROM t WHERE id > ?", &[Value::Int(0)]).await?;
    /// for row in &rows {
    ///     println!("{:?}", row);
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn query(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult, Error> {
        if !params.is_empty() {
            // Parameters travel as typed bind values, never as SQL text: prepare,
            // execute with the bound values, then release the handle.
            let mut stmt = self.prepare(sql).await?;
            let result = stmt.query_with(self, params).await;
            let _ = stmt.close(self).await;
            return result;
        }
        self.settle().await?;
        let auto_commit = self.auto_commit;
        self.in_transaction |= !auto_commit;
        let proto_version = self.proto_version;
        let conn = self.conn_mut()?;

        let cas_info = conn.cas_info();
        let req = request::write_prepare_and_execute(sql, auto_commit, &cas_info);
        let resp = conn.round_trip(&req).await?;

        let parsed = response::parse_prepare_and_execute(&resp, proto_version);
        let result = match self.keep_or_close(&resp, parsed).await {
            Ok(result) => result,
            Err(error) => return Err(self.end_undecoded(&resp, error).await),
        };

        let query_handle = result.query_handle;
        let total_count = result.total_tuple_count;
        let columns = result.columns.clone();
        let stmt_type = result.statement_type;
        let mut all_rows = result.rows;

        // Fetch remaining rows if needed
        let fetched = if stmt_type.returns_rows() && (all_rows.len() as i32) < total_count {
            self.fetch_remaining(
                query_handle,
                &columns,
                stmt_type,
                total_count,
                &mut all_rows,
            )
            .await
        } else {
            Ok(())
        };

        // Read this first: a lost reply to the cleanup below is not an error by itself.
        let uncommitted = self.auto_commit_is_pending();
        // Close handle, also when a row could not be fetched or decoded
        if query_handle > 0 {
            self.close_query_handle(query_handle).await;
        }
        let committed = if uncommitted {
            self.commit_pending().await
        } else {
            Ok(())
        };
        // The error of the rows comes first; a failed COMMIT does not hide it.
        fetched.and(committed)?;

        if let Some(result) = self.get_statement_result(stmt_type).await? {
            return Ok(result);
        }

        Ok(QueryResult {
            columns,
            rows: all_rows,
            total_count,
        })
    }

    /// CAS returns no value for `GET ...` statements. The isolation level is
    /// read as a database parameter; the others are reported as unsupported
    /// rather than as an empty result.
    async fn get_statement_result(
        &mut self,
        stmt_type: StatementType,
    ) -> Result<Option<QueryResult>, Error> {
        match stmt_type {
            StatementType::GetIsolationLevel => {}
            StatementType::GetTimeout | StatementType::GetOptimizationLevel => {
                return Err(ProtocolError::InvalidPacket(format!(
                    "the value of a {stmt_type:?} statement is not available through CAS"
                ))
                .into());
            }
            _ => return Ok(None),
        }
        let conn = self.conn_mut()?;
        let req =
            request::write_get_db_parameter(request::DB_PARAM_ISOLATION_LEVEL, &conn.cas_info());
        let resp = conn.round_trip(&req).await?;
        let (level, new_cas_info) = response::parse_get_db_parameter(&resp)?;
        conn.set_cas_info(new_cas_info);
        let (columns, rows) = response::isolation_level_result(level)?;
        Ok(Some(QueryResult {
            total_count: rows.len() as i32,
            columns,
            rows,
        }))
    }

    /// Prepare a SQL statement for repeated execution.
    ///
    /// Returns a [`Statement`] that can be executed multiple times with
    /// different parameters. It has to be closed; prefer [`Client::statement`], which
    /// is closed after it is dropped, unless you use several prepared statements in turn.
    pub async fn prepare(&mut self, sql: &str) -> Result<Statement, Error> {
        self.settle().await?;
        let auto_commit = self.auto_commit;
        let conn = self.conn_mut()?;
        let cas_info = conn.cas_info();
        let req = request::write_prepare(sql, auto_commit, &cas_info);
        let resp = conn.round_trip(&req).await?;

        let parsed = response::parse_prepare(&resp);
        let result = self.keep_or_close(&resp, parsed).await?;

        Ok(Statement {
            query_handle: result.query_handle,
            statement_type: result.statement_type,
            bind_count: result.bind_count,
            columns: result.columns,
            closed: false,
            session: self.session,
        })
    }

    /// Commit the current transaction.
    ///
    /// Prefer [`Client::transaction`], which rolls back unless it is committed.
    pub async fn commit(&mut self) -> Result<(), Error> {
        self.settle().await?;
        self.end_tran(TransactionType::Commit).await
    }

    /// Rollback the current transaction.
    ///
    /// Prefer [`Client::transaction`], which rolls back unless it is committed.
    pub async fn rollback(&mut self) -> Result<(), Error> {
        self.settle().await?;
        self.end_tran(TransactionType::Rollback).await
    }

    /// Ping the server to check connectivity.
    ///
    /// Uses GetDbVersion (FC=15) as a lightweight health check.
    pub async fn ping(&mut self) -> Result<String, Error> {
        self.settle().await?;
        let auto_commit = self.auto_commit;
        let conn = self.conn_mut()?;
        let cas_info = conn.cas_info();
        let req = handshake::write_get_db_version(auto_commit, &cas_info);
        let resp = conn.round_trip(&req).await?;
        let (version, new_cas_info) = handshake::parse_get_db_version(&resp)?;
        conn.set_cas_info(new_cas_info);
        Ok(version)
    }

    /// Get the last auto-generated insert ID.
    pub async fn last_insert_id(&mut self) -> Result<String, Error> {
        let result = self.query("SELECT LAST_INSERT_ID()", &[]).await?;
        if let Some(row) = result.rows.first() {
            if let Some(value) = row.first() {
                return Ok(match value {
                    Value::Null => String::new(),
                    Value::Int(v) => v.to_string(),
                    Value::Long(v) => v.to_string(),
                    Value::Short(v) => v.to_string(),
                    Value::String(v) => v.clone(),
                    other => format!("{other:?}"),
                });
            }
        }
        Ok(String::new())
    }

    /// Set auto-commit mode.
    ///
    /// Turning it on does not end an open transaction: the next statement commits the
    /// earlier work too. Prefer [`Client::transaction`], which rolls back unless it is
    /// committed.
    pub fn set_auto_commit(&mut self, auto_commit: bool) {
        self.auto_commit = auto_commit;
    }

    /// Get current auto-commit mode.
    pub fn auto_commit(&self) -> bool {
        self.auto_commit
    }

    /// Whether a transaction may be open on this session.
    ///
    /// True once a statement was sent with auto-commit off, until a COMMIT or
    /// ROLLBACK completes. Conservative: it stays true if the outcome of such a
    /// statement is unknown, and while the ROLLBACK of a dropped [`Transaction`] has not
    /// been sent. Pools use it to decide whether a session is clean.
    pub fn in_transaction(&self) -> bool {
        self.in_transaction
    }

    /// Get the negotiated protocol version.
    pub fn proto_version(&self) -> i32 {
        self.proto_version
    }

    /// Close the connection gracefully.
    pub async fn close(&mut self) -> Result<(), Error> {
        if let Some(conn) = self.conn.take() {
            let cas_info = conn.cas_info();
            let req = handshake::write_con_close(&cas_info);
            let _ = conn.write_and_close(&req).await;
        }
        Ok(())
    }

    /// Check if the connection is closed.
    ///
    /// A connection whose response read failed is closed too: the stream is at an
    /// unknown position, so it is dropped rather than reused.
    pub fn is_closed(&self) -> bool {
        match &self.conn {
            Some(conn) => conn.is_broken(),
            None => true,
        }
    }

    // ─── Internal helpers ──────────────────────────────────────────────

    fn conn_mut(&mut self) -> Result<&mut AsyncConnection, Error> {
        if self.conn.as_ref().is_some_and(AsyncConnection::is_broken) {
            self.conn = None;
        }
        self.conn.as_mut().ok_or(Error::ConnectionClosed)
    }

    async fn end_tran(&mut self, tran_type: TransactionType) -> Result<(), Error> {
        let conn = self.conn_mut()?;
        let cas_info = conn.cas_info();
        let req = handshake::write_end_tran(tran_type, &cas_info);
        let resp = conn.round_trip(&req).await?;
        let new_cas_info = parse_simple_response(&resp)?;
        conn.set_cas_info(new_cas_info);
        self.in_transaction = false;
        Ok(())
    }

    /// Whether the server left the last statement uncommitted although auto-commit is on.
    ///
    /// The server commits a statement with rows when the last row is fetched. `execute` does
    /// not fetch, so the work of a `CALL` would stay open until a later request, and be
    /// lost if the connection closed first. The caller must commit it.
    fn auto_commit_is_pending(&self) -> bool {
        self.auto_commit
            && self
                .conn
                .as_ref()
                .is_some_and(|conn| transaction_is_open(&conn.cas_info()))
    }

    /// Take the parsed reply to PREPARE or PREPARE_AND_EXECUTE.
    ///
    /// The server has opened a query handle even if the rest of its reply cannot be decoded.
    /// Close it before returning that error: the server ends a session that leaves too many
    /// handles open.
    async fn keep_or_close<T>(
        &mut self,
        reply: &[u8],
        parsed: Result<(T, [u8; SIZE_CAS_INFO]), ProtocolError>,
    ) -> Result<T, Error> {
        match parsed {
            Ok((result, cas_info)) => {
                self.conn_mut()?.set_cas_info(cas_info);
                Ok(result)
            }
            Err(error) => {
                let mut reader = PacketReader::new(reply);
                if let (Ok(cas_info), Ok(handle)) = (reader.parse_cas_info(), reader.parse_int()) {
                    // The server's own error has a negative number here.
                    if handle > 0 {
                        self.conn_mut()?.set_cas_info(cas_info);
                        self.close_query_handle(handle).await;
                    }
                }
                Err(error.into())
            }
        }
    }

    /// Send the COMMIT that auto-commit still owes, see [`Self::auto_commit_is_pending`].
    ///
    /// A caller may return an earlier error instead of a failed COMMIT, so the failure is
    /// also kept in `in_transaction`.
    async fn commit_pending(&mut self) -> Result<(), Error> {
        let committed = self.end_tran(TransactionType::Commit).await;
        self.in_transaction = committed.is_err();
        committed
    }

    /// End the transaction of a statement whose reply cannot be decoded, and return that error.
    ///
    /// The statement ran, but its remaining rows are never fetched. Without this the server
    /// would keep the transaction and its table locks until a later request, although
    /// auto-commit is on. It is committed, as auto-commit does after the last row. The
    /// server ends the transaction of a statement that it refused itself.
    async fn end_undecoded(&mut self, reply: &[u8], error: Error) -> Error {
        if matches!(error, Error::Protocol(ProtocolError::ServerError { .. })) {
            return error;
        }
        if let (Ok(conn), Ok(cas_info)) =
            (self.conn_mut(), PacketReader::new(reply).parse_cas_info())
        {
            conn.set_cas_info(cas_info);
            if self.auto_commit_is_pending() {
                let _ = self.commit_pending().await;
            }
        }
        error
    }

    async fn close_query_handle(&mut self, handle: i32) {
        // Best-effort: ignore errors during cleanup
        let _ = self.release_handle(handle).await;
    }

    async fn release_handle(&mut self, handle: i32) -> Result<(), Error> {
        // A retired session must not carry cleanup either: the exchange could
        // consume the delayed reply of the interrupted request and make the
        // session look healthy again.
        let conn = self.conn_mut()?;
        let req = request::write_close_req_handle(handle, &conn.cas_info());
        parse_simple_response(&conn.round_trip(&req).await?)?;
        Ok(())
    }

    async fn fetch_remaining(
        &mut self,
        query_handle: i32,
        columns: &[ColumnMetaData],
        stmt_type: StatementType,
        total_count: i32,
        rows: &mut Vec<Vec<Value>>,
    ) -> Result<(), Error> {
        let fetch_size = DEFAULT_FETCH_SIZE;
        let mut fetched_count = rows.len() as i32;

        while fetched_count < total_count {
            let conn = self.conn_mut()?;
            let cas_info = conn.cas_info();
            let req = request::write_fetch(query_handle, fetched_count, fetch_size, &cas_info);
            let resp = conn.round_trip(&req).await?;

            // Also when a row cannot be decoded: the caller must know whether the server
            // has ended the transaction.
            if let Ok(new_cas_info) = PacketReader::new(&resp).parse_cas_info() {
                conn.set_cas_info(new_cas_info);
            }
            let (fetch_result, _) = response::parse_fetch(&resp, columns, stmt_type)?;

            if fetch_result.tuple_count == 0 {
                break;
            }
            fetched_count += fetch_result.tuple_count;
            rows.extend(fetch_result.rows);
        }
        Ok(())
    }
}

/// A prepared SQL statement (async).
///
/// Created via [`Client::prepare`]. Must be explicitly closed via [`Statement::close`]
/// to release the server-side query handle: it does not hold the connection, so `drop`
/// cannot do it. [`BorrowedStatement`] needs no `close`.
///
/// A statement belongs to the client (CAS session) that prepared it: `execute`,
/// `query_with` and `close` return an error for any other client instead of
/// sending it a handle it does not own.
///
/// Parameters are bound server-side as typed values (Execute, function code 3),
/// separate from the SQL text. The number of parameters must equal the number of
/// `?` placeholders, and an empty byte string is rejected because the server
/// would read it as NULL; both errors are returned before anything is sent.
pub struct Statement {
    query_handle: i32,
    statement_type: StatementType,
    bind_count: i32,
    columns: Vec<ColumnMetaData>,
    closed: bool,
    /// Id of the client (CAS session) that prepared this statement.
    session: u64,
}

impl Statement {
    /// Refuse a client other than the one that prepared this statement: the
    /// server-side handle exists only on that CAS session.
    fn check_owner(&self, client: &Client) -> Result<(), Error> {
        if client.session == self.session {
            Ok(())
        } else {
            Err(Error::Protocol(ProtocolError::InvalidPacket(
                "statement was prepared on a different client session".to_string(),
            )))
        }
    }

    /// Execute this prepared statement with the given parameters.
    ///
    /// Returns the number of affected rows.
    pub async fn execute(&mut self, client: &mut Client, params: &[Value]) -> Result<u64, Error> {
        if self.closed {
            return Err(Error::ConnectionClosed);
        }
        self.check_owner(client)?;
        request::check_bind_params(self.bind_count, params)?;
        client.settle().await?;
        let auto_commit = client.auto_commit;
        client.in_transaction |= !auto_commit;
        let proto_version = client.proto_version;
        let conn = client.conn_mut()?;
        let cas_info = conn.cas_info();
        let req = request::write_execute(
            self.query_handle,
            self.statement_type,
            params,
            auto_commit,
            &cas_info,
        );
        let resp = conn.round_trip(&req).await?;

        let parsed =
            response::parse_execute(&resp, &self.columns, self.statement_type, proto_version);
        let result = match parsed {
            Ok((result, new_cas_info)) => {
                conn.set_cas_info(new_cas_info);
                result
            }
            Err(error) => return Err(client.end_undecoded(&resp, error.into()).await),
        };
        if client.auto_commit_is_pending() {
            client.commit_pending().await?;
        }

        let mut affected: u64 = 0;
        for info in &result.result_infos {
            // A negative count from the server must not wrap or overflow.
            affected = affected.saturating_add(u64::try_from(info.result_count).unwrap_or(0));
        }
        Ok(affected)
    }

    /// Query this prepared statement using the client connection.
    pub async fn query_with(
        &mut self,
        client: &mut Client,
        params: &[Value],
    ) -> Result<QueryResult, Error> {
        if self.closed {
            return Err(Error::ConnectionClosed);
        }
        self.check_owner(client)?;
        request::check_bind_params(self.bind_count, params)?;
        client.settle().await?;
        let auto_commit = client.auto_commit;
        client.in_transaction |= !auto_commit;
        let proto_version = client.proto_version;
        let conn = client.conn_mut()?;
        let cas_info = conn.cas_info();
        let req = request::write_execute(
            self.query_handle,
            self.statement_type,
            params,
            auto_commit,
            &cas_info,
        );
        let resp = conn.round_trip(&req).await?;

        let parsed =
            response::parse_execute(&resp, &self.columns, self.statement_type, proto_version);
        let result = match parsed {
            Ok((result, new_cas_info)) => {
                conn.set_cas_info(new_cas_info);
                result
            }
            Err(error) => return Err(client.end_undecoded(&resp, error.into()).await),
        };

        let total_count = result.total_tuple_count;
        let mut all_rows = result.rows;

        // Fetch remaining rows
        let fetched = if self.statement_type.returns_rows() && (all_rows.len() as i32) < total_count
        {
            client
                .fetch_remaining(
                    self.query_handle,
                    &self.columns,
                    self.statement_type,
                    total_count,
                    &mut all_rows,
                )
                .await
        } else {
            Ok(())
        };
        let committed = if client.auto_commit_is_pending() {
            client.commit_pending().await
        } else {
            Ok(())
        };
        fetched.and(committed)?;

        if let Some(result) = client.get_statement_result(self.statement_type).await? {
            return Ok(result);
        }

        Ok(QueryResult {
            columns: self.columns.clone(),
            rows: all_rows,
            total_count,
        })
    }

    /// Get the number of bind parameters.
    pub fn bind_count(&self) -> i32 {
        self.bind_count
    }

    /// Get the statement type.
    pub fn statement_type(&self) -> StatementType {
        self.statement_type
    }

    /// Get column metadata.
    pub fn columns(&self) -> &[ColumnMetaData] {
        &self.columns
    }

    /// Close the prepared statement, releasing the server-side handle.
    pub async fn close(&mut self, client: &mut Client) -> Result<(), Error> {
        if self.closed {
            return Ok(());
        }
        self.check_owner(client)?;
        self.closed = true;
        if self.query_handle > 0 {
            client.settle().await?;
            client.close_query_handle(self.query_handle).await;
            self.query_handle = 0;
        }
        Ok(())
    }
}

/// Result of an async query operation.
#[derive(Debug, Clone)]
pub struct QueryResult {
    /// Column metadata.
    pub columns: Vec<ColumnMetaData>,
    /// All rows. Each row is a `Vec<Value>` matching the column order.
    pub rows: Vec<Vec<Value>>,
    /// Total number of matching rows (server-reported).
    pub total_count: i32,
}

impl QueryResult {
    /// Get column names.
    pub fn column_names(&self) -> Vec<&str> {
        self.columns.iter().map(|c| c.name.as_str()).collect()
    }

    /// Number of rows returned.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Check if result is empty.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

impl<'a> IntoIterator for &'a QueryResult {
    type Item = &'a Vec<Value>;
    type IntoIter = std::slice::Iter<'a, Vec<Value>>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.iter()
    }
}

impl IntoIterator for QueryResult {
    type Item = Vec<Value>;
    type IntoIter = std::vec::IntoIter<Vec<Value>>;

    fn into_iter(self) -> Self::IntoIter {
        self.rows.into_iter()
    }
}

// ─── Helpers ─────────────────────────────────────────────────────────────────

/// Parse a simple response that only contains CAS_INFO + response_code.
fn parse_simple_response(data: &[u8]) -> Result<[u8; SIZE_CAS_INFO], Error> {
    let mut reader = PacketReader::new(data);
    let cas_info = reader.parse_cas_info()?;
    let code = reader.parse_int()?;
    if code < 0 {
        let (err_code, message) = reader.read_error(reader.remaining())?;
        return Err(Error::Protocol(ProtocolError::ServerError {
            code: err_code,
            message,
        }));
    }
    Ok(cas_info)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_simple_response_success() {
        let mut data = Vec::new();
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]); // cas_info
        data.extend_from_slice(&0i32.to_be_bytes()); // response_code = 0 (success)
        let cas_info = parse_simple_response(&data).unwrap();
        assert_eq!(cas_info, [0x01, 0x02, 0x03, 0x04]);
    }

    #[test]
    fn test_parse_simple_response_error() {
        let mut data = Vec::new();
        data.extend_from_slice(&[0x01, 0x02, 0x03, 0x04]); // cas_info
        data.extend_from_slice(&(-1i32).to_be_bytes()); // response_code = -1 (error)
        data.extend_from_slice(&(-1i32).to_be_bytes()); // indicator
        data.extend_from_slice(&(-1001i32).to_be_bytes()); // error code
        data.extend_from_slice(b"test error\0"); // error message
        let result = parse_simple_response(&data);
        assert!(result.is_err());
    }

    #[test]
    fn test_error_display() {
        let err = Error::InvalidDsn("bad url".to_string());
        assert_eq!(err.to_string(), "invalid DSN: bad url");

        let err = Error::ServerError {
            code: -1001,
            message: "syntax error".to_string(),
        };
        assert_eq!(err.to_string(), "server error -1001: syntax error");

        let err = Error::ConnectionClosed;
        assert_eq!(err.to_string(), "connection closed");
    }

    #[test]
    fn test_query_result_column_names() {
        let qr = QueryResult {
            columns: vec![
                ColumnMetaData {
                    column_type: DataType::Int,
                    scale: 0,
                    precision: 10,
                    name: "id".to_string(),
                    real_name: "id".to_string(),
                    table_name: "t".to_string(),
                    is_nullable: false,
                    default_value: String::new(),
                    is_auto_increment: true,
                    is_unique_key: false,
                    is_primary_key: true,
                    is_foreign_key: false,
                },
                ColumnMetaData {
                    column_type: DataType::String,
                    scale: 0,
                    precision: 100,
                    name: "name".to_string(),
                    real_name: "name".to_string(),
                    table_name: "t".to_string(),
                    is_nullable: true,
                    default_value: String::new(),
                    is_auto_increment: false,
                    is_unique_key: false,
                    is_primary_key: false,
                    is_foreign_key: false,
                },
            ],
            rows: vec![],
            total_count: 0,
        };
        assert_eq!(qr.column_names(), vec!["id", "name"]);
        assert!(qr.is_empty());
        assert_eq!(qr.len(), 0);
    }

    #[test]
    fn test_query_result_with_rows() {
        let qr = QueryResult {
            columns: vec![],
            rows: vec![
                vec![Value::Int(1), Value::from("hello")],
                vec![Value::Int(2), Value::from("world")],
            ],
            total_count: 2,
        };
        assert_eq!(qr.len(), 2);
        assert!(!qr.is_empty());
    }

    #[test]
    fn test_query_result_into_iter() {
        let qr = QueryResult {
            columns: vec![],
            rows: vec![vec![Value::Int(1)], vec![Value::Int(2)]],
            total_count: 2,
        };

        let mut count = 0;
        for row in &qr {
            assert!(!row.is_empty());
            count += 1;
        }
        assert_eq!(count, 2);

        // Test owned iteration
        let collected: Vec<Vec<Value>> = qr.into_iter().collect();
        assert_eq!(collected.len(), 2);
    }

    #[test]
    fn test_statement_accessors() {
        let stmt = Statement {
            query_handle: 1,
            statement_type: StatementType::Select,
            bind_count: 3,
            columns: vec![],
            closed: false,
            session: 0,
        };
        assert_eq!(stmt.bind_count(), 3);
        assert_eq!(stmt.statement_type(), StatementType::Select);
        assert!(stmt.columns().is_empty());
    }

    #[tokio::test]
    async fn a_framing_error_closes_the_client_and_nothing_is_retried() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            let _ = sock.write_all(&u32::MAX.to_be_bytes()).await;
            let mut rest = Vec::new();
            let _ = sock.read_to_end(&mut rest).await;
            rest.len()
        });
        let mut conn =
            AsyncConnection::connect("127.0.0.1", port, std::time::Duration::from_secs(5))
                .await
                .unwrap();
        assert!(conn.recv_framed().await.is_err());
        let mut client = Client {
            conn: Some(conn),
            auto_commit: true,
            in_transaction: false,
            owes_rollback: false,
            owed_handles: Vec::new(),
            session: 0,
            proto_version: 0,
        };

        assert!(client.is_closed());
        assert!(matches!(
            client.query("SELECT 1", &[]).await,
            Err(Error::ConnectionClosed)
        ));
        assert!(
            client.conn.is_none(),
            "the broken connection must be dropped"
        );
        assert_eq!(server.await.unwrap(), 0, "no SQL may reach the server");
    }

    /// A local CAS peer. It reads the first request, runs `reply`, then counts
    /// every byte the client sends afterwards (a retry or a next request).
    async fn cancel_peer<F, Fut>(reply: F) -> (Client, tokio::task::JoinHandle<usize>)
    where
        F: FnOnce(tokio::net::TcpStream) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = tokio::net::TcpStream> + Send,
    {
        use tokio::io::AsyncReadExt;

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let peer = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            // Read exactly one framed request: [DATA_LENGTH][CAS_INFO + body].
            let mut len = [0u8; 4];
            sock.read_exact(&mut len).await.unwrap();
            let mut request = vec![0u8; u32::from_be_bytes(len) as usize + 4];
            sock.read_exact(&mut request).await.unwrap();
            let mut sock = reply(sock).await;
            let mut rest = Vec::new();
            let _ = sock.read_to_end(&mut rest).await;
            rest.len()
        });
        let conn = AsyncConnection::connect("127.0.0.1", port, std::time::Duration::from_secs(5))
            .await
            .unwrap();
        let client = Client {
            conn: Some(conn),
            auto_commit: false,
            in_transaction: false,
            owes_rollback: false,
            owed_handles: Vec::new(),
            session: 0,
            proto_version: 0,
        };
        (client, peer)
    }

    async fn assert_retired(mut client: Client, peer: tokio::task::JoinHandle<usize>) {
        assert!(
            client.is_closed(),
            "an interrupted request must retire the session"
        );
        assert!(matches!(
            client.commit().await,
            Err(Error::ConnectionClosed)
        ));
        assert!(client.conn.is_none());
        assert_eq!(
            peer.await.unwrap(),
            0,
            "nothing may be sent or replayed afterwards"
        );
    }

    #[tokio::test]
    async fn a_timeout_before_the_response_retires_the_session() {
        use tokio::io::AsyncWriteExt;
        let (mut client, peer) = cancel_peer(|mut sock| async move {
            // Leave the response unsent past the caller's timeout, then close.
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let _ = sock.shutdown().await;
            sock
        })
        .await;

        let outcome =
            tokio::time::timeout(std::time::Duration::from_millis(50), client.commit()).await;
        assert!(
            outcome.is_err(),
            "the request must still be waiting for its response"
        );
        assert_retired(client, peer).await;
    }

    #[tokio::test]
    async fn a_timeout_in_the_middle_of_a_response_retires_the_session() {
        use tokio::io::AsyncWriteExt;
        let (mut client, peer) = cancel_peer(|mut sock| async move {
            // Header and half a body, then silence.
            let _ = sock.write_all(&[0, 0, 0, 8, 0, 0, 0, 0, 1, 2]).await;
            tokio::time::sleep(std::time::Duration::from_millis(300)).await;
            let _ = sock.shutdown().await;
            sock
        })
        .await;

        let outcome =
            tokio::time::timeout(std::time::Duration::from_millis(50), client.commit()).await;
        assert!(outcome.is_err());
        assert_retired(client, peer).await;
    }

    #[tokio::test]
    async fn cleanup_is_not_sent_on_a_retired_session() {
        let (mut client, peer) = cancel_peer(|sock| async move { sock }).await;
        let outcome =
            tokio::time::timeout(std::time::Duration::from_millis(50), client.commit()).await;
        assert!(outcome.is_err());

        client.close_query_handle(1).await;

        assert!(client.conn.is_none(), "the retired session must be dropped");
        assert_eq!(peer.await.unwrap(), 0, "no cleanup request may be sent");
    }

    #[tokio::test]
    async fn a_request_dropped_before_it_starts_leaves_the_session_usable() {
        let (mut client, _peer) = cancel_peer(|sock| async move { sock }).await;
        drop(client.commit()); // never polled: no I/O happened
        assert!(!client.is_closed());
    }

    #[tokio::test]
    async fn a_completed_exchange_keeps_the_session_usable() {
        use tokio::io::AsyncWriteExt;
        let (mut client, _peer) = cancel_peer(|mut sock| async move {
            // END_TRAN reply: DATA_LENGTH 4 = result code only; CAS_INFO, then 0.
            let _ = sock.write_all(&[0, 0, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0]).await;
            sock
        })
        .await;
        client.commit().await.unwrap();
        assert!(!client.is_closed());
    }

    fn closed_client(session: u64) -> Client {
        Client {
            conn: None,
            auto_commit: true,
            in_transaction: false,
            owes_rollback: false,
            owed_handles: Vec::new(),
            session,
            proto_version: 0,
        }
    }

    fn statement_on(session: u64) -> Statement {
        Statement {
            query_handle: 7,
            statement_type: StatementType::Select,
            bind_count: 0,
            columns: vec![],
            closed: false,
            session,
        }
    }

    fn is_wrong_session(err: &Error) -> bool {
        matches!(err, Error::Protocol(ProtocolError::InvalidPacket(m)) if m.contains("different client session"))
    }

    #[tokio::test]
    async fn test_statement_refuses_a_different_session() {
        let mut other = closed_client(2);
        let mut stmt = statement_on(1);

        // The ownership check runs before any I/O or connection check.
        assert!(is_wrong_session(
            &stmt.execute(&mut other, &[]).await.unwrap_err()
        ));
        assert!(is_wrong_session(
            &stmt.query_with(&mut other, &[]).await.unwrap_err()
        ));
        assert!(is_wrong_session(&stmt.close(&mut other).await.unwrap_err()));
        // A refused close must not mark the statement closed: its owner can still close it.
        assert!(!stmt.closed);
        assert_eq!(stmt.query_handle, 7);

        // The owning session is accepted by the check (it then fails on the dead connection).
        let mut owner = closed_client(1);
        assert!(matches!(
            stmt.execute(&mut owner, &[]).await.unwrap_err(),
            Error::ConnectionClosed
        ));
    }
}
