# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/).

## [Unreleased]

### Changed
- `Dsn::parse` rejects unknown options and unrecognised boolean values instead of
  ignoring them or treating them as `false` (#107).

### Security
- `Dsn` and `PoolConfig` debug output and DSN parse errors no longer contain the
  password (#106).

### Added
- `Client::transaction` returns a `Transaction` that is rolled back unless it is committed,
  and `Client::statement` a `BorrowedStatement` that closes its server handle when it is
  dropped. In the Tokio client `drop` cannot wait, so both are sent before the next request,
  and the server keeps the transaction and its locks until then. If either fails,
  the client is closed. The existing functions keep their behavior (#98).
- `ping_idle_on_checkout` on both pools pings an idle connection before lending it
  and replaces a dead one (#97).
- `SyncPool::get_timeout` and `AsyncPool::get_timeout` wait for a lease, in arrival
  order, up to a deadline; `get` still fails at once (#96).
- Opt-in TLS (`tls` cargo feature; DSN `ssl=true`, `ssl_ca=...`) for brokers with
  `SSL=ON`, verified on CUBRID 11.4. `Dsn` gains the `ssl` and `ssl_ca` fields (#75).

### Fixed
- The sync client tried only the first address of a host name. If `localhost` resolved to
  `::1` first and the broker listened on `127.0.0.1` only, the connection was refused. It now
  tries each address in turn within the DSN `timeout`, as the Tokio client does (#126).
- `query` of a `CALL` or `EVALUATE` statement returned no row. It now returns the one row
  with the value.
- With auto-commit on, `execute` of a `CALL` left its work uncommitted until a later
  request, and lost it if the connection closed first. The clients now send a COMMIT when
  the server reports an open transaction. A failed COMMIT is returned as the error of
  `execute`.
- After a row that cannot be decoded, the server kept the transaction and its table locks
  open until the next request on the session, although auto-commit was on. The clients now
  send a COMMIT too and still return the decoding error. If that COMMIT fails,
  `in_transaction()` returns `true` or the client is closed.
- `SET`, `MULTISET` and `SEQUENCE` columns were decoded as their element type, so a
  `SET(INT)` came back as one meaningless `INT` and could shift or break the rest of the
  row. They are now `Value::Collection` (#99). A collection inside a collection, which a
  plain `SEQUENCE` column can store, is an error for the whole query.
- A bound value in a select list, alone or in an expression (`SELECT ?`, `id + ?`,
  `SUM(id * ?)`, `COALESCE(id, ?)`), came back as undecoded bytes. It now has the type that
  the server gives it (#99).
- A reply that could not be decoded left its query handle open on the server, which ended
  the session after about a thousand of them. The clients now close the handle.
- A value whose length does not fit its type is an error (#99).

### Added
- `BLOB` and `CLOB` values decode into `Value::Lob`, a reference, and `OBJECT` values into
  `Value::Oid`; collections, LOB references and OIDs can be bound (#99). They were
  `Value::Bytes`. Exhaustive matches on `Value` need the new variants.
- `TIMESTAMPTZ`, `TIMESTAMPLTZ`, `DATETIMETZ` and `DATETIMELTZ` values decode into
  `Value::TimestampTz` / `Value::DatetimeTz` (#104). Exhaustive matches on `Value`
  or `DataType` need the new variants.
- `ColumnMetaData::is_nullable` reported the opposite of the schema (#105).
- `query("GET TRANSACTION ISOLATION LEVEL")` returns the level instead of an empty
  result; other `GET` statements return an error. `StatementType` gains three
  variants (#108).
- `SyncPool::get` no longer lends a connection that finished connecting after the
  pool was closed.
- Hostile element counts in CAS replies are rejected instead of aborting the
  process on allocation; negative FETCH and row counts no longer loop or overflow (#76).
- Oversized or truncated CAS response frames are rejected and close the client (#59).
- `AsyncPool` no longer loses capacity when a `get` is cancelled or a lease is closed (#60).
- Pools reset or discard sessions with open transactions before reuse (#61).
- A cancelled Tokio request retires its session (#62).
- A prepared statement is refused on any client but its own (#63).
- Non-ASCII DSN credentials are decoded as UTF-8 (#82).

### Deprecated
- Sync `Statement::query`, which always fails; use `Statement::query_with`.

### Changed
- Query parameters are bound server-side instead of being interpolated into SQL (#73).
- The minimum supported Rust version is 1.85 (#33).
- The DSN `timeout` (default 30s, `0` = unbounded) is now a total deadline: one
  for connect plus handshake, and one for each request/response exchange. The
  Tokio client previously bounded only the TCP connect, so statements longer than
  `timeout` now fail with an I/O `TimedOut` error; raise `timeout` for them. The
  sync client previously restarted the limit on every socket read.
- A timed-out or failed write retires the session; nothing is replayed (#74).

## [0.1.0] - 2026-03-16

Source tag only (not on crates.io). This entry was corrected after release; see
[docs/RELEASE_PROVENANCE.md](docs/RELEASE_PROVENANCE.md).

### Added
- Initial project scaffolding
- Pure Rust async CUBRID database driver
- Connection management and query execution
- Type mapping for CUBRID data types
- Comprehensive test suite
