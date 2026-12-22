# ADR 0005: Reproducible, language-native development setup

- **Status:** Proposed
- **Date:** 2026-11-07
- **Scope:** Rust Cargo workspace developer setup, quality tooling and environment contracts
- **Prerequisites:** Release governance ADR 0001 and TDD ADR 0004; architecture ADR 0003 remains proposed until reviewed.

## Context

A correct CUBRID design and test-first workflow can still fail when contributors use inconsistent compiler/runtime versions, lockfiles, phantom integration tests or package/module paths that cannot be installed by an external consumer. A developer passing offline tests must not claim real broker/DDL or published package compatibility. This repository therefore requires a reproducible, language-native toolchain, independently executable real CUBRID verification, and honest evidence for its Cargo per-crate SemVer, public Rust interfaces, MSRV, packaging, and real CUBRID tests.

## Decision

Use Cargo/Rustfmt/Clippy from a toolchain compatible with the workspace's declared Rust 1.85 MSRV (CI builds and runs unit tests on 1.85 and stable; `scripts/check_msrv_sync.py` guards the declaration against drift). Keep four crates and workspace dependencies in native Cargo structure; use `cargo fmt --all -- --check`, `cargo clippy --workspace -- -D warnings`, `cargo test --workspace --lib` for offline setup. CUBRID 11.2/11.0 ignored live tests are separate and must execute real SQL. Package dry-run and registry dependency graph are required before 1.0, not automatically changed by this setup ADR.

- Maintain a **single repository-local onboarding guide** [DEVELOPMENT_SETUP.md](../DEVELOPMENT_SETUP.md) that names the actual install/build/offline/live-CUBRID/publish-consumer steps, without requiring other-language package tools.
- Use the repo's checked-in lockfile or module manifest and keep dependency update/publishing workflows separately reviewed. Do not blindly regenerate a lockfile or raise a published runtime floor to fix a development-tool problem.
- Run **non-mutating** preflight/format checks by default. Code-formatters that rewrite files are separate intentional developer actions, not read-only readiness checks.
- Distinguish **setup ready**, **offline tests passed**, **real CUBRID integration passed** and **release artifact verified** as four distinct states. No passing prerequisite implies later states.
- Avoid adding heavyweight per-PR jobs just to demonstrate setup. Reserve required live DB matrix and external consumer checks for relevant behavioral changes and final release candidates.

## Alternatives considered

- **Rejected:** An externally copied setup that ignores this repository's actual toolchain, dependency graph, and test commands.
- **Rejected:** Treat the green CI of an unrelated driver as proof the ORM or new developer machine is ready.
- **Rejected:** Silently replace dependencies, module imports or runtime support bounds during documentation/setup work.
- **Rejected:** Install a non-CUBRID fake server to make a missing real integration test appear green.

## Consequences and trade-offs

The setup guide makes current blockers visible rather than working around them. Some integration commands must remain explicitly blocked until a real CUBRID harness, correct package dependencies and required driver interfaces are validated. Tool-version upgrades may need independent consumer compatibility reviews.

## Blocking questions before setup approval

Confirm MSRV build for all feature sets; decide shared versus per-crate release version, `path` dependencies missing version constraints and Cargo.lock library workflow. Do not mark package publishable merely because `cargo build --workspace` passes.

## Verification / acceptance criteria

- [ ] A clean checkout installs/builds using the declared manifest/toolchain and reproducible documented commands, with actual observed results.
- [ ] A read-only check can identify baseline tools, missing files and unsupported operations without modifying tracked source.
- [ ] The setup guide has no phantom scripts, Docker Compose file or declared test coverage.
- [ ] Language-specific compiler/runtime and package/module path requirements are coherent with existing consumers; divergent development vs consumer versions are explicit.
- [ ] Real CUBRID integration is separately executable and cannot be marked passed when missing/zero/skipped.
- [ ] Final release candidate CI and external consumer/registry verification remain mandatory according to ADR 0001.
- [ ] Maintainer approves the decision and its outstanding blockers. Documentation alone does not mean setup validation passed.

## References

[Design sign-off](../DESIGN_SIGNOFF.md) (currently proposed), [engineering invariants](../ENGINEERING_INVARIANTS.md), [TDD ADR 0004](0004-test-first-development.md), [release ADR 0001](0001-release-governance.md).

**This ADR records a proposed setup contract. It does not itself install tooling, execute tests, change dependency metadata, or authorize a release.**
