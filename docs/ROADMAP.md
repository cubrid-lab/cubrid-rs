# Roadmap

The workspace declares version 0.1.0. Nothing is published on crates.io. Releases
are incremental 0.x releases; there is no 1.0 target or date.

## Implemented and tested

Each item has tests that run in CI. Where a live suite covers it, it runs on
CUBRID 11.4 (and on 11.2 and 11.0 in the release preflight). Failure paths such as
hostile frames, stalls and pool cancellation are covered only offline, against
in-process peers.

- CAS protocol codec with bounded frames and element counts (#59), fuzzed (#76).
- Sync and Tokio clients: server-side parameter binding (#73), statement ownership
  (#63), request deadlines (#74), session retirement on interrupted requests (#62),
  recorded-session replay (#77).
- Sync `Transaction` and `BorrowedStatement`, which roll back and close when dropped (#98).
- Pools that keep capacity under cancellation (#60) and never share a transaction
  between borrowers (#61).
- Opt-in verified TLS (#75; 11.4 only).
- Declared MSRV 1.85 (#33) and packaged crates that build from a clean consumer (#37).

## Not implemented or not verified

- Reading or writing LOB content through a locator, and collections inside collections.
- The same two types in the Tokio client.
- Brokers that redirect to another port (untested on all platforms).
- CUBRID versions other than 11.0, 11.2 and 11.4.

## Next, in dependency order

1. Record acceptance of the release and architecture decisions ([ADRs](adr/README.md), #34).
2. Run the release preflight on a chosen candidate and publish 0.x crates in order
   ([release policy](RELEASE_POLICY.md)); this needs an explicit maintainer decision.
3. Add the transaction and statement types of [ADR 0006](adr/0006-borrowed-transactions-and-statements.md)
   to the Tokio client before any API stability claim ([#98](https://github.com/cubrid-lab/cubrid-rs/issues/98)).
