"""Guards for historical Release body repair; all API effects are mocked (standard library only)."""

from __future__ import annotations

import argparse
import copy
import io
import json
import subprocess
import tempfile
import unittest
from contextlib import redirect_stderr, redirect_stdout
from pathlib import Path
from unittest import mock

import reconcile_historical_release_bodies as MODULE

TAG = "v0.1.0"
RELEASE_ID = 308336131
OTHER_LATEST_ID = 999
REAL_CANONICAL_BODY = MODULE.canonical_body
LATEST = f"repos/{MODULE.REPO}/releases/latest"
TAG_REF = f"repos/{MODULE.REPO}/git/ref/tags/{TAG}"
TAG_OBJECT = {"sha": "e" * 40, "type": "commit"}


def release(body: str = "old") -> dict:
    return {
        "id": RELEASE_ID,
        "tag_name": TAG,
        "name": f"{MODULE.PROJECT} {TAG}",
        "body": body,
        "draft": False,
        "prerelease": False,
        "immutable": False,
        "published_at": "2026-03-16T18:08:31Z",
        "created_at": "2026-03-16T18:07:49Z",
        "updated_at": "2026-11-18T00:00:00Z",
        "target_commitish": "main",
        "assets": [
            {
                "id": 12,
                "name": "original.zip",
                "label": None,
                "size": 55,
                "state": "uploaded",
                "content_type": "application/zip",
            }
        ],
    }


class ReconcileTests(unittest.TestCase):
    def setUp(self) -> None:
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.tmp = Path(directory.name)
        self.patch("source_is_merged", lambda sha: True)
        self.patch("source_head", lambda: "a" * 40)
        self.patch("source_is_clean", lambda: True)
        self.patch("canonical_body", lambda tag: "new")
        self.output = io.StringIO()
        capture = redirect_stdout(self.output)
        capture.__enter__()
        self.addCleanup(capture.__exit__, None, None, None)

    def patch(self, name, value) -> None:
        patcher = mock.patch.object(MODULE, name, value)
        patcher.start()
        self.addCleanup(patcher.stop)

    def args(self, **changes) -> argparse.Namespace:
        options = {
            "tag": TAG,
            "apply": True,
            "approved_body_only": True,
            "exclusive_edit_window": True,
            "source_sha": "a" * 40,
            "expected_release_id": RELEASE_ID,
            "expected_remote_sha256": MODULE.digest("old"),
            "expected_canonical_sha256": MODULE.digest("new"),
            "backup_dir": self.tmp,
        }
        options.update(changes)
        return argparse.Namespace(**options)

    def fake_github(self, latest_ids, tag_objects=None):
        """Mock one apply; latest_ids/tag_objects are returned by successive reads."""
        state = {"body": "old"}
        patches = []
        tags = tag_objects if tag_objects is not None else [TAG_OBJECT, TAG_OBJECT]

        def api(path, body=None):
            if path == LATEST:
                return {"id": latest_ids.pop(0)}
            if path == TAG_REF:
                return {"object": tags.pop(0)}
            if body is not None:
                patches.append(body)
                state["body"] = body["body"]
            return release(state["body"])

        self.patch("api", api)
        return patches

    def test_rejects_non_stable_tag_before_any_api(self) -> None:
        self.patch("canonical_body", lambda tag: self.fail("Invalid tag reached the source"))
        with self.assertRaisesRegex(ValueError, "stable vX"):
            MODULE.run(self.args(tag="v1.17.1-rc.1", apply=False))

    def test_identity_includes_assets_but_excludes_body(self) -> None:
        original = release()
        changed = release("new")
        self.assertEqual(MODULE.identity(original), MODULE.identity(changed))
        changed["assets"][0]["size"] = 56
        self.assertNotEqual(MODULE.identity(original), MODULE.identity(changed))

    def test_refuses_draft_wrong_tag_or_title(self) -> None:
        MODULE.check_public(release(), TAG)
        for change in ({"draft": True}, {"tag_name": "v0.3.0"}, {"name": TAG}):
            with self.assertRaisesRegex(ValueError, "published stable Release"):
                MODULE.check_public({**release(), **change}, TAG)

    def test_backup_cannot_overwrite_and_round_trips(self) -> None:
        path = MODULE.save_backup(release(), TAG, self.tmp)
        self.assertEqual(json.loads(path.read_text(encoding="utf-8")), release())
        with self.assertRaises(FileExistsError):
            MODULE.save_backup(release(), TAG, self.tmp)

    def test_apply_without_explicit_approval_aborts_before_network(self) -> None:
        self.patch("api", lambda *a, **k: self.fail("No API access without approval"))
        for missing in ("approved_body_only", "exclusive_edit_window", "expected_canonical_sha256",
                        "expected_remote_sha256", "source_sha", "backup_dir", "expected_release_id"):
            with self.subTest(missing=missing), self.assertRaisesRegex(ValueError, "apply requires"):
                MODULE.run(self.args(**{missing: None}))

    def test_dirty_or_other_checkout_aborts(self) -> None:
        self.patch("api", lambda *a, **k: self.fail("No API access from an unapproved checkout"))
        self.patch("source_is_clean", lambda: False)
        with self.assertRaisesRegex(ValueError, "clean checkout"):
            MODULE.run(self.args())

    def test_canonical_digest_mismatch_aborts_before_network(self) -> None:
        self.patch("canonical_body", lambda tag: "unreviewed")
        self.patch("api", lambda *a, **k: self.fail("No API access for an unreviewed body"))
        with self.assertRaisesRegex(ValueError, "canonical body differs"):
            MODULE.run(self.args())
        self.assertEqual([], list(self.tmp.iterdir()))

    def test_wrong_release_id_aborts(self) -> None:
        patches = self.fake_github([])
        with self.assertRaisesRegex(ValueError, "Release ID differs"):
            MODULE.run(self.args(expected_release_id=RELEASE_ID + 1))
        self.assertEqual([], patches)

    def test_dry_run_never_writes(self) -> None:
        patches = self.fake_github([])
        MODULE.run(self.args(apply=False))
        self.assertEqual([], patches)
        self.assertIn("Dry-run only", self.output.getvalue())
        self.assertEqual([], list(self.tmp.iterdir()))

    def test_remote_drift_aborts_before_patch(self) -> None:
        requests = []

        def api(path, body=None):
            if path == LATEST:
                return {"id": OTHER_LATEST_ID}
            if path == TAG_REF:
                return {"object": TAG_OBJECT}
            requests.append((path, body))
            return release("old") if len(requests) == 1 else release("other")

        self.patch("api", api)
        with self.assertRaisesRegex(ValueError, "drifted"):
            MODULE.run(self.args())
        self.assertEqual(2, len(requests))
        self.assertTrue(all(payload is None for _, payload in requests))
        self.assertEqual(1, len(list(self.tmp.glob("*-original.json"))))

    def test_patch_changes_body_only_and_reads_back(self) -> None:
        patches = self.fake_github([OTHER_LATEST_ID, OTHER_LATEST_ID])
        MODULE.run(self.args())
        self.assertEqual([{"body": "new", "make_latest": "false"}], patches)
        backup = next(self.tmp.glob("*-original.json"))
        self.assertEqual(release("old"), json.loads(backup.read_text(encoding="utf-8")))

    def test_patching_the_latest_release_does_not_demote_it(self) -> None:
        patches = self.fake_github([RELEASE_ID, RELEASE_ID])
        MODULE.run(self.args())
        self.assertEqual([{"body": "new"}], patches)

    def test_changed_latest_designation_is_reported(self) -> None:
        self.fake_github([OTHER_LATEST_ID, RELEASE_ID])
        with self.assertRaisesRegex(ValueError, "Latest release designation changed"):
            MODULE.run(self.args())

    def test_changed_tag_reference_is_reported(self) -> None:
        self.fake_github([RELEASE_ID, RELEASE_ID], [TAG_OBJECT, {"sha": "f" * 40, "type": "commit"}])
        with self.assertRaisesRegex(ValueError, "Tag reference changed"):
            MODULE.run(self.args())

    def test_metadata_change_after_patch_is_reported(self) -> None:
        count = 0

        def api(path, body=None):
            nonlocal count
            if path == LATEST:
                return {"id": OTHER_LATEST_ID}
            if path == TAG_REF:
                return {"object": TAG_OBJECT}
            count += 1
            response = release("new" if count >= 3 else "old")
            if count == 4:
                response = copy.deepcopy(response)
                response["name"] = "unexpectedly changed"
            return response

        self.patch("api", api)
        with self.assertRaisesRegex(ValueError, "Post-write verification"):
            MODULE.run(self.args())

    def test_drift_to_proposed_body_aborts_apply(self) -> None:
        self.patch("api", lambda path, body=None: release("new"))
        with self.assertRaisesRegex(ValueError, "Published body differs"):
            MODULE.run(self.args())

    def test_unmerged_source_sha_aborts_before_network(self) -> None:
        patches = self.fake_github([])
        self.patch("source_is_merged", lambda sha: False)
        with self.assertRaisesRegex(ValueError, "not contained in origin/main"):
            MODULE.run(self.args())
        self.assertEqual([], patches)

    def test_canonical_body_is_the_versioned_note(self) -> None:
        (self.tmp / "docs" / "releases").mkdir(parents=True)
        (self.tmp / "docs" / "releases" / f"{TAG}.md").write_text("## v0.1.0\n\nBody.\n", encoding="utf-8")
        with mock.patch.object(MODULE, "ROOT", self.tmp):
            self.assertEqual("## v0.1.0\n\nBody.\n", REAL_CANONICAL_BODY(TAG))

    def test_failed_command_stderr_is_printed(self) -> None:
        def fail(parsed):
            raise subprocess.CalledProcessError(1, ["gh"], stderr="HTTP 403: denied")

        self.patch("run", fail)
        error = io.StringIO()
        with redirect_stderr(error), mock.patch("sys.argv", ["reconcile", "--tag", TAG]):
            self.assertEqual(1, MODULE.main())
        self.assertIn("HTTP 403: denied", error.getvalue())


if __name__ == "__main__":
    unittest.main()
