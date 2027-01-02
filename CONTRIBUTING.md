# Contributing to cubrid-rs

## Pull request preparation and writing

- Before starting, verify the repository's current default branch (`main`), the owning issue/assignee, and existing open or recently merged PRs. Keep one coherent, independently reviewable change; coordinate overlap instead of duplicating work or rewriting a contributor's branch.
- Open ready PRs against the current default branch. A maintainer-approved release/backport or other integration branch is an explicit, documented exception. If work depends on an unmerged PR, keep it local or draft, name the prerequisite, and rebuild/rebase on the updated target after it merges (including squash merges); check the actual diff and rerun applicable final-head checks before requesting review.
- Follow this repository's existing PR title convention. Describe the concrete behavior or outcome in plain English, not a vague update, internal task ID, unexplained acronym, or agent narration.
- Write a concise, self-contained body: problem and before/after behavior, why the approach is needed, focused changes and non-goals, related issue/acceptance criteria and dependencies, and user-facing compatibility/risk when relevant. Use a closing keyword only when the change actually completes its linked issue.
- Report commands actually run, observed results (including failures/skips), applicable versions and final-head CI links; identify unrun checks and remaining limitations. Distinguish offline/mock checks from real system evidence. Never invent test, review, or approval results, or mark pending work complete. Disclose material agent involvement and actual human verification without generated boilerplate.
- For feature proposals, claimed gaps or significant design changes, separate observed behavior from inference. Test the strongest plausible existing alternative or counterexample, using the actual supported environment for environment-dependent claims where feasible. Prefer the least new contract; stop implementation and correct the issue if its premise is disproved.
- For maintainer-directed changes that add a stable public contract, runtime dependency, or material compatibility/support commitment, record the user need, alternatives, continuing maintenance cost and an explicit local product decision before implementation. Triage or green CI is not product approval; research is not implementation authorization. This does not restrict human-led outside contributors from proposing changes under local contribution rules or add a blanket approval gate for ordinary fixes.
- For a bug fix, include the minimal reproduction and a durable regression check when feasible, or explain why not. Report the environment and classify product, upstream/server or environment limitations; do not hide failures through broad skips or suppressions. For claims about another project, link its evidence as context; keep acceptance, validation and ownership local.
- If adding temporary tooling, identify its purpose, owner, local issue, evidence location and removal/review trigger. Prefer one-off manual execution over permanent CI for one-off work; justify new ongoing CI/test cost. Preserve stable supported tools and existing required checks.
- Before readiness and merge, recheck the base, head, focused diff, dependencies, actual CI/review results and unresolved findings. A skipped/stale/rate-limited bot review is not evidence of review. Preserve the repository's existing CI, security, contributor, independent review and release requirements; this guidance adds no new required check or merge authority.

**Issue titles** use type-only prefixes such as `feat:` and `bug:` without module scope. **PRs and commits** continue to use Conventional Commits and local CI. See [AGENTS.md](AGENTS.md) for evidence, triage and verification responsibilities.

Thank you for your interest in contributing. This guide explains the development workflow and quality standards for this repository.


## Suggest improvements and credit problem discovery

You can contribute by **finding problems**, not just implementing a ready-made
task. Confusing docs and onboarding, missing tests, an unexpected result or
an awkward workflow are worth reporting. Select **Improvement Idea** from
[New issue](https://github.com/cubrid-lab/cubrid-rs/issues/new/choose).
One clear observation is enough; the fix, root cause, reproduction and
acceptance criteria can be unknown at intake. Maintainers check duplicates,
evidence, relative priority, ownership and implementation scope during triage.

Keep secrets, private logs, personal data and security vulnerabilities out
of public issues. A suggestion is not permission to implement a new public
feature or to bypass design, safety, CI or release gates. Don't open a
separate issue merely to satisfy a checkbox before a small PR **where local
implementation rules permit a direct PR**; check existing issues and PRs.

When a reported problem leads to a PR, **link the originating issue** and
acknowledge its verified reporter as a reporter. In reviews, distinguish
discovery from code authorship; in curated release notes, preserve the
repository's verified implementation-author credits and, where useful and
allowed, add a separate `reported by @handle` credit. Do not invent
identities or require repetitive credit boilerplate.

## Table of Contents

- [Development Setup](#development-setup)
- [Running Tests](#running-tests)
- [Code Style](#code-style)
- [Pull Request Guidelines](#pull-request-guidelines)
- [Reporting Issues](#reporting-issues)

---

## Run CUBRID locally

You need Docker with Compose v2 and `make`.

```bash
make try                             # start CUBRID, wait for it and run a first query
make csql                            # open CUBRID's SQL shell; ;exit leaves it
make csql SQL="SELECT VERSION()"     # run one statement
make docker-down                     # stop it and keep the data
```

If port 33000 is taken, add `CUBRID_TEST_PORT=33522`, or any free port, to each command.
Tests and examples that connect to this server need the same port in their own setting.
The database is `testdb`, the user is `dba` and the password is empty.

## Development Setup

### Prerequisites

- Rust 1.85 or later
- Git
- Docker (for integration tests)

### Installation

```bash
git clone https://github.com/cubrid-lab/cubrid-rs.git
cd cubrid-rs
cargo build --workspace
```

---



## Reproducible development setup

Before changing code, follow [the repository-specific development setup](docs/DEVELOPMENT_SETUP.md) and [ADR 0005](docs/adr/0005-development-setup.md). Start from the committed language-native manifest and a **clean checkout**, run non-mutating local checks, and record the actual toolchain and results. Do not interpret a mock suite or missing/fully skipped integration tests as real CUBRID verification, and do not alter Cargo crate compatibility, feature graph or MSRV or release tooling to work around an unverified local setup issue. The setup ADR is Proposed and awaits review.

## Test-driven implementation

For bug fixes or behavioral features, start from a reviewed interface/SQL/transaction design. Use the [TDD decision](docs/adr/0004-test-first-development.md): **Red** (run a new focused test and capture the genuine target failure), **Green** (smallest production change passing that test), **Refactor** (rerun related tests and final PR CI). In the PR description record the failing assertion/error **actually observed**, the passing assertion, which regressions ran, and whether real CUBRID validation ran or remains unverified. A mock-only pass cannot establish server compatibility; the exact release candidate still requires full live DB validation. No deliberate failing tests or skipped release checks may be left to satisfy the TDD process. For documentation and upstream feasibility work, describe the design/probe evidence rather than forcing an irrelevant Red test. The ADR and design contracts are proposals until reviewed and accepted.

## CUBRID correctness and regression evidence

For changes to Rust client/crate ownership, error and protocol semantics, read [this repository's engineering invariants](docs/ENGINEERING_INVARIANTS.md) **before** implementation and review. The requirements follow the Rust CAS workspace and its own transport/ownership contracts, not another package's failure reports or test results. In the pull request, describe the behavioral invariant affected, the normal and failure cases tested, and which checks were offline, real CUBRID or independently compared with JDBC. State the exact CUBRID/runtime/driver versions and test outcomes when claiming database compatibility. **Do not mark tests as passed when they were skipped, missing or never executed.**

For documentation-only or nonbehavioral changes, explain why a database run is unnecessary rather than manufacturing an integration result. The final **release candidate** still follows the repository's full live-CUBRID release gate, separate from ordinary PR path optimization. These expectations supplement, and do not weaken, the established review/CI rules.

## Running Tests

### Unit Tests

```bash
cargo test --workspace
```

### Integration Tests (Requires CUBRID)

```bash
make try
export CUBRID_TEST_URL="cubrid://dba:@localhost:${CUBRID_TEST_PORT:-33000}/testdb"
export CUBRID_DSN="$CUBRID_TEST_URL"
cargo test --workspace -- --ignored
make docker-down
```

---

## Code Style

Use standard Rust tooling and keep CI checks clean.

### Required checks

```bash
cargo fmt --all
cargo clippy --workspace -- -D warnings
```

### Conventions

- Keep APIs small and explicit
- Avoid breaking changes to public interfaces without discussion
- Add tests for protocol/driver behavior changes
- Keep docs and examples aligned with actual behavior

---

## PR review outcomes

Use the same decision labels for every PR, whether human-authored or AI-assisted:

- **`APPROVE`** a reviewed, non-blocking change; optional suggestions can accompany approval instead of delaying it.
- **`REQUEST_CHANGES`** for an actionable must-fix defect, with the affected code and required correction clearly identified.
- **`COMMENT`** when asking a question or when a review is not yet decisive. The author cannot approve their own PR; never imply an AI review is an independent human approval.
- Code approval and GitHub Actions **run approval** are separate. `action_required`, pending, failed or stale required CI checks do not permit merge, even if a code review is approved. Confirm final-head CI, resolved blocking findings, applicable independent/security/integration requirements and the maintainer's merge decision before merging.

See [Pull request guide — PR review outcomes](docs/agents/pull-requests.md#pr-review-outcomes-common-decision-rules). Existing repository-specific branch, release, security and required-review safeguards continue to apply.

This repository also follows the CUBRID Lab [PR review standard](https://github.com/cubrid-lab/.github/blob/main/docs/PR_REVIEW_STANDARD.md): check automated review results and reply to every review comment before merging, get an independent review for library code, public API, CI/publish workflows and release notes, and never approve your own PR. Where another rule in this guide asks for less, the standard applies.

## Pull Request Review and Merge Policy

All contributors follow the same process regardless of whether they use
OpenCode, Codex, Claude Code, ChatGPT, Copilot or no AI tool. Keep a PR
focused, provide relevant tests and affected docs, and describe validations
not performed locally. **Required GitHub Actions CI** is the authoritative
test record for the final head; local runs are recommended but not an extra
merge gate. Oracle, Copilot and `agent-review` may help reviewers but their
results are advisory, not required tool-specific approvals. The responsible
maintainer checks correctness, tests, security, maintainability, CI and
outstanding review findings before merging. Changes affecting credentials,
workflow write permissions or release/publishing operations receive explicit
independent maintainer scrutiny. Existing branch protection and repository
test commands remain unchanged.

## Pull Request Guidelines

### Before submitting

1. Create a focused branch from `main`.
2. Add or update tests for behavior changes.
3. Run:
   - `cargo test --workspace`
   - `cargo clippy --workspace -- -D warnings`
   - `cargo fmt --all -- --check`
4. Update docs and changelog-related files when requested.

### PR content

- Keep each PR scoped to one feature/fix.
- Explain both what changed and why.
- Link related issues (for example: `Fixes #42`).
- Include migration notes if behavior changes.

### Review process

- At least one review before merge.
- Required CI checks must pass.
- Backward compatibility is preferred unless intentionally changed.

---

## Issue ownership and coding agents

Before implementing a change, inspect the latest `main`, open issues and
overlapping PRs in **cubrid-rs**. New issues start with `status: needs triage`:
maintainers review evidence, duplicate work, type, scope and relative urgency
against this repository's open queue. Use exactly one
`priority: critical/high/medium/low` and one `size: XS/S/M/L/XL`.
Only remove the intake status after verifying the saved GitHub labels and
actual triage decision. A priority label never means a PR is merge-ready.

### Triage checklist

Issues created through the API or CLI get the intake label from
`.github/workflows/issue-triage.yml`; do not remove it before finishing this list.

- [ ] Evidence or reproduction is real and in this repository's scope.
- [ ] No duplicate open or closed issue and no overlapping PR. A duplicate is
  closed with a link to the original after moving over any new evidence.
- [ ] One type label; compare with **all** open issues, then one priority label.
- [ ] One size label. Split `size: XL` work into independently reviewable issues
  and keep the parent open as a tracker; do not close it automatically.
- [ ] Dependencies and verifiable acceptance criteria are written down.
- [ ] Read the labels back, then remove `status: needs triage`:
  `gh issue view <number> --json labels`.

Keep assignees and existing area labels. Do not use `size: medium`; use `size: M`.

A human contributor can work on an unclaimed issue without a named AI reviewer
or preapproval; maintainer-operated autonomous agents need explicit authorization
and a confirmed assignee for non-newcomer internally assigned work. Check active
contributors and agree on handoffs before overlapping the same change.

Keep protocol framing and malformed-input handling panic-free, including in
both sync and Tokio clients. Inline `#[cfg(test)]` modules are valid Rust unit
tests; separate `tests/` integration cases run only when appropriate.
`cargo test --workspace` does **not** prove ignored, live CUBRID scenarios
passed; run `cargo test --workspace -- --ignored` with a real database and
report that evidence separately. No additional agent-specific test gate.

## Temporary tooling

Prefer running a one-off step by hand over committing it. Commit a temporary
script, migration, debug helper or repair workflow only when it must be reviewed
or repeated, and do not give one-off work a permanent CI job or a large test suite
unless the risk warrants it.

State next to it (PR description or adjacent document):

- [ ] purpose
- [ ] owner and the open issue in this repository that tracks it
- [ ] the event that ends it, or when to review it
- [ ] evidence to keep, and what cleanup removes

When that event happens, the owner records a retain-or-remove decision in the
tracking issue, after checking callers, tests, build, CI, published artifacts and
compatibility. Release tooling, compatibility paths, reproducible tests, offline
test peers and diagnostic utilities that are in use are not temporary.

**Worked example: the release body repair tool**

| | |
|:---|:---|
| Files | `scripts/reconcile_historical_release_bodies.py`, its test, its step in `sync-release-notes.yml`, `docs/HISTORICAL_RELEASE_BODY_REPAIRS.md` |
| Affects | GitHub Release bodies only; no crate or API |
| Purpose | guarded, body-only correction of an already published release note |
| Review event | reviewed 2026-12-23 after the v0.1.0 correction: retained for later releases; next review if releases move to another process (owner: repository maintainer) |
| Keep | the audit record and the released note sources |
| Check first | `python3 -m unittest discover -s scripts`, and that the note quality lint does not import it |

---

## Reporting Issues

When reporting bugs, include:

- Rust version (`rustc --version`)
- CUBRID version
- `cubrid-rs` version
- Reproduction steps or minimal example
- Full error output/logs

For feature requests, include problem statement and expected API behavior.


## Issue difficulty (separate from size)

Alongside the existing priority and size review, maintainers and authorized
triagers apply **one difficulty label only when the evidence supports it**:

- `difficulty: beginner`: basic repository skills and clear, bounded checks.
- `difficulty: intermediate`: project-specific implementation or focused
  integration and failure-case validation.
- `difficulty: advanced`: specialist protocol, concurrency, data integrity,
  security, compatibility or architecture knowledge and correctness risk.

Consult the affected current default-branch source, issue evidence, acceptance
criteria, dependencies and overlapping PRs; do not infer difficulty from size,
priority, the title or keywords. If evidence is insufficient, leave difficulty
unset and record why. Re-fetch the saved labels and verify the difficulty or
the recorded reason it remains unset; remove the intake label only after
overall triage is complete. Do not change unrelated labels, priority, size,
ownership or triage status solely to classify difficulty.

Autonomous agents must never relabel existing newcomer-reserved issues; only
human maintainers may classify them without changing the reservation. Difficulty
does not authorize implementation, workflow execution, merging or release.
See the [shared difficulty rubric](https://github.com/cubrid-lab/.github/blob/main/docs/ISSUE_DIFFICULTY.md)
for examples. Existing repository-specific review and validation rules remain
unchanged.

## Issue handoff and development progress

Use the issue and PR's actual state as evidence. Classification, authorization,
implementation, review and completion are **different decisions**:

1. **Intake / triage:** A newly filed issue starts with `status: needs triage`.
   Check evidence or reproduction, duplicate open/closed issues and overlapping
   PRs, repository scope, type, priority, size, dependencies, and verifiable
   acceptance criteria. A maintainer removes the intake label only after
   confirming the saved GitHub metadata. Do not infer priority, size, difficulty, or triage
   completion automatically from the title or an AI suggestion.
2. **Ready:** Triage completion alone does not authorize development. Record
   the Ready decision in the issue only when the intended outcome and non-goals are bounded, blockers
   have been resolved, and any repository-specific product, architecture,
   safety or compatibility decisions have been accepted. Unresolved research
   remains investigation; blocked work records its dependency and next action.
3. **In Progress:** Before maintainer-directed or autonomous implementation,
   identify the actual implementer in the GitHub Assignee field, check whether
   another open PR already owns the change, and link the implementation PR to
   its issue. Human-led outside contributors may propose a change on an
   unclaimed issue without prior assignment or an AI-tool-specific approval;
   coordinate with existing assignees and follow the local contribution rules.
4. **In Review:** A PR is in review only when its scoped change and verification
   evidence are available. Check the required CI on the final PR head, test
   coverage appropriate to the risk, unresolved review findings and any
   repository-specific independent review or live-system validation. A bot
   review or passing CI cannot replace an outstanding product/safety decision.
5. **Done:** Record the actual disposition: a merged and validated change,
   a completed investigation with evidence, or an explained duplicate/not-
   planned closure. Use an issue-closing PR keyword only if merging actually
   satisfies its acceptance criteria. A merged PR is not proof that any
   deferred integration, fault, security or release verification has passed.

**Tracking without boards:** GitHub Issues and pull requests are the only
workflow tracker. The sole lifecycle label is `status: needs triage` for
unreviewed intake. Once triage is completed, remove that label after checking
the actual saved issue metadata; do not create `status: ready`, `status: in
progress`, or other duplicate workflow labels. Record the **Ready** decision,
remaining dependencies, and next action in the issue. For **In Progress**,
identify the actual implementer using Assignees and add a concise start/handoff
comment; link the working PR when it exists. **In Review** is visible from the
linked open, non-draft PR and its actual review/check status. A **Blocked**
issue records the blocker, responsible party, and unblock condition in a
comment. **Done** is the issue's Closed state with the recorded validated
outcome or explained disposition, not merely the existence of a merged PR.
Do not configure or depend on GitHub Projects/boards. Priority measures impact,
size estimates effort, and difficulty describes required expertise and correctness risk; none represents work-in-progress.
This guidance introduces no new automated merge gate and does not supersede
this repository's design, testing, security, or release requirements.

## Human-led and bounded autonomous contributions

Human-only and human-directed AI-assisted contributions are equally welcome under the existing unclaimed-work path; no agent tool or tool-specific reviewer is required.

`good first issue` and any newcomer-reserved task are exclusively for human-led contributors, including people who direct AI assistance. Autonomous agents (external or maintainer-operated) must never claim, comment on, edit, assign, relabel, close, implement, submit PRs for, or otherwise take over or bypass existing newcomer-reserved issues. There are no exceptions, even with specific maintainer authorization. Human maintainers manage any newcomer issue lifecycle; agents may discover and report new opportunities without taking ownership or touching existing newcomer-reserved issues.

External or maintainer-operated autonomous agents may participate only on explicitly authorized, narrowly scoped, non-reserved local issues with an accountable human operator and a verified GitHub assignee. Check ownership and overlapping PRs, record acceptance criteria, affected files, non-goals and stop conditions before work, and stop when scope, permission, safety or evidence is uncertain. This is not authorization for other work, workflow privileges, merge or release. Report material agent involvement, actual checks and results, omitted checks, residual risks and the extent of human verification truthfully. No evaluation score or author/self-review replaces applicable CI, independent review or required human approval; a separate agent review may satisfy an existing independent-review requirement only where local policy permits, never a required human approval.

Preserve panic-free CAS framing, sync/Tokio APIs, statement and transaction lifetimes, codecs and real CUBRID evidence. Existing local engineering, testing, security, review and release requirements remain unchanged. Record and review actual evidence from a bounded pilot before expanding autonomous participation.
