# Release provenance audit

What was checked about each published release, against its tag. A published
GitHub Release body is changed only through the separately approved process in
[HISTORICAL_RELEASE_BODY_REPAIRS.md](HISTORICAL_RELEASE_BODY_REPAIRS.md).

## v0.1.0 (audited 2026-12-22)

Tag `v0.1.0` is commit `e8495ce3f0a3e37f0a3b17947bf77916e14a7461`. The public body
matched `docs/releases/v0.1.0.md` when last compared.

| Claim | Finding |
|:---|:---|
| Protocol, sync and Tokio clients, pool | Present in the tagged source (four crates, version 0.1.0). |
| Prepared statements, DSN parsing | Present, with limits fixed later: parameters were substituted into SQL text and sync `Statement::query` always failed. |
| Configurable isolation | **Not supported by the source.** The tag contains no isolation setting. |
| Tested on CUBRID 10.2, 11.0, 11.2 and 11.4 | **Not substantiated.** The tagged CI matrix lists only 11.2 and 11.0, it set `CUBRID_TEST_DSN`, and no run record for the tag commit is available. |
| Requires Rust 1.70 or later | Declared in the tagged manifest; no job built on it. Not verified. |
| Crates on crates.io | None of `cubrid-protocol`, `cubrid-client`, `cubrid-tokio`, `cubrid-pool` is published. v0.1.0 is a source tag only. |
| Credit: @yeongseon | The history up to the tag has one author. |

The `0.1.0` entry in `CHANGELOG.md` also lists schema reflection; the tagged source
has none.

**Editorial verdict:** readable, but two statements should not be relied on.

**Proposed correction (not applied):** replace the compatibility bullet with
"Declares Rust 1.70; neither the minimum toolchain nor a CUBRID server version was
verified for this tag. Crates were not published to crates.io.", and drop
"configurable isolation, " from the first feature bullet.
