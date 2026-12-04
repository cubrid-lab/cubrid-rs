# Release notes quality

Use this repository's own versioned `docs/releases/vX.Y.Z.md` descriptions as the editorial source. Run `python3 scripts/release_notes_quality.py` and `python3 -m unittest discover -s scripts -p test_release_notes_quality.py -v` before reviewing a candidate.

## Write for users

- Lead with one or two sentences naming a concrete outcome and any required user action. For documentation-only changes, explicitly say runtime behavior is unchanged only when verified.
- Call out upgrade, security, support and migration implications first, especially **per-crate API and dependency versions, minimum Rust toolchain, CAS protocol, async behavior and real database verification**. Never infer compatibility from a green unit test alone.
- Use only applicable, nonempty `###` categories such as Compatibility, Upgrade notes, Features, Bug Fixes, Documentation, CI and Tests. Describe outcomes rather than copying raw commit subjects.
- Combine duplicate descriptions of one change. Include direct implementing PR/commit links and verified human credits inline. An issue reporter is not necessarily the author; verify first-contribution claims separately. Do not label bot-authored work as human.
- Finish with exactly one version-correct Full Changelog link. The first tag may link its commit list. Preserve exact release-version provenance rather than inventing missing versions or silently changing tags.

The offline checker requires a `by @handle` credit at the end of **each change bullet**; a credit elsewhere in the release does not cover unrelated entries. Multiple credited handles are accepted in a byline. `Compatibility` and `Upgrade notes` may contain historical cautions without invented implementation authors; actual changes in these sections still require manual attribution review. The checker cannot identify bots, verify people or prove tag provenance. These remain reviewer responsibilities, including for security warnings.

## Review and publication safeguards

The read-only CI gate checks Markdown structure, summaries, obvious duplicates, raw generated bullets and links. It cannot prove factual correctness, semantics, author identity or GitHub body equality; review these manually against the tagged code and release history.

`sync-release-notes.yml` is **read-only**: it validates the versioned notes and the repair guards but never edits a GitHub Release. Passing it does not grant permission to edit older GitHub Release bodies. A historical body correction is a separately approved, single-tag maintainer operation described in [HISTORICAL_RELEASE_BODY_REPAIRS.md](HISTORICAL_RELEASE_BODY_REPAIRS.md). It retains the tag, title, published date, draft/prerelease status, Latest designation, assets and crates.io artifacts.

Tracked in #49.
