<!-- CUBRID-LAB-ICON:START -->
<p align="center">
  <a href="https://github.com/cubrid-lab/brand"><img src="https://raw.githubusercontent.com/cubrid-lab/brand/e55990a6a0b2c3b0d133985951d41e42b62a8588/dist/icons/cubrid-rs.svg" alt="CUBRID Lab Driver icon (Rust)" width="120"></a>
</p>
<!-- CUBRID-LAB-ICON:END -->

# cubrid-rs

**Native Rust database driver for CUBRID** — built by reverse-engineering the CAS wire protocol. Pure Rust, no FFI, sync + async.

<!-- BADGES:START -->
[![crates.io](https://img.shields.io/crates/v/cubrid-client.svg)](https://crates.io/crates/cubrid-client)
[![Rust 1.85+](https://img.shields.io/badge/rust-1.85%2B-orange.svg)](https://www.rust-lang.org)
[![CI](https://github.com/cubrid-lab/cubrid-rs/actions/workflows/ci.yml/badge.svg)](https://github.com/cubrid-lab/cubrid-rs/actions/workflows/ci.yml)
[![Coverage](https://img.shields.io/badge/coverage-95.11%25-brightgreen.svg)](https://github.com/cubrid-lab/cubrid-rs)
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
| **Test Coverage** | 95.11% (366 tests) | Varies |

`cubrid-rs` speaks the CUBRID CAS protocol directly over TCP with native Rust crates designed for modern sync and async services.

## Installation

The following Cargo commands require the corresponding crates to be available in the registry. For a source checkout, see the [development setup guide](docs/DEVELOPMENT_SETUP.md). Parameterized examples also require `cubrid-protocol` as a direct dependency; async examples require Tokio with its runtime and macros features.

```bash
# Sync client
cargo add cubrid-client

# Async client (tokio)
cargo add cubrid-tokio

# Connection pool
cargo add cubrid-pool
```

**Requirements**: Rust 1.85+

Registry availability and package compatibility are separate from a workspace build; see [#37](https://github.com/cubrid-lab/cubrid-rs/issues/37).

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

## Prepared statements

| Call (sync and Tokio) | Binding | Notes |
|:---|:---|:---|
| `client.query/execute(sql, &[])` | none | one PrepareAndExecute request |
| `client.query/execute(sql, params)` | server-side | prepare, execute, close |
| `client.prepare(sql)` | — | returns a `Statement` |
| `stmt.query_with/execute(&mut client, params)` | server-side | reusable |
| `stmt.close(&mut client)` | — | releases the server handle; repeating it is a no-op |

A `Statement` belongs to the client that prepared it; any other client is refused
before anything is sent. `Drop` does not close the server handle. If the session
is retired (timeout, cancellation, framing error) its statements return
`ConnectionClosed`; prepare again on a new client. The parameter count must match,
and empty byte strings are rejected because the server reads them as NULL.
Sync `Statement::query` is deprecated and always fails: use `query_with`.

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

`timeout` is a total deadline for connect plus handshake, and separately for each
request/response exchange (execute, each fetch, commit, rollback, cleanup), so a
query that fetches several batches may take longer overall. It expires as
`Error::Io` with kind `TimedOut`, which is distinct from a server error. The
session is then retired (`is_closed()` is true, so pools discard it) and nothing
is replayed: after a timed-out write or commit the outcome is unknown. Raise it
for statements that legitimately run long. In the sync client, DNS resolution is
not covered.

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
| [`cubrid-protocol`](https://crates.io/crates/cubrid-protocol) | Implemented; pre-1.0 | CAS wire protocol codec — zero I/O dependencies |
| [`cubrid-client`](https://crates.io/crates/cubrid-client) | Implemented; pre-1.0 | Synchronous client with full query/transaction support |
| [`cubrid-tokio`](https://crates.io/crates/cubrid-tokio) | Implemented; pre-1.0 | Async client built on tokio |
| [`cubrid-pool`](https://crates.io/crates/cubrid-pool) | Implemented; pre-1.0 | Sync and async connection pools with configurable limits |

## Type Mapping

| CUBRID | Rust | Notes |
|:---|:---|:---|
| `SMALLINT` | `i16` | |
| `INTEGER` | `i32` | |
| `BIGINT` | `i64` | |
| `FLOAT` | `f32` | |
| `DOUBLE`, `MONETARY` | `f64` | |
| `CHAR`, `VARCHAR`, `STRING` | `String` | |
| `NCHAR`, `VARNCHAR` | `String` | |
| `BIT`, `VARBIT` | `Vec<u8>` | |
| `NUMERIC` | `String` | Preserves arbitrary precision |
| `DATE` | `String` | `"YYYY-MM-DD"` |
| `TIME` | `String` | `"HH:MM:SS"` |
| `DATETIME` | `String` | `"YYYY-MM-DD HH:MM:SS.fff"` |
| `TIMESTAMP` | `String` | `"YYYY-MM-DD HH:MM:SS"` |
| `BLOB` | `Vec<u8>` | |
| `CLOB` | `String` | |
| `SET`, `MULTISET`, `SEQUENCE` | `Vec<Value>` | Nested type-tagged arrays |
| `ENUM` | `String` | |
| `OBJECT` | `String` | OID representation |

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
    G --> G5[ROADMAP.md\nRelease plan]
    A --> H[examples/]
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
| [Roadmap](docs/ROADMAP.md) | Planned releases |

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
| [sea-orm-cubrid](https://github.com/cubrid-lab/sea-orm-cubrid) | SeaORM backend for CUBRID |

## Disclaimer

This project is part of [CUBRID Lab](https://github.com/cubrid-lab), an independent open-source initiative for CUBRID developer tooling, and is not affiliated with, sponsored by, or endorsed by CUBRID Corporation or the official CUBRID project.

## License
## Roadmap

See [`docs/ROADMAP.md`](docs/ROADMAP.md) for detailed release plans and protocol implementation progress.



MIT
