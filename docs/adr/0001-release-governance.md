# ADR 0001: Release governance and compatibility contract

- **Status:** Accepted (2026-12-22)
- **Date:** 2026-11-07
- **Decision scope:** cubrid-rs release and supported-consumer contract
- **Owner:** Repository maintainers

## Context

A tag, passing mock suite, or green job without executed database cases does not establish a ready release of cubrid-rs. The release contract follows this repository's own responsibilities as the Rust CAS protocol, sync/async client and pool crates, including Cargo per-crate SemVer, public Rust interfaces, MSRV, packaging, and real CUBRID tests. External package versions cannot substitute for local compatibility evidence.

## Decision

Respect Cargo's semver-compatible 0.x family and rust-version/MSRV declarations. Current Rust workspace has cubrid-protocol, cubrid-client (Rust crate), cubrid-tokio and cubrid-pool, sharing workspace version 0.1.0; a shared number alone is not joint API maturity. Before 1.0 choose and document either jointly verified 1.0 for every crate, or independently versioned crates with correct dependency ranges and publish order. Verify each crate's packaged external consumer, Cargo registry-resolvable dependencies, async/ownership API, features, MSRV and real CUBRID tests. Coordinate verified compatibility with separate ORM consumers where needed, not automated equal tags. (Scope clarified on 2027-01-01 after retirement of the previous experimental adapter; the independent-release decision is unchanged.)

Applicable SemVer classification: a compatible bug/security fix is generally PATCH, an additive feature MINOR, and an incompatible public behavior or supported-environment change requires a reviewed breaking release (under current 0.x rules, commonly the next 0.y.0; at 1.x+ a MAJOR). Changes to SQL generation, data types, migrations or transactions can be compatibility-breaking without exported-type changes. A release candidate must have a reviewed version and notes, a final immutable commit, actual live CUBRID evidence when database behavior is claimed, and verified published artifacts. Keep omitted/failed checks visible; never invent approval or successful publication.

## Alternatives considered

- **Rejected:** Assume all workspace crates are ready for 1.0 because workspace.package has a single version; publish path-only dependencies directly; treat unrelated DB API policies as Cargo contracts.
- **Rejected:** Making this package's releases contingent on matching another repository's version number or calendar.
- **Rejected:** Treat an issue, green mock suite, GitHub tag or draft changelog as sufficient release evidence.

## Consequences and trade-offs

Independent crate gates and Cargo dependency ordering introduce release planning, but prevent premature version commitments and broken registry installs.

Maintainers must explicitly review the supported matrix and any runtime/API removal. Compatible fixes may be released independently when their own gates pass. Release automation can prepare PRs but must not bypass a maintainer review, exact candidate test or registry verification.

## Verification / acceptance criteria

- [x] Maintainer reviews and accepts this ADR, links the approval and records acceptance date. — *approval recorded below*
- [x] Published README/release guide and dependency version declarations agree with the reviewed compatibility contract. — *README, release policy and versioned internal dependencies (#90, #94)*
- [x] A candidate-specific CI check identifies supported CUBRID server versions, tests run/passed/failed/skipped, runtime and driver/ORM versions, and actual artifact. — *`Release preflight` records server, image, counts, Rust and crate hashes (#37)*
- [x] Required release checks reject failed, missing, zero-case or skipped live tests, with scoped exceptions documented as unsupported/unverified—not counted as passes. — *the preflight fails on zero, failed or ignored tests*
- [ ] User-visible breaking changes have accurate migration notes; correct author attribution in curated release notes comes from verified merged contributions.
- [x] Existing immutable tags and published versions remain untouched by adopting this ADR. — *no tag or published version was touched*

## Acceptance record

Accepted by the repository maintainer (@yeongseon) on 2026-12-22, answering a direct
question to compare each proposed ADR with the current code and then accept it
(#34). Unchecked criteria are still open obligations, not evidence.

Open: migration notes and credits are reviewed per release. The workspace keeps one
shared 0.x version until a release decides otherwise.

## References

[release policy](../RELEASE_POLICY.md), [Cargo version policy #30](https://github.com/cubrid-lab/cubrid-rs/issues/30), [real DB release checks #37](https://github.com/cubrid-lab/cubrid-rs/issues/37)

**Accepting this ADR updates no version number, creates no release and authorizes no publication.**
