<!-- CUBRID-LAB-ICON:START -->
<p align="center">
  <a href="https://github.com/cubrid-lab/brand"><img src="https://raw.githubusercontent.com/cubrid-lab/brand/e55990a6a0b2c3b0d133985951d41e42b62a8588/dist/icons/cubrid-rs.svg" alt="CUBRID Lab Driver icon (Rust)" width="120"></a>
</p>
<!-- CUBRID-LAB-ICON:END -->

# cubrid-rs

**Native Rust database driver for CUBRID** — built by reverse-engineering the CAS wire protocol. Pure Rust, no FFI, sync + async.

<!-- BADGES:START -->
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)
[![CI](https://github.com/cubrid-lab/cubrid-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/cubrid-lab/cubrid-rs/actions/workflows/ci.yml)
[![license](https://img.shields.io/github/license/cubrid-lab/cubrid-rs)](https://github.com/cubrid-lab/cubrid-rs/blob/main/LICENSE)
[![GitHub stars](https://img.shields.io/github/stars/cubrid-lab/cubrid-rs)](https://github.com/cubrid-lab/cubrid-rs)
<!-- BADGES:END -->

## Built by Reverse Engineering

cubrid-rs was not built from an official protocol specification — **none exists**. Instead, the entire CAS (Common Application Server) binary wire protocol was decoded by cross-referencing three existing open-source implementations ([cubrid-go](https://github.com/cubrid-lab/cubrid-go), [cubrid-client](https://github.com/cubrid-lab/cubrid-client), [pycubrid](https://github.com/cubrid-lab/pycubrid)), running targeted experiments against live CUBRID servers, and reading server-side C source code when the clients disagreed.

The full reverse engineering story — methodology, discoveries, pitfalls, and protocol details — is documented in **[PROTOCOL_RESEARCH.md](docs/PROTOCOL_RESEARCH.md)**.

**Key discoveries include:**
- The `FC=41` (PrepareAndExecute) function code doesn't carry bind parameters; parameterized calls use `FC=2` + `FC=3`, where the bind values follow the fixed arguments as `(type, value)` pairs
- Stored procedure results embed actual type codes inside value data (column metadata reports NULL type)
- Two distinct write families (`write_*` raw vs `add_*` length-prefixed) that cause silent data corruption when confused
- A gap in the DataType enum (no type code 20) that's intentional, not a bug

## Why cubrid-rs?

| | cubrid-rs | CCI (C interface) |
|:---|:---|:---|
| **FFI Required** | No — pure Rust | Yes |
| **Cross-compilation** | Standard Cargo targets | Requires C toolchain |
| **Sync + Async** | Native crates for both | Manual wrappers |
| **Connection Pooling** | Native Rust pool crate | Manual management |
| **Deployment** | Rust binary + crates only | Shared library dependency |

`cubrid-rs` speaks the CUBRID CAS protocol directly over TCP with native Rust crates designed for modern sync and async services.

## Installation

The crates are **not published on crates.io**. Depend on a reviewed Git revision:

```toml
[dependencies]
cubrid-client = { git = "https://github.com/cubrid-lab/cubrid-rs", rev = "<commit>" }    # blocking
cubrid-tokio = { git = "https://github.com/cubrid-lab/cubrid-rs", rev = "<commit>" }     # async
cubrid-pool = { git = "https://github.com/cubrid-lab/cubrid-rs", rev = "<commit>" }      # pools
cubrid-protocol = { git = "https://github.com/cubrid-lab/cubrid-rs", rev = "<commit>" }  # `Value`
```

Async examples also need Tokio with its `rt-multi-thread` and `macros` features.

**Requirements**: Rust 1.85+

## Verified server support

CI runs the live suite on CUBRID 11.4. The manual release preflight also ran it on
11.2 and 11.0 ([run for 71106f4](https://github.com/cubrid-lab/cubrid-rs/actions/runs/51100746387)).
Other versions are unverified. See [release policy](docs/RELEASE_POLICY.md).

## Quick Start — Sync Client

```rust,no_run
use cubrid_client::Client;
use cubrid_protocol::value::Value;

fn main() -> Result<(), cubrid_client::Error> {
    let mut client = Client::connect("cubrid://dba:@localhost:33000/demodb")?;
    let rows = client.query("SELECT * FROM athlete WHERE nation_code = ?", &[Value::from("KOR")])?;
    for row in &rows.rows {
        println!("{:?}", row);
    }
    Ok(())
}
```

## Quick Start — Async Client (tokio)

```rust,no_run
use cubrid_tokio::Client;

#[tokio::main]
async fn main() -> Result<(), cubrid_tokio::Error> {
    let mut client = Client::connect("cubrid://dba:@localhost:33000/demodb").await?;
    let rows = client.query("SELECT 1 + 1", &[]).await?;
    for row in &rows.rows {
        println!("{:?}", row);
    }
    Ok(())
}
```

## Quick Start — Connection Pool

```rust,no_run
use cubrid_pool::{AsyncPool, PoolConfig};

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let config = PoolConfig::new("cubrid://dba:@localhost:33000/demodb").max_size(10);
    let pool = AsyncPool::new(config).await?;

    let mut client = pool.get().await?;
    let rows = client.query("SELECT 1", &[]).await?;
    println!("{:?}", rows);
    Ok(())
}
```

When the pool is at `max_size`, `get` fails at once with `PoolExhausted`. Use
`get_timeout(duration)` to wait for a returned connection instead; waiting callers
are served in arrival order.

A server or network can drop an idle session. Build the pool with
`.ping_idle_on_checkout()` to ping an idle connection before lending it and to
replace a dead one, at the cost of one round trip per checkout.

## Transactions

A `Transaction` borrows the client, so nothing else can use the connection meanwhile, and it
is rolled back unless it is committed. This is the recommended way to run a transaction:

```rust,no_run
use cubrid_client::{Client, Error};

fn transfer(client: &mut Client) -> Result<(), Error> {
    let mut tx = client.transaction()?;
    tx.execute("UPDATE account SET amount = amount - 10 WHERE id = 1", &[])?;
    // If this fails, `?` returns and the first UPDATE is rolled back.
    tx.execute("UPDATE account SET amount = amount + 10 WHERE id = 2", &[])?;
    tx.commit()
}
```

In the Tokio client, `transaction()` is the same and the other functions are async.

- Auto-commit is off inside the transaction. Afterwards the mode from before is restored.
- `transaction()` returns an error while the session may hold an open transaction.
- If the server refuses the COMMIT, the work is rolled back. If the reply is lost, or the
  Tokio future is dropped while it waits for it, the client is closed and the outcome is
  unknown. Nothing is sent twice.

What `drop` does without a `commit` differs:

| Client | `drop` |
|:---|:---|
| sync | sends the ROLLBACK and waits for the reply, at most the DSN `timeout`; with `timeout=0` it can wait forever |
| Tokio | cannot wait: the ROLLBACK is sent before the next request on that client |

**In the Tokio client the server keeps the transaction and its locks until that next
request, or until the client is closed.** Call `tx.rollback().await` when you abandon a
transaction. `in_transaction()` stays true meanwhile, and `AsyncPool` discards such a session.

If the ROLLBACK fails, the client is closed, so that the server rolls back. In the Tokio
client the request that came next returns the error and is not sent.

`set_auto_commit(false)` with `commit` and `rollback` still works. There, roll back on every
error path before you turn auto-commit on again: otherwise the next statement commits the
abandoned work too.

## Prepared statements

Prefer `client.statement(sql)`. It returns a `BorrowedStatement` with `execute(params)` and
`query(params)`. The server handle is closed when it is dropped, in the Tokio client before
the next request. If that fails, the client is closed, and in the Tokio client that request
returns the error and is not sent. `Transaction` has the same function. A borrowed statement
blocks its connection, so for several prepared statements used in turn, use `prepare`.

| Call (sync and Tokio) | Binding | Notes |
|:---|:---|:---|
| `client.query/execute(sql, &[])` | none | one PrepareAndExecute request |
| `client.query/execute(sql, params)` | server-side | prepare, execute, close |
| `client.prepare(sql)` | — | returns a `Statement`, which has to be closed |
| `stmt.query_with/execute(&mut client, params)` | server-side | reusable |
| `stmt.close(&mut client)` | — | releases the server handle; repeating it is a no-op |

A `Statement` belongs to the client that prepared it; any other client is refused
before anything is sent. `Drop` does not close the server handle of a `Statement`, and
after about 2,000 open handles `prepare` fails. If the session
is retired (timeout, cancellation, framing error) its statements return
`ConnectionClosed`; prepare again on a new client. The parameter count must match,
and empty byte strings are rejected because the server reads them as NULL.
Sync `Statement::query` is deprecated and always fails: use `query_with`.

## CALL and auto-commit

`query("CALL ...")` and `query("EVALUATE ...")` return one row with one value, which is
`NULL` for a procedure. Its column has no name and reports the type `Null`; the value has
the real type. `OUT` parameters are not supported. A JSON value, as in
`EVALUATE JSON_OBJECT('a', 1)`, is an error, because the server sends it without a type;
`SELECT JSON_OBJECT('a', 1)` returns it as text.

With auto-commit on, the server commits a statement with rows only when the last row has
been fetched. `execute` does not fetch, so for a `CALL`, or a large `SELECT`, it sends a
COMMIT itself. An error from that COMMIT is returned by `execute`: the statement ran, and
whether it was committed is unknown unless the server refused it. If `query` cannot decode
the value of a `CALL`, the server has already committed the work, so do not repeat the call.

When a row of a `SELECT` cannot be decoded, the remaining rows are not fetched. With
auto-commit on, the client then sends the COMMIT too, so that no table stays locked, and
returns the decoding error. If that COMMIT fails, `in_transaction()` returns `true` or the
client is closed. The COMMIT is also sent when the server refuses to return the rows of a
statement that ran, so check what a `CALL` changed before you repeat it after an error.

## DSN Format

```text
cubrid://[user[:password]]@host[:port]/database
```

| Parameter | Default | Description |
|:---|:---|:---|
| `host` | `localhost` | CUBRID broker host |
| `port` | `33000` | CUBRID broker port |
| `database` | *(required)* | Target database name |
| `user` | `""` | Database user |
| `password` | `""` | Database password |

Query options (`?key=value&...`):

| Option | Default | Description |
|:---|:---|:---|
| `autocommit` | `true` | Auto-commit mode |
| `timeout` | `30` | Seconds; `0` is unbounded |

Unknown options are errors. Booleans accept `true`, `1`, `yes`, `false`, `0` and `no`.
Percent-encode `?`, `/`, `@` and `:` in credentials. `Debug` output redacts the password.

`timeout` is a total deadline for connect plus handshake (for all addresses of the
host name together: one that never answers uses it up), and separately for each
request/response exchange (execute, each fetch, commit, rollback, cleanup), so a
query that fetches several batches may take longer overall. It expires as
`Error::Io` with kind `TimedOut`, which is distinct from a server error. The
session is then retired (`is_closed()` is true, so pools discard it) and nothing
is replayed: after a timed-out write or commit the outcome is unknown. Raise it
for statements that legitimately run long. In the sync client, DNS resolution is
not covered. If the host name has several addresses, they are tried in turn within
the same deadline, and the error of the last attempt is returned.

## TLS

For brokers configured with `SSL=ON`. Enable the `tls` cargo feature (of
`cubrid-client`, `cubrid-tokio` or `cubrid-pool`) and add `ssl=true` to the DSN:

```text
cubrid://dba:@db.example.com:33000/demodb?ssl=true&ssl_ca=/etc/cubrid/ca.pem
```

| Option | Description |
|:---|:---|
| `ssl` | `true` requires TLS; any value other than `true`/`false`/`1`/`0` is an error |
| `ssl_ca` | PEM file with the CA certificates to trust; without it, the public Web PKI roots |

The certificate chain and host name are always verified, there is no option to
skip it, and there is no fallback to plain TCP: credentials are sent only inside
TLS. A broker with `SSL=ON` rejects plain clients (server error `-1103`).

The certificate shipped with CUBRID is self-signed and has no subject
alternative name, so it cannot be verified. Install your own as
`$CUBRID/conf/cas_ssl_cert.crt` and `.key` (with a SAN matching the DSN host),
set `SSL=ON` for the broker and restart it.

Verified on CUBRID 11.4 with a broker that reuses the client socket (Linux).
Brokers that redirect to another port, and other server versions, are untested.
The feature adds `rustls` with the `ring` provider (building it needs a C
compiler) and `webpki-roots`; it links no CUBRID library.

## Crate Overview

| Crate | Status | Description |
|:---|:---|:---|
| [`cubrid-protocol`](crates/cubrid-protocol) | Implemented; pre-1.0 | CAS wire protocol codec — zero I/O dependencies |
| [`cubrid-client`](crates/cubrid-client) | Implemented; pre-1.0 | Synchronous client with full query/transaction support |
| [`cubrid-tokio`](crates/cubrid-tokio) | Implemented; pre-1.0 | Async client built on tokio |
| [`cubrid-pool`](crates/cubrid-pool) | Implemented; pre-1.0 | Sync and async connection pools with configurable limits |

## Type Mapping

Result cells and parameters are `cubrid_protocol::value::Value`. The table shows
how **results** are decoded. Parameters are bound by variant, not by the original
column type: `Bool` as `SMALLINT`, `String` (including `NUMERIC` text) as `STRING`,
`Bytes` as `VARBIT`, a `MULTISET` as `SEQUENCE`, which the server converts, and the
other variants as the type of the same name.

| CUBRID | `Value` variant | Notes |
|:---|:---|:---|
| `NULL` | `Null` | |
| — | `Bool` | never returned |
| `SMALLINT` | `Short(i16)` | |
| `INTEGER` | `Int(i32)` | |
| `BIGINT` | `Long(i64)` | |
| `FLOAT` | `Float(f32)` | |
| `DOUBLE`, `MONETARY` | `Double(f64)` | |
| `CHAR`, `VARCHAR`, `NCHAR`, `VARNCHAR`, `ENUM` | `String` | |
| `NUMERIC` | `String` | decimal text, so no precision is lost |
| `DATE` | `Date { year, month, day }` | |
| `TIME` | `Time { hour, minute, second }` | |
| `DATETIME` | `Datetime { ms, .. }` | |
| `TIMESTAMP` | `Timestamp { .. }` | |
| `TIMESTAMPTZ`, `TIMESTAMPLTZ` | `TimestampTz { zone, .. }` | wall-clock time in `zone` |
| `DATETIMETZ`, `DATETIMELTZ` | `DatetimeTz { zone, .. }` | bound as text |
| `BIT`, `VARBIT` | `Bytes` | |
| `BLOB`, `CLOB` | `Lob { kind, size, locator }` | a reference; read the content in SQL with `BLOB_TO_BIT` or `CLOB_TO_CHAR` |
| `SET`, `MULTISET`, `SEQUENCE` | `Collection { kind, element_type, elements }` | when binding, the client compares the CAS types of the non-`NULL` elements, not their Rust variants: `Bool` with `Short` is fine (both `SMALLINT`), `Short` with `Int` is a parameter error before anything is sent. That check is separate from a stored collection: the server returns `NULL` for one with mixed element types, and a collection inside a collection, which a plain `SEQUENCE` column can store, is an error for the whole query |
| `OBJECT` | `Oid { page, slot, volume }` | |
| none, as in `SELECT ?` or `SELECT id + ?` | the type of the value | the column reports `Null` |

## Architecture

```mermaid
flowchart TD
    A[cubrid-rs/\n4 crates, 1 workspace]
    A --> B[crates/]
    B --> C[cubrid-protocol/\nPure protocol codec (no I/O)]
    C --> C1[constants.rs\nCAS function codes, type codes, flags]
    C --> C2[handshake.rs\nBroker handshake + OpenDatabase]
    C --> C3[codec.rs\nPacketWriter / PacketReader]
    C --> C4[request.rs\nRequest frame builders]
    C --> C5[response.rs\nResponse parsers]
    C --> C6[value.rs\nValue enum + type conversions]
    B --> D[cubrid-client/\nSync TCP client]
    B --> E[cubrid-tokio/\nAsync tokio client]
    B --> F[cubrid-pool/\nSync and async connection pools]
    A --> G[docs/]
    G --> G1[PROTOCOL_RESEARCH.md\nReverse engineering narrative]
    G --> G2[PRD.md\nProduct requirements]
    G --> G3[TDD.md\nTechnical design decisions]
    G --> G4[ARCHITECTURE.md\nWorkspace + dependency graph]
    G --> G5[ROADMAP.md\nStatus and next steps]
```

```mermaid
flowchart LR
    cubrid_pool[cubrid-pool] --> cubrid_client[cubrid-client]
    cubrid_pool --> cubrid_tokio[cubrid-tokio]
    cubrid_tokio --> cubrid_client
    cubrid_client --> cubrid_protocol[cubrid-protocol]
    cubrid_tokio --> cubrid_protocol
```

## Protocol Notes

The CAS connection flow, decoded by reverse engineering:

1. **Broker handshake** — Send `CUBRK` + client metadata (10 bytes), receive CAS port redirect (4 bytes)
2. **Open database** — Send 628-byte fixed credential payload, receive session + protocol version
3. **Framed RPC** — All operations use `[DATA_LENGTH][CAS_INFO][FC + args]` frames
4. **Function codes** — 11 core FCs implemented: PREPARE, EXECUTE, FETCH, END_TRAN, etc.

See [PROTOCOL_RESEARCH.md](docs/PROTOCOL_RESEARCH.md) for the complete story.

```mermaid
flowchart LR
    A[Handshake] --> B[OpenDatabase]
    B --> C[Execute]
    C --> D[CloseDatabase]
```

## Documentation

| Document | Description |
|:---|:---|
| [Protocol Research](docs/PROTOCOL_RESEARCH.md) | **★** Full reverse engineering narrative — methodology, discoveries, pitfalls |
| [PRD](docs/PRD.md) | Product requirements and phased plan |
| [TDD](docs/TDD.md) | Technical design decisions |
| [Architecture](docs/ARCHITECTURE.md) | Workspace and dependency graph |
| [Roadmap](docs/ROADMAP.md) | What is done, unverified and next |

## FAQ

### How do I connect?

Use the DSN format: `cubrid://[user[:password]]@host[:port]/database`.

### What Rust version is required?

Rust 1.85 or later. CI builds and tests 1.85 and stable.

### Does cubrid-rs require unsafe code?

No. All crates enforce `#![deny(unsafe_code)]`.

### Is async supported?

Yes. `cubrid-tokio` provides a fully async client built on tokio. `cubrid-pool` provides synchronous and asynchronous connection pools. Pool and cancellation correctness remain under verification.

### Does this use C libraries or FFI?

No. The project is pure Rust. The CAS protocol was reverse-engineered and implemented from scratch.

### How was the protocol decoded?

By cross-referencing three existing open-source client implementations (Go, TypeScript, Python) and testing against live CUBRID servers. See [PROTOCOL_RESEARCH.md](docs/PROTOCOL_RESEARCH.md).

## Development setup

Use the [development setup guide](docs/DEVELOPMENT_SETUP.md) for the actual language-specific toolchain, clean dependency install, offline tests, **real CUBRID integration readiness** and known setup blockers. The [ADR index](docs/adr/README.md) records proposed release, architecture, TDD and setup decisions. Documentation alone is not a claim that those tests have run or that an unverified runtime/database version is supported.

## Ecosystem

| Package | Description |
|:---|:---|
| [cubrid-rs](https://github.com/cubrid-lab/cubrid-rs) | Native Rust CUBRID workspace |
| [diesel-cubrid](https://github.com/cubrid-lab/diesel-cubrid) | Pre-release Diesel backend built on cubrid-rs |

## Disclaimer

This project is part of [CUBRID Lab](https://github.com/cubrid-lab), an independent open-source initiative for CUBRID developer tooling, and is not affiliated with, sponsored by, or endorsed by CUBRID Corporation or the official CUBRID project.

## License
## Roadmap

See [`docs/ROADMAP.md`](docs/ROADMAP.md) for detailed release plans and protocol implementation progress.



MIT
