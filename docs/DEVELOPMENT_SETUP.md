# Development setup — Rust CUBRID driver workspace

> **Status:** Based on workspace `Cargo.toml`, crate manifests, Makefile and CI. This file does **not** certify that any command has been executed successfully. [ADR 0005](adr/0005-development-setup.md) is Accepted.

## Native Rust workspace

The workspace contains four crates:
`cubrid-protocol` (bounded CAS framing/codecs), `cubrid-client` (sync), `cubrid-tokio` (async), `cubrid-pool` (pool). Their manifests inherit `workspace.package.version = 0.1.0`, edition 2021 and **declared MSRV 1.85**. CI builds and runs every test that needs no server, with and without `--all-features`, on **1.85 and stable**; `scripts/check_msrv_sync.py` checks the manifest against the CI matrix and the version stated in `README.md`, `CONTRIBUTING.md`, `llms.txt` and `docs/PRD.md`; other documents, including this one and `docs/RELEASE_POLICY.md`, must be updated by hand. Live CUBRID tests run on stable only.

Use rustup with a toolchain supporting Cargo, rustfmt and clippy, then:

```sh
git clone https://github.com/cubrid-lab/cubrid-rs.git
cd cubrid-rs
rustc --version
cargo --version
cargo fmt --all -- --check
cargo clippy --workspace -- -D warnings
cargo test --workspace
cargo build --workspace
```

The library workspace does not commit a root `Cargo.lock` on inspected main; Cargo may resolve dependency versions on each checkout. Do not add a lockfile or pin toolchain automatically before the separate decision about MSRV, crate publication and reproducible library testing. CI tooling and a source build are **not** a crates.io publish/install guarantee.

## Decoder fuzzing

`crates/cubrid-protocol/tests/fuzz_decoding.rs` mutates valid replies (every truncation,
extreme integers at every offset, then seeded random edits) with no extra
dependencies. It runs in `cargo test` with 20,000 random inputs; for a longer run:

```sh
FUZZ_ITERATIONS=2000000 cargo test --release -p cubrid-protocol --test fuzz_decoding
```

A panic prints the failing bytes; add them as a unit test next to the decoder.

## Session replay

`crates/cubrid-client/tests/fixtures/session-11.4.hex` is one session recorded from a
disposable database holding only the synthetic rows in
`tests/support/scenario.rs`. Both clients replay it offline (`tests/replay.rs` in
each crate): request bytes must match, replies arrive fragmented, and cutting or
stalling a reply must retire the session without a retry.

Provenance: recorded on CUBRID 11.4.5.1866-e9c17f7, image
`cubrid/cubrid@sha256:36bfafdc98a5b3211291764532cd3d241def03d17f4836e86b11e4f7afa3e13b`,
with the project's own proxy; no third-party code or captures. Regenerate after
changing the scenario or the requests the drivers send:

```sh
F=crates/cubrid-client/tests/fixtures/session-11.4.hex
python3 crates/cubrid-client/tests/replay_tools/record_proxy.py 33999 33000 $F &
cargo run -p cubrid-client --example record_replay -- 'cubrid://dba:@127.0.0.1:33999/testdb'
```

Keep the Tokio scenario (`crates/cubrid-tokio/tests/support/scenario.rs`) in step.

## TLS tests

`cargo test --features tls` covers trust, host name, downgrade and stall cases
against an in-process broker. For the live case, use a disposable container:

```sh
docker run -d --name cubrid-tls -e CUBRID_DB=testdb -p 33115:33000 cubrid/cubrid:11.4
scripts/tls_broker.sh cubrid-tls /tmp/cubrid-tls-certs
CUBRID_TLS_URL='cubrid://dba:@localhost:33115/testdb?ssl=true&ssl_ca=/tmp/cubrid-tls-certs/ca.pem' \
  cargo test --workspace --all-features --test tls -- --ignored
```

## Comparison with JDBC

`scripts/jdbc_compare.sh` runs the same statements with the CUBRID JDBC driver and with
`cubrid-client`, and compares column types, values, row counts and error codes. It is
optional and not part of `cargo test` or CI. It needs a JDK (11 or later), a live server
with a disposable database, and the JDBC driver, which every CUBRID server contains:

```sh
docker cp -L <container>:/home/cubrid/CUBRID/jdbc/cubrid_jdbc.jar /tmp/cubrid_jdbc.jar
scripts/jdbc_compare.sh /tmp/cubrid_jdbc.jar localhost:33000/testdb
```

The statements are in `crates/cubrid-client/tests/jdbc/cases.txt`. Accepted differences are
in `expected_differences.txt` next to it, each with its reason; any other difference, and a
listed one that is gone, fails the run. JDBC is evidence here and not a specification: when
the two drivers differ, find out what the server sent before changing either side.

The output starts with the versions of Java, the JDBC driver, the server and this
repository. Runs on 2026-12-28, with 73 statements and the 4 listed differences each:

| Server | JDBC driver |
|:---|:---|
| 11.4.7.1995 | 11.3.1.0050 |
| 11.2.9.0866 | 11.2.1.0040 |
| 11.0.17.0452 | 11.0.17.0452 |
| 10.2.19.9052 | 10.2.19.9052 |

Bound parameters, transaction outcomes and the Tokio client are not compared.

## Test layout

| Suite | Contract | Needs |
|:---|:---|:---|
| `cubrid-client/tests/integration.rs` | blocking transport against a server | `CUBRID_TEST_URL` |
| `cubrid-tokio/tests/integration.rs` | Tokio transport against a server | `CUBRID_TEST_URL` |
| `cubrid-pool/tests/integration.rs` | lease, reset and capacity behaviour | `CUBRID_DSN` |
| `*/tests/{call,deadline,replay,tls,undecodable}.rs` | the same offline peer against each client | nothing |

The sync and Tokio suites deliberately repeat scenarios: they exercise different
code. Share only what must be identical for both, namely the offline peers under
`crates/cubrid-client/tests/support/`. A live test must fail, not skip, when its
server or variable is missing.

## Live CUBRID setup

The repository contains `docker-compose.yml` with default CUBRID 11.4 (override with `CUBRID_VERSION=11.2 docker compose up -d` to investigate an older server), `CUBRID_DB=testdb` and host port 33000. Integration helpers use **both** `CUBRID_TEST_URL` (clients) and `CUBRID_DSN` (pool). Run only with an isolated disposable broker/database:

```sh
docker compose up -d
export CUBRID_TEST_URL='cubrid://dba:@localhost:33000/testdb'
export CUBRID_DSN='cubrid://dba:@localhost:33000/testdb'
cargo test --workspace -- --ignored
docker compose down
```

The ignored-test selector alone is insufficient evidence; verify a nonzero count of actual SQL-executing tests and capture pass/fail/skip on named CUBRID versions. Pull-request and main CI run the live suite on CUBRID **11.4** only; the job records the server version and image digest in its summary and fails if no live test ran. CUBRID 11.0 and 11.2 run only in the manually dispatched `Release preflight` workflow (see `RELEASE_POLICY.md`). Until a run is recorded, 11.0/11.2 are not claimed as tested on the current code.

## Cargo publication feasibility

The internal crate dependencies currently use `path = "../..."` without version constraints. Before claiming crates.io publishing or a stable 1.x, design and verify per-crate versioned dependencies, publishing order, external Cargo consumer, Rust MSRV and feature compatibility. This is tracked in [#30](https://github.com/cubrid-lab/cubrid-rs/issues/30) and [#37](https://github.com/cubrid-lab/cubrid-rs/issues/37).

## Setup exit criteria

- [ ] One compatible toolchain is installed with rustfmt/clippy, and normal unit checks genuinely pass.
- [ ] Minimum Rust version is **actually tested** before support is claimed.
- [ ] Real CUBRID client/Tokio/pool tests run with nonzero broker SQL assertions.
- [ ] Path/version dependencies and publish order are proven with clean external consumer builds before 1.0.
- [ ] [Architecture draft PR #35](https://github.com/cubrid-lab/cubrid-rs/pull/35) and [release policy](RELEASE_POLICY.md) remain prerequisites.
