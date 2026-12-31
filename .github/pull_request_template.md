<!-- Lessons from prior development: for a claimed gap, state the existing alternative/counterexample tested; for a material public contract/dependency/support change, link the local product decision and justify user need. For fixes, give a reproduction/regression or explain why unavailable. For temporary tooling, state purpose, owner, and removal/review trigger. Include only applicable evidence; no new required CI check. -->

<!-- PR preparation: target the actual default branch (main) unless a maintainer-approved exception is documented. Keep dependent work draft until the prerequisite merges and the final diff/checks are verified. Follow the local title convention; explain the concrete before/after behavior, motivation, scope, issue/dependencies and actual test results (including skips/failures and limitations). Use closing keywords only for completed acceptance criteria. Do not claim unperformed checks or approvals. -->

## High level description of this Pull-request
Include motivations, reasons, and background to add context to your contribution.
Include a description of changes associated with your commit(s)

## Related Issues
- List all related issues or NA

## Reviewers
- Use @Mentions to specify the reviewers for your PR.

# CHECKLIST:
Make sure all items are marked when you submit the pull-request.

- [ ] Relevant documentation for functions, tests, crates, or docs has been updated
- [ ] All tests pass with no errors (`cargo test --workspace`)
- [ ] Code passes `cargo clippy --workspace -- -D warnings`
- [ ] Code is formatted (`cargo fmt --all`)
- [ ] Update `CHANGELOG.md` with a summary of your changes if requested

## CUBRID correctness and regression evidence

<!-- For affected behavior, show the observed checks or mark unavailable honestly. See docs/ENGINEERING_INVARIANTS.md. -->

- [ ] Changes to protocol, sync/async I/O or pools include malformed-frame, cancellation, stale-handle and transaction ownership/failure reasoning as applicable.
- [ ] Rust public API, `Send`/`Sync`/lifetime and Cargo/MSRV compatibility were assessed if affected.
- [ ] Real CUBRID tests were executed and their versions/results recorded if database behavior changed, or their absence is explicitly stated; no green result comes from zero/fully skipped tests.
- [ ] The affected crate's packaging and versioned dependency contract is reviewed for user-visible changes.

## Test-first evidence and design approval

<!-- Applicable to behavioral implementation. For docs-only or design feasibility work, write N/A and the actual evidence. See docs/adr/0004-test-first-development.md and docs/DESIGN_SIGNOFF.md (in the design PR where applicable). -->

- [ ] **Design:** The public behavior/SQL/transaction/error contract and owning layer were reviewed before implementation (link ADR/issue or explain N/A).
- [ ] **Red:** A targeted test failed for the expected **behavioral** reason; summarize the observed failure or state why test-first did not apply.
- [ ] **Green:** The smallest implementation passes the new test; name the exact test command and outcome.
- [ ] **Refactor:** Related regression tests and required final-head checks pass, with observed CI links when available.
- [ ] **Live CUBRID:** For behavior depending on the server, distinguish real DB tests from mocks; include exact server/runtime/driver versions and passed/failed/skipped cases, or explicitly mark the behavior unverified.
- [ ] **Release:** No version/support claim or publication is inferred from a green mock or skipped integration job; final release candidates follow the separately reviewed full DB gate.

## Development environment and dependency verification

<!-- For a behavior/CI/dependency change, give observed results. For docs-only or unrelated work, state N/A with a reason. See docs/DEVELOPMENT_SETUP.md and ADR 0005. -->

- [ ] Clean checkout and native dependency install resolve without unexpected manifest/lockfile changes; report runtime/compiler version and result, or explain why not run.
- [ ] Do not confuse local build/offline tests with actual live CUBRID SQL execution. Record the database/version and count of executed integration cases when claiming that behavior.
- [ ] Cargo workspace/crate dependencies, public features, MSRV and package version constraints are reviewed if relevant; no silent compatibility-breaking setup change.
- [ ] Required final-head CI and release checks remain in place; missing/failed/skipped checks are reported truthfully and a docs-only shortcut is **not** a release verification.

## Repository-specific technical justification

- [ ] This change is justified by `cubrid-rs`'s own Rust crate API, CAS protocol, Cargo/MSRV requirements, or verified CUBRID behavior, not another language's design precedent or release schedule.
- [ ] External references, if any, are explicitly needed for tested Cargo consumers or independent database comparison and do not replace this repository's tests, issue ownership, or approval.

## Agent involvement (if material)

- Agent role and scope of human verification:
- For an authorized autonomous task, local non-reserved issue and accountable operator:
