# Correcting historical cubrid-rs GitHub Release descriptions

This is a **review-gated manual body-only procedure** for an already published
stable GitHub Release. It neither creates/releases a version nor publishes
crates to crates.io. It is not a release workflow and does not edit a tag,
title, publication date, draft/prerelease status, Latest designation or
attached asset. No GitHub Actions job holds write access for this purpose.

The canonical body is the exact content of `docs/releases/<tag>.md`.

## Read-only inspection

1. Verify the requested tag's **actual tagged code** and the commits reachable
   from the tag. Validate all feature, compatibility, attribution and
   first-contribution claims in the edited note. Automated or agent
   co-authors are not human contributors.
2. Finish the versioned `docs/releases/<tag>.md` PR with final-head CI and a
   **genuinely independent review**; record its approved `main` commit SHA.
3. Use a clean checkout at that exact reviewed `main` SHA and authenticate
   the GitHub CLI with access to read the existing Release.
4. From repository root, run:

   ```sh
   python3 scripts/reconcile_historical_release_bodies.py --tag v0.1.0
   ```

   This displays the release ID, current public/canonical SHA-256 digests and
   a unified diff. Review Release identity, original body, assets and hashes.

## Separately approved body-only write

An authorized maintainer must establish a **documented exclusive editing
window** (no other GitHub UI/API/Actions editor of that Release) and an
independently approved body-only publication before running the following.
GitHub's Release PATCH does *not* offer atomic compare-and-swap: the
`--exclusive-edit-window` flag is an operational attestation, not a lock.

```sh
git fetch origin
python3 scripts/reconcile_historical_release_bodies.py \
  --tag v0.1.0 --apply --approved-body-only --exclusive-edit-window \
  --source-sha <approved-40-character-main-SHA> \
  --expected-release-id <confirmed-existing-release-id> \
  --expected-remote-sha256 <dry-run-public-body-sha256> \
  --expected-canonical-sha256 <reviewed-canonical-sha256> \
  --backup-dir <durable-backup-directory-outside-the-checkout>
```

The tool refuses an unexpected source HEAD, dirty checkout, an approved SHA
not contained in `origin/main`, absent Release, wrong tag, title or release
ID, draft/prerelease, missing approval/digests/backup, unexpected canonical
content or a drifting public body/metadata/assets.
Before any PATCH it writes and fsyncs the original JSON backup without
overwriting an existing file, verifies that it round-trips, and GETs the
public Release again. The PATCH sends **only the body**. GitHub documents
`make_latest` as defaulting to true on update, so when the target is not the
current Latest release the PATCH also sends `make_latest: "false"`. A final
GET verifies the new body and all unchanged identity and asset fields, and
separate reads verify that the Latest release and the tag reference are the
same as before the write.

Stop and investigate upon any failure. Do not retry blindly after a partial
write or a failed post-write check. This script does not independently prove
content truth or identity attribution.

**A source PR merge is not a public Release update.** Close version-specific
tracking only after guarded publication and remote readback verification.
