# Idiomatic Rust driver architecture for CUBRID

**Status:** Accepted 2026-12-22 with [ADR 0003](adr/0003-native-architecture-boundaries.md). "Current contracts" describes the code; "Design constraints" includes targets not yet built. Not a 1.0 readiness statement. Parent: [#34](https://github.com/cubrid-lab/cubrid-rs/issues/34).

## Principles

- Implement **CUBRID CAS and SQL semantics** as the source of truth. Verify CUBRID wire behavior from actual protocol outcomes and live tests; unrelated drivers cannot dictate Rust APIs or async semantics.
- Use Rust's ownership, borrowing, `Result`, `Send`/`Sync`, Cargo feature and SemVer conventions. Preserve idiomatic Rust interfaces without unnecessary `unsafe` or FFI.
- This workspace owns CAS protocol and driver operations; external ORM integrations own their own SQL generation and API compatibility.

## Workspace boundary

```mermaid
flowchart LR
    pool[cubrid-pool] --> client[cubrid-client]
    pool --> tokio[cubrid-tokio]
    tokio --> client
    client --> protocol[cubrid-protocol]
    tokio --> protocol
```

`cubrid-tokio` depends on `cubrid-client` for DSN parsing and TLS trust rules.
`cubrid-pool` offers `SyncPool` over the blocking client and `AsyncPool` over the
Tokio client.

| Crate | Owns | Must not own |
| --- | --- | --- |
| `cubrid-protocol` | Versioned messages, framing, type codecs, parse limits and protocol errors | TCP/Tokio, reconnect policy, ORM SQL |
| `cubrid-client` | Blocking connection, query/statement/cursor/transaction API | Tokio execution or ORM clause generation |
| `cubrid-tokio` | Async socket, cancellation-safe request flow and cursor fetching | Re-encoding protocol concepts independently |
| `cubrid-pool` | Pool limits, lease ownership, idle validation, fair waiting and shutdown | Implicitly sharing a physical connection between active transactions |
| ORM adapters (separate repositories) | Framework-specific SQL, schema mappings, query and result adapters | CAS protocol or transport |

## Current contracts

### Ownership and thread safety

| Type | Owns | Bounds (tested in `cubrid-pool/tests/auto_traits.rs`) |
|:---|:---|:---|
| `Client` (both) | one CAS session and its socket; every operation takes `&mut self` | `Send + Sync` |
| `Statement` (both) | a server handle and the id of the session that prepared it; refuses any other client | `Send + Sync` |
| `Transaction` (both) | the only access to its client until it ends; `drop` rolls back (Tokio: before the next request) | `Send + Sync` |
| `BorrowedStatement` (both) | a server handle and the only access to its client; `drop` closes the handle (Tokio: before the next request) | `Send + Sync` |
| `QueryResult` | owned rows; borrows no buffer | |
| pools | idle sessions and the capacity count | `Send + Sync` |
| pooled lease | exclusive use of one session until dropped | `Send` |

### Session state

| Event | Session afterwards |
|:---|:---|
| server error reply | usable |
| parameter rejected before sending | usable, nothing sent |
| timeout, dropped Tokio future mid-request, I/O or framing error | retired: `is_closed()`, then `ConnectionClosed`; nothing replayed |
| COMMIT or ROLLBACK whose reply is lost | retired; **outcome unknown** to the caller |
| auto-commit off and a statement sent | `in_transaction()` until COMMIT or ROLLBACK completes |
| sync `Transaction` dropped, or a COMMIT of either client refused | rolled back and usable; retired if the ROLLBACK fails |
| Tokio `Transaction` dropped | `in_transaction()`, and the server keeps its locks; the next request first sends the ROLLBACK, and is not sent if that fails |
| `BorrowedStatement` closed or dropped | usable; retired if the server refuses the close request or its reply cannot be read (Tokio after `drop`: the next request returns that error and is not sent) |

### Pool return

A lease restores the auto-commit mode it was lent with. `SyncPool` rolls back an
open transaction and discards the session if that fails. `AsyncPool` cannot await
in `drop`, so it discards a session that may hold a transaction. Retired sessions
are discarded. A closed pool lends nothing.

### Errors and limits

Typed errors per crate; server codes are preserved; no automatic retry. Reply
frames and element counts are bounded before allocation. One DSN `timeout` bounds
connect plus handshake, and each request/response exchange.

## Design constraints

- Verify CUBRID behaviour with live tests; other drivers do not dictate Rust APIs.
- `#![deny(unsafe_code)]`, no FFI; `cubrid-protocol` needs no async runtime.
- A handle from an old CAS session is never used on another.
- Temporal and decimal conversion must preserve meaning.

## Audit against the design (2026-12-22)

| Gap | Issue | Priority |
|:---|:---|:---|
| `SyncPool` could lend after close | #95 (fixed) | medium |
| No pool acquisition timeout or fair waiting | #96 (fixed) | medium |
| Idle sessions are not validated | #97 (fixed, opt-in) | medium |
| No transaction guard; statement drop leaves the server handle | #98 (fixed; [design](adr/0006-borrowed-transactions-and-statements.md)) | medium |
| LOB, collection and OID values are undecoded | #99 (fixed) | low |
| No JDBC semantic comparison | #100 (fixed, run by hand) | low |

## Test strategy

Codec unit tests and deterministic mutation tests; offline CAS peers shared by the
sync and Tokio clients (deadlines, replay, TLS); Tokio cancellation and pool
tests; live suites on 11.4 in CI and on 11.4, 11.2 and 11.0 in the release
preflight. Comparison with JDBC is optional and run by hand (`scripts/jdbc_compare.sh`).

## Release compatibility

Cargo `0.x` rules govern the workspace ([release policy](RELEASE_POLICY.md)). Each
crate's public API is audited separately even with a shared version. No 1.0,
MSRV increase or feature removal follows from this design.
