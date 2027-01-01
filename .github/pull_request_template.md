<!-- Title: `type: description` or `type(scope): description`, for example
`fix(dsn): reject explicit port 0`. Describe the behavior in plain words. -->

## Summary

<!-- The problem and why it matters, in plain words. For a behavior change, fill in both lines;
otherwise delete them. -->

Before:

After:

## Changes

<!-- What changed, and what you left out on purpose. Name the crates it affects. For a public API,
MSRV, dependency or breaking change, link the maintainer's decision, or say that it is pending, and
add migration notes. -->

-

## Validation

<!-- Results of `cargo test --workspace`, `cargo clippy --workspace -- -D warnings` and
`cargo fmt --all -- --check`, and the checks you did not run and why. For a fix, name the test that
failed before the change, or say why there is none. For protocol, transaction or pool changes, cover
the failure case and add the live result with the CUBRID version. Live tests are `#[ignore]`d, so a
run without `-- --ignored` skips them and is not a live result. See docs/ENGINEERING_INVARIANTS.md. -->

-

## Related issues

<!-- "Closes #N" only for an issue in this repository that this PR completes; otherwise "Refs #N".
If an open PR overlaps, add "Supersedes #N", "Depends on #N" or "Parallel to #N" and the reason. -->

<!-- If an AI agent did material work, say what it did, what a person checked,
and who is accountable. Autonomous agents never take `good first issue` work. -->
AI agent involvement (write "none" if there was none):
