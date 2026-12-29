//! A transaction and a prepared statement that borrow the [`Client`] for as long as they
//! live, so the compiler refuses any other use of the session meanwhile, and `drop` can
//! clean up (docs/adr/0006-borrowed-transactions-and-statements.md).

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
    /// [`Error::ConnectionClosed`] on a closed client, and an error while
    /// [`in_transaction`](Client::in_transaction) is true: earlier work would become part
    /// of the new transaction. Commit or roll it back first.
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use cubrid_client::{Client, Error};
    /// fn transfer(client: &mut Client) -> Result<(), Error> {
    ///     let mut tx = client.transaction()?;
    ///     tx.execute("UPDATE account SET amount = amount - 10 WHERE id = 1", &[])?;
    ///     // If this fails, `?` returns and the first UPDATE is rolled back.
    ///     tx.execute("UPDATE account SET amount = amount + 10 WHERE id = 2", &[])?;
    ///     tx.commit()
    /// }
    /// ```
    pub fn transaction(&mut self) -> Result<Transaction<'_>, Error> {
        self.conn_mut()?;
        if self.in_transaction {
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

    /// Prepare a statement whose server handle is closed when it is dropped.
    ///
    /// It borrows the client, so only one can live at a time. For several prepared
    /// statements used in turn, see [`Client::prepare`].
    ///
    /// # Example
    ///
    /// ```rust,no_run
    /// # use cubrid_client::Client;
    /// # use cubrid_protocol::value::Value;
    /// # let mut client = Client::connect("cubrid://dba:@localhost:33000/demodb")?;
    /// let mut insert = client.statement("INSERT INTO t (name) VALUES (?)")?;
    /// for name in ["a", "b"] {
    ///     insert.execute(&[Value::from(name)])?;
    /// }
    /// # Ok::<(), cubrid_client::Error>(())
    /// ```
    pub fn statement(&mut self, sql: &str) -> Result<BorrowedStatement<'_>, Error> {
        let statement = self.prepare(sql)?;
        Ok(BorrowedStatement {
            client: self,
            statement,
        })
    }

    /// Roll back, or drop the connection so that the server rolls back.
    ///
    /// Without the second step a session whose ROLLBACK was refused would stay usable, and
    /// a later statement could commit the abandoned work.
    fn rollback_or_retire(&mut self) -> Result<(), Error> {
        let result = self.rollback();
        if result.is_err() {
            self.conn = None;
        }
        result
    }
}

/// An open transaction, from [`Client::transaction`].
///
/// Dropping it without [`commit`](Self::commit) rolls it back, also on an early return with
/// `?` and on a panic. `drop` sends the ROLLBACK and waits for the reply, bounded by the DSN
/// `timeout` like any other request; with `timeout=0` it can wait forever. It ignores an
/// error, but then closes the connection, so that the server rolls back. Call
/// [`rollback`](Self::rollback) to see the error. If no statement was sent, `drop` sends
/// nothing.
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
    /// already holds locks for a transaction that `drop` has to end.
    fn open(&mut self) -> &mut Client {
        self.client.in_transaction = true;
        self.client
    }

    /// Like [`Client::execute`], in this transaction.
    pub fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, Error> {
        self.open().execute(sql, params)
    }

    /// Like [`Client::query`], in this transaction.
    pub fn query(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult, Error> {
        self.open().query(sql, params)
    }

    /// Like [`Client::statement`], in this transaction. The statement has to be dropped or
    /// closed before the transaction can be used again.
    pub fn statement(&mut self, sql: &str) -> Result<BorrowedStatement<'_>, Error> {
        self.open().statement(sql)
    }

    /// Like [`Client::last_insert_id`], in this transaction.
    pub fn last_insert_id(&mut self) -> Result<String, Error> {
        self.open().last_insert_id()
    }

    /// Commit the transaction.
    ///
    /// If the server refuses the COMMIT, its error is returned and the work is rolled back.
    /// After any other error, for example when the reply is lost, the client is closed and
    /// the outcome is **unknown**. Nothing is sent twice.
    pub fn commit(mut self) -> Result<(), Error> {
        // `drop` does the rest: it rolls back while the client is marked as in a transaction.
        let result = self.open().commit();
        if !matches!(
            result,
            Ok(()) | Err(Error::Protocol(ProtocolError::ServerError { .. }))
        ) {
            self.client.conn = None;
        }
        result
    }

    /// Roll the transaction back.
    ///
    /// After an error the client is closed, so that the server rolls back.
    pub fn rollback(self) -> Result<(), Error> {
        self.client.rollback_or_retire()
    }
}

impl Drop for Transaction<'_> {
    fn drop(&mut self) {
        self.client.auto_commit = self.auto_commit;
        if self.client.in_transaction {
            let _ = self.client.rollback_or_retire();
        }
    }
}

/// A prepared statement that borrows its session, from [`Client::statement`] or
/// [`Transaction::statement`].
///
/// Dropping it closes the server handle. `drop` waits for the reply, bounded by the DSN
/// `timeout` like any other request; with `timeout=0` it can wait forever. It ignores an
/// error, but then closes the connection, and the server rolls back an open transaction.
/// Parameters are bound as for [`Statement`].
#[must_use = "the server handle is closed when the statement is dropped"]
pub struct BorrowedStatement<'a> {
    client: &'a mut Client,
    statement: Statement,
}

impl BorrowedStatement<'_> {
    /// Execute the statement and return the number of affected rows.
    pub fn execute(&mut self, params: &[Value]) -> Result<u64, Error> {
        self.statement.execute(self.client, params)
    }

    /// Execute the statement and return all rows.
    pub fn query(&mut self, params: &[Value]) -> Result<QueryResult, Error> {
        self.statement.query_with(self.client, params)
    }

    /// Close the server handle and report an error, which `drop` would ignore.
    ///
    /// After an error the client is closed.
    pub fn close(mut self) -> Result<(), Error> {
        self.release()
    }

    fn release(&mut self) -> Result<(), Error> {
        if std::mem::replace(&mut self.statement.closed, true) || self.statement.query_handle <= 0 {
            return Ok(());
        }
        let result = self.client.release_handle(self.statement.query_handle);
        if result.is_err() {
            // The handle may still be open, and nobody can close it later. Ending the
            // session frees it.
            self.client.conn = None;
        }
        result
    }
}

impl Drop for BorrowedStatement<'_> {
    fn drop(&mut self) {
        let _ = self.release();
    }
}

/// The misuse that the borrow has to refuse. Each example must fail to compile.
///
/// The client cannot be used while a transaction lives:
///
/// ```compile_fail,E0499
/// fn misuse(client: &mut cubrid_client::Client) -> Result<(), cubrid_client::Error> {
///     let tx = client.transaction()?;
///     client.set_auto_commit(true);
///     tx.commit()
/// }
/// ```
///
/// The client cannot be used while a statement lives:
///
/// ```compile_fail,E0499
/// fn misuse(client: &mut cubrid_client::Client) -> Result<(), cubrid_client::Error> {
///     let statement = client.statement("SELECT 1")?;
///     client.commit()?;
///     statement.close()
/// }
/// ```
///
/// A transaction cannot be committed while one of its statements lives:
///
/// ```compile_fail,E0505
/// fn misuse(client: &mut cubrid_client::Client) -> Result<(), cubrid_client::Error> {
///     let mut tx = client.transaction()?;
///     let statement = tx.statement("SELECT 1")?;
///     tx.commit()?;
///     statement.close()
/// }
/// ```
///
/// A transaction cannot be used after `commit` or `rollback`:
///
/// ```compile_fail,E0382
/// fn misuse(client: &mut cubrid_client::Client) -> Result<(), cubrid_client::Error> {
///     let mut tx = client.transaction()?;
///     tx.commit()?;
///     tx.execute("DELETE FROM t", &[]).map(|_| ())
/// }
/// ```
///
/// ```compile_fail,E0382
/// fn misuse(client: &mut cubrid_client::Client) -> Result<(), cubrid_client::Error> {
///     let tx = client.transaction()?;
///     tx.rollback()?;
///     tx.commit()
/// }
/// ```
///
/// A statement cannot be used after `close`:
///
/// ```compile_fail,E0382
/// fn misuse(client: &mut cubrid_client::Client) -> Result<(), cubrid_client::Error> {
///     let mut statement = client.statement("DELETE FROM t")?;
///     statement.close()?;
///     statement.execute(&[]).map(|_| ())
/// }
/// ```
///
/// The control group: the same calls in an order that is allowed do compile.
///
/// ```no_run
/// fn use_in_turn(client: &mut cubrid_client::Client) -> Result<(), cubrid_client::Error> {
///     let mut tx = client.transaction()?;
///     let statement = tx.statement("SELECT 1")?;
///     statement.close()?;
///     tx.execute("DELETE FROM t", &[])?;
///     tx.commit()?;
///     let mut statement = client.statement("DELETE FROM t")?;
///     statement.execute(&[])?;
///     statement.close()?;
///     client.set_auto_commit(true);
///     client.commit()
/// }
/// ```
#[cfg(doctest)]
struct Misuse;
