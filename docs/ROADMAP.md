# Roadmap

The workspace currently declares version 0.1.0. Implementation does not imply verified compatibility or registry publication.

## Current implementation

- Native CAS framing and handshake, synchronous and Tokio clients, query/transaction APIs and sync/async pools exist in the workspace.
- The current API, protocol correctness, cancellation, ownership and session lifecycle still require verification. See [design #34](https://github.com/cubrid-lab/cubrid-rs/issues/34).

## Next: correctness and compatibility

- [ ] Review the proposed release and architecture decisions and record explicit sign-off.
- [ ] Bound CAS frames (#59), preserve pool capacity (#60), isolate pooled sessions (#61), and retire interrupted sessions (#62).
- [ ] Clarify statement execution and session ownership (#63).
- [ ] Verify declared Rust MSRV (#33), move the default development target to CUBRID 11.4 (#46; `docker-compose.yml` still defaults to 11.2), and independent transaction visibility (#52).

## Next: release candidate verification

- [ ] Verify supported real CUBRID versions and failure paths on the exact candidate commit (#37).
- [ ] Validate versioned crate dependencies, package artifacts and clean external consumers (#37).
- [ ] Reconcile release notes and provenance (#49).

No 1.0 date or registry publication is implied. Release decisions follow the reviewed repository policy and actual evidence.
