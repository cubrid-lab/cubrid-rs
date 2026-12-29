//! A transaction and a prepared statement that borrow the [`Client`] for as long as they
//! live, so the compiler refuses any other use of the session meanwhile
//! (docs/adr/0006-borrowed-transactions-and-statements.md).
//!
//! `drop` cannot await. It records what is owed in the client, and `Client::settle` sends
//! that before the next request.

use cubrid_protocol::constants::TransactionType;
use cubrid_protocol::value::Value;
use cubrid_protocol::ProtocolError;

use crate::{Client, Error, QueryResult, Statement};

impl Client {
    /// Start a transaction that is rolled back unless it is committed.
    ///
    /// Sends nothing: CUBRID starts a transaction with the first statement. Auto-commit is
    /// off until the [`Transaction`] ends; then the mode from before is restored.
    ///
    /// # Errors
    ///
    /// [`Error::ConnectionClosed`] on a closed client, and an error while the session may
    /// hold an open transaction: earlier work would become part of the new one. Commit or
    /// roll it back first. A dropped [`Transaction`] is not an error: its ROLLBACK is sent
    /// before the first statement of the new one.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use cubrid_tokio::{Client, Error};
    /// async fn transfer(client: &mut Client) -> Result<(), Error> {
    ///     let mut tx = client.transaction()?;
    ///     tx.execute("UPDATE account SET amount = amount - 10 WHERE id = 1", &[]).await?;
    ///     // If this fails, `?` returns, and the first UPDATE is rolled back before the
    ///     // next request on this client.
    ///     tx.execute("UPDATE account SET amount = amount + 10 WHERE id = 2", &[]).await?;
    ///     tx.commit().await
    /// }
    /// ```
    pub fn transaction(&mut self) -> Result<Transaction<'_>, Error> {
        self.conn_mut()?;
        if self.in_transaction && !self.owes_rollback {
            return Err(Error::Protocol(ProtocolError::InvalidPacket(
                "the session may already hold an open transaction; commit or roll it back first"
                    .to_string(),
            )));
        }
        let auto_commit = std::mem::replace(&mut self.auto_commit, false);
        Ok(Transaction {
            client: self,
            auto_commit,
        })
    }

    /// Prepare a statement whose server handle is closed after it is dropped.
    ///
    /// It borrows the client, so only one can live at a time. For several prepared
    /// statements used in turn, see [`Client::prepare`].
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use cubrid_tokio::{Client, Error};
    /// # use cubrid_protocol::value::Value;
    /// # async fn example(client: &mut Client) -> Result<(), Error> {
    /// let mut insert = client.statement("INSERT INTO t (name) VALUES (?)").await?;
    /// for name in ["a", "b"] {
    ///     insert.execute(&[Value::from(name)]).await?;
    /// }
    /// # Ok(())
    /// # }
    /// ```
    pub async fn statement(&mut self, sql: &str) -> Result<BorrowedStatement<'_>, Error> {
        let statement = self.prepare(sql).await?;
        Ok(BorrowedStatement {
            client: self,
            statement,
        })
    }

    /// Send what dropped transactions and statements still owe: first the ROLLBACK, then
    /// the close of each handle.
    ///
    /// Every public function that sends a request calls this before anything else. Without
    /// it, a later statement would commit the abandoned work. If the ROLLBACK or a close
    /// fails, the session is retired and the caller must not send its request.
    pub(crate) async fn settle(&mut self) -> Result<(), Error> {
        if self.owes_rollback {
            self.rollback_or_retire().await?;
            self.owes_rollback = false;
        }
        while let Some(handle) = self.owed_handles.pop() {
            self.release_or_retire(handle).await?;
        }
        Ok(())
    }

    /// Close a server handle, or drop the connection.
    ///
    /// If the close fails, the handle may still be open, and nobody can close it later.
    /// Ending the session frees it.
    async fn release_or_retire(&mut self, handle: i32) -> Result<(), Error> {
        let result = self.release_handle(handle).await;
        if result.is_err() {
            self.conn = None;
        }
        result
    }

    /// Roll back, or drop the connection so that the server rolls back.
    ///
    /// Without the second step a session whose ROLLBACK was refused would stay usable, and
    /// a later statement could commit the abandoned work.
    async fn rollback_or_retire(&mut self) -> Result<(), Error> {
        let result = self.end_tran(TransactionType::Rollback).await;
        if result.is_err() {
            self.conn = None;
        }
        result
    }
}

/// An open transaction, from [`Client::transaction`].
///
/// Dropping it without [`commit`](Self::commit) rolls it back, also on an early return with
/// `?`, but not at once: `drop` cannot await, so the ROLLBACK is sent before the next request
/// on this client. If it fails, that request returns the error, is not sent, and the client
/// is closed.
///
/// **Until then the server keeps the transaction and its locks.** Call
/// [`rollback`](Self::rollback) when you abandon a transaction, or send any other request
/// soon, for example [`Client::ping`]. Closing or dropping the client ends the transaction
/// too. [`Client::in_transaction`] stays true while the rollback is owed, so a pool discards
/// such a session.
///
/// [`std::mem::forget`] skips the cleanup: auto-commit then stays off and
/// [`Client::in_transaction`] is true once a statement was sent.
#[must_use = "a transaction is rolled back when it is dropped"]
pub struct Transaction<'a> {
    client: &'a mut Client,
    /// The mode from before, restored on drop.
    auto_commit: bool,
}

impl Transaction<'_> {
    /// The client, for a request that opens the transaction on the server.
    ///
    /// The mark is set here because PREPARE alone does not set it, and the server then
    /// already holds locks for a transaction that has to end. It is set after an owed
    /// ROLLBACK, which clears it.
    async fn open(&mut self) -> Result<&mut Client, Error> {
        self.client.settle().await?;
        self.client.in_transaction = true;
        Ok(self.client)
    }

    /// Like [`Client::execute`], in this transaction.
    pub async fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, Error> {
        self.open().await?.execute(sql, params).await
    }

    /// Like [`Client::query`], in this transaction.
    pub async fn query(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult, Error> {
        self.open().await?.query(sql, params).await
    }

    /// Like [`Client::statement`], in this transaction. The statement has to be dropped or
    /// closed before the transaction can be used again.
    pub async fn statement(&mut self, sql: &str) -> Result<BorrowedStatement<'_>, Error> {
        self.open().await?.statement(sql).await
    }

    /// Like [`Client::last_insert_id`], in this transaction.
    pub async fn last_insert_id(&mut self) -> Result<String, Error> {
        self.open().await?.last_insert_id().await
    }

    /// Commit the transaction.
    ///
    /// If the server refuses the COMMIT, its error is returned and the work is rolled back.
    /// After any other error, for example when the reply is lost, the client is closed and
    /// the outcome is **unknown**. The same holds if this future is dropped while it waits
    /// for the reply. Nothing is sent twice.
    pub async fn commit(mut self) -> Result<(), Error> {
        let result = self.open().await?.commit().await;
        match result {
            Ok(()) => {}
            Err(Error::Protocol(ProtocolError::ServerError { .. })) => {
                let _ = self.client.rollback_or_retire().await;
            }
            Err(_) => self.client.conn = None,
        }
        result
    }

    /// Roll the transaction back now.
    ///
    /// After an error the client is closed, so that the server rolls back.
    pub async fn rollback(self) -> Result<(), Error> {
        self.client.settle().await?;
        self.client.rollback_or_retire().await
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        self.client.auto_commit = self.auto_commit;
        self.client.owes_rollback = self.client.in_transaction;
    }
}

/// A prepared statement that borrows its session, from [`Client::statement`] or
/// [`Transaction::statement`].
///
/// After it is dropped, its server handle is closed before the next request on the client.
/// If that fails, the request returns the error, is not sent, and the client is closed. Call
/// [`close`](Self::close) to close the handle now. Parameters are bound as for [`Statement`].
#[must_use = "the server handle is closed after the statement is dropped"]
pub struct BorrowedStatement<'a> {
    client: &'a mut Client,
    statement: Statement,
}

impl BorrowedStatement<'_> {
    /// Execute the statement and return the number of affected rows.
    pub async fn execute(&mut self, params: &[Value]) -> Result<u64, Error> {
        self.statement.execute(self.client, params).await
    }

    /// Execute the statement and return all rows.
    pub async fn query(&mut self, params: &[Value]) -> Result<QueryResult, Error> {
        self.statement.query_with(self.client, params).await
    }

    /// Close the server handle now and report an error. After an error the client is closed.
    pub async fn close(mut self) -> Result<(), Error> {
        self.client.settle().await?;
        match self.take_handle() {
            Some(handle) => self.client.release_or_retire(handle).await,
            None => Ok(()),
        }
    }

    /// The server handle, once.
    fn take_handle(&mut self) -> Option<i32> {
        let open = !std::mem::replace(&mut self.statement.closed, true);
        (open && self.statement.query_handle > 0).then_some(self.statement.query_handle)
    }
}

impl Drop for BorrowedStatement<'_> {
    fn drop(&mut self) {
        let handle = self.take_handle();
        self.client.owed_handles.extend(handle);
    }
}

/// The misuse that the borrow has to refuse. Each example must fail to compile.
///
/// The client cannot be used while a transaction lives:
///
/// ```compile_fail,E0499
/// async fn misuse(client: &mut cubrid_tokio::Client) -> Result<(), cubrid_tokio::Error> {
///     let tx = client.transaction()?;
///     client.set_auto_commit(true);
///     tx.commit().await
/// }
/// ```
///
/// The client cannot be used while a statement lives:
///
/// ```compile_fail,E0499
/// async fn misuse(client: &mut cubrid_tokio::Client) -> Result<(), cubrid_tokio::Error> {
///     let statement = client.statement("SELECT 1").await?;
///     client.commit().await?;
///     statement.close().await
/// }
/// ```
///
/// A transaction cannot be committed while one of its statements lives:
///
/// ```compile_fail,E0505
/// async fn misuse(client: &mut cubrid_tokio::Client) -> Result<(), cubrid_tokio::Error> {
///     let mut tx = client.transaction()?;
///     let statement = tx.statement("SELECT 1").await?;
///     tx.commit().await?;
///     statement.close().await
/// }
/// ```
///
/// A transaction cannot be used after `commit` or `rollback`:
///
/// ```compile_fail,E0382
/// async fn misuse(client: &mut cubrid_tokio::Client) -> Result<(), cubrid_tokio::Error> {
///     let mut tx = client.transaction()?;
///     tx.commit().await?;
///     tx.execute("DELETE FROM t", &[]).await.map(|_| ())
/// }
/// ```
///
/// ```compile_fail,E0382
/// async fn misuse(client: &mut cubrid_tokio::Client) -> Result<(), cubrid_tokio::Error> {
///     let tx = client.transaction()?;
///     tx.rollback().await?;
///     tx.commit().await
/// }
/// ```
///
/// A statement cannot be used after `close`:
///
/// ```compile_fail,E0382
/// async fn misuse(client: &mut cubrid_tokio::Client) -> Result<(), cubrid_tokio::Error> {
///     let mut statement = client.statement("DELETE FROM t").await?;
///     statement.close().await?;
///     statement.execute(&[]).await.map(|_| ())
/// }
/// ```
///
/// The control group: the same calls in an order that is allowed do compile, and a spawned
/// task can make them.
///
/// ```no_run
/// async fn use_in_turn(client: &mut cubrid_tokio::Client) -> Result<(), cubrid_tokio::Error> {
///     let mut tx = client.transaction()?;
///     let statement = tx.statement("SELECT 1").await?;
///     statement.close().await?;
///     tx.execute("DELETE FROM t", &[]).await?;
///     tx.commit().await?;
///     let mut statement = client.statement("DELETE FROM t").await?;
///     statement.execute(&[]).await?;
///     statement.close().await?;
///     client.set_auto_commit(true);
///     client.commit().await
/// }
/// fn spawn(mut client: cubrid_tokio::Client) {
///     tokio::spawn(async move { use_in_turn(&mut client).await });
/// }
/// ```
#[cfg(doctest)]
struct Misuse;
