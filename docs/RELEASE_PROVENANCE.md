# Release provenance audit

What was checked about each published release, against its tag. A published
GitHub Release body is changed only through the separately approved process in
[HISTORICAL_RELEASE_BODY_REPAIRS.md](HISTORICAL_RELEASE_BODY_REPAIRS.md).

## v0.1.0 (audited 2026-12-22)

Tag `v0.1.0` is commit `e8495ce3f0a3e37f0a3b17947bf77916e14a7461`. The public body
matched `docs/releases/v0.1.0.md` when audited.

| Claim | Finding |
|:---|:---|
| Protocol, sync and Tokio clients, pool | Present in the tagged source (four crates, version 0.1.0). |
| Prepared statements, DSN parsing | Present, with limits fixed later: parameters were substituted into SQL text and sync `Statement::query` always failed. |
| Configurable isolation | **Not supported by the source.** The tag contains no isolation setting. |
| Tested on CUBRID 10.2, 11.0, 11.2 and 11.4 | **Not substantiated.** The tagged CI matrix lists only 11.2 and 11.0, it set `CUBRID_TEST_DSN`, and no run record for the tag commit is available. |
| Requires Rust 1.70 or later | Declared in the tagged manifest; no job built on it. Not verified. |
| Crates on crates.io | None of `cubrid-protocol`, `cubrid-client`, `cubrid-tokio`, `cubrid-pool` is published. v0.1.0 is a source tag only. |
| Credit: @yeongseon | The history up to the tag has one author. |

The `0.1.0` entry in `CHANGELOG.md` also listed schema reflection; the tagged source
has none (only the unused `SchemaInfo` function code).

**Editorial verdict:** two statements in the original body could not be relied on.

**Correction applied 2026-12-23** (maintainer approved; body only, #113): the
compatibility bullet now states that neither the Rust minimum nor a server version
was verified and that no crate was published, and "configurable isolation" was
removed. Tag, title, dates and assets are unchanged. Public body SHA-256 before
`9cac0211…`, after `2d2a1bdc…`. The findings above describe the original body.
The schema reflection line was removed from the `CHANGELOG.md` entry afterwards
(maintainer requested).
