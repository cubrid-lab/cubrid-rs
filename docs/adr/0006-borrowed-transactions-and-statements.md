# ADR 0006: Transactions and statements borrow the connection

- **Status:** Accepted (2026-12-29)
- **Date:** 2026-12-28
- **Decision scope:** New transaction and statement types of `cubrid-client` and `cubrid-tokio`. The existing functions stay.
- **Prerequisites:** [ADR 0003](0003-native-architecture-boundaries.md) (a connection owns its session, transaction and handles), [ADR 0001](0001-release-governance.md) (versioning)

## Context

A transaction is a mode of the client today: `set_auto_commit(false)`, statements, then `commit` or `rollback`. A `Statement` holds a server handle, but not the connection, so its `drop` cannot close it. Both leave cleanup to the caller, who can miss it on an early return with `?`.

Observed with the sync client of commit `0e490ac` on CUBRID 11.4.7, 11.2.9, 11.0.17 and 10.2.19:

| Case | Result |
| --- | --- |
| auto-commit off, `INSERT`, an error path that turns auto-commit on again without a rollback, then any statement | the abandoned `INSERT` is committed |
| `prepare` in a loop, each `Statement` dropped without `close` | after 1,999 statements `prepare` fails with error -1026 |
| a prepared statement executed again after a commit and after a rollback | works, the handle stays valid |

The pools already protect the next borrower: they roll back or discard a session with an open transaction. They cannot protect a program from its own later statements on the same connection.

## Decision

Add two types to each client. Both hold `&mut Client` for as long as they live, so the compiler refuses any other use of the connection meanwhile.

```rust
// cubrid-client. In cubrid-tokio every method except `transaction` is async.
impl Client {
    pub fn transaction(&mut self) -> Result<Transaction<'_>, Error>;
    pub fn statement(&mut self, sql: &str) -> Result<BorrowedStatement<'_>, Error>;
}

impl Transaction<'_> {
    pub fn execute(&mut self, sql: &str, params: &[Value]) -> Result<u64, Error>;
    pub fn query(&mut self, sql: &str, params: &[Value]) -> Result<QueryResult, Error>;
    pub fn statement(&mut self, sql: &str) -> Result<BorrowedStatement<'_>, Error>;
    pub fn last_insert_id(&mut self) -> Result<String, Error>;
    pub fn commit(self) -> Result<(), Error>;
    pub fn rollback(self) -> Result<(), Error>;
}

impl BorrowedStatement<'_> {
    pub fn execute(&mut self, params: &[Value]) -> Result<u64, Error>;
    pub fn query(&mut self, params: &[Value]) -> Result<QueryResult, Error>;
    pub fn close(self) -> Result<(), Error>;
}
```

### Transaction

- `transaction()` sends nothing, because CUBRID starts a transaction with the first statement. It turns auto-commit off. It returns an error when the session may already hold an open transaction, so that it never adopts earlier work. A rollback that is still owed (see below) is not an error: it is sent before the first statement.
- `commit` and `rollback` take the transaction by value, so it cannot be used afterwards. The auto-commit mode from before is restored in every case.
- A transaction that is dropped without `commit` is rolled back.
- If the server refuses a COMMIT, its error is returned and the work is rolled back. If the reply to a COMMIT is lost, the session is retired and the outcome is **unknown**, as today. Nothing is sent twice.
- `Transaction` does not dereference to `Client`. Otherwise `set_auto_commit`, `commit` or `close` could be called behind its back.

### Drop in the sync client

`drop` sends the ROLLBACK or the close request and waits for the reply, bounded by the DSN `timeout` like any other request. With `timeout=0` there is no bound, so `drop` can wait forever for a server that does not answer. It ignores an error, but any failed ROLLBACK or close request, also one that the server refuses, retires the session. The server then rolls back and frees the handles when the connection closes.

### Drop in the Tokio client

`drop` cannot await, so it only records in the `Client` what is owed: a rollback, or the number of a handle to close.

- The next request on that client sends the owed ROLLBACK first. If that fails, the request returns the error and is **not** sent. Without this step a later statement would commit the abandoned work, as in the table above.
- Owed handles are closed next. If a close request fails, also because the server refuses it, the session is retired as in the sync client, and the caller's request returns the error and is not sent. Every new handle needs a request, and that request settles the earlier ones first, so the list stays short.
- `in_transaction()` stays true while a rollback is owed. `AsyncPool` therefore keeps its present rule and discards such a session.
- Until the next request, or until the client is dropped, the server keeps the transaction and its locks. The documentation must say so and recommend an explicit `rollback().await`.
- A `commit` or `rollback` future that is dropped half-way retires the session, like any other request.

### Existing functions

`set_auto_commit`, `commit`, `rollback`, `prepare` and `Statement` keep their signatures and behavior and are not deprecated. They are still needed for two prepared statements used in turn, which a borrowed statement does not allow. Their documentation gains a pointer to the new types.

## Alternatives considered

- **Closure, `client.transaction(|tx| ...)`:** the Tokio form needs an async closure that borrows its argument. Rust 1.85, the declared MSRV, has no way to require that its future is `Send`, so it would be hard to use from a spawned task. A closure form can be added later on top of `Transaction`.
- **Owned types that share the connection (`Arc<Mutex<Client>>`):** allow several live statements, but add locking to every call and make it possible again to run a statement of another task inside the transaction.
- **Close the session when an unfinished Tokio transaction is dropped:** simpler and always safe, but every early return would cost a new connection. It remains the fallback when the owed ROLLBACK fails.
- **Send the ROLLBACK from a spawned task:** needs a running Tokio runtime inside `drop` and a connection that two tasks own.
- **Change `Statement` itself to borrow the client:** breaks every present user of `prepare`.
- **Only document the present functions:** leaves the first case of the table to each program.

## Consequences and trade-offs

- The change is additive: a MINOR release per [the release policy](../RELEASE_POLICY.md), with no migration.
- There are two ways to run a transaction and a prepared statement. The README has to recommend one.
- A borrowed statement blocks its connection. Two at once need two connections or the present `Statement`.
- `std::mem::forget` skips the cleanup. The session then stays in the state that the pools already handle: `in_transaction()` is true, and a leaked handle lives until the session ends.
- Every request path of the Tokio client has to settle what is owed first. One missed path would bring back the first case of the table, so this belongs in one function.
- Savepoints and streaming cursors are out of scope. Both can use the same borrowing later.

## Verification / acceptance criteria

- [x] Maintainer accepts this ADR in a reviewed pull request before implementation starts. — *yeongseon, 2026-12-29, [#122](https://github.com/cubrid-lab/cubrid-rs/pull/122)*
- [x] Compile-fail tests: the client cannot be used while a transaction or a borrowed statement lives, and neither can be used after `commit`, `rollback` or `close`.
- [x] `Send` and `Sync` of the new types are pinned in `cubrid-pool/tests/auto_traits.rs`.
- [x] Offline, both clients: drop after an error, a refused COMMIT, a lost COMMIT reply, a failed owed ROLLBACK, and a dropped `commit` future. The request list shows that nothing is replayed.
- [x] Offline, Tokio: every public request function settles the owed ROLLBACK first.
- [ ] Live on 11.4, 11.2, 11.0 and 10.2: a second session sees committed rows and no abandoned rows, and 3,000 dropped statements do not use up the session.
- [x] Both pools: a lease returned with a dropped transaction gives a clean session or none.
- [x] README, `docs/RUST_NATIVE_DRIVER_DESIGN.md` and `docs/ROADMAP.md` describe the new types.

## References

- [Issue #98](https://github.com/cubrid-lab/cubrid-rs/issues/98), [driver design](../RUST_NATIVE_DRIVER_DESIGN.md)
- Sync client: [`crates/cubrid-client/src/lib.rs`](../../crates/cubrid-client/src/lib.rs). Tokio client: [`crates/cubrid-tokio/src/lib.rs`](../../crates/cubrid-tokio/src/lib.rs)
- Lease cleanup: [`crates/cubrid-pool/src/lib.rs`](../../crates/cubrid-pool/src/lib.rs)

The types are implemented ([#98](https://github.com/cubrid-lab/cubrid-rs/issues/98)). The tests are in `tests/borrowed.rs` of the three crates and, for the compile-fail cases, in the rustdoc of `src/borrowed.rs` of both clients. The live box stays open, and #98 with it, until the live tests have passed on all four versions. The CI of a pull request runs them on 11.4 only, `release-preflight.yml` also on 11.2 and 11.0.
