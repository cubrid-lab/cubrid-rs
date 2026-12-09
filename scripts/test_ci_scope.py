"""Run the real ci_scope classifier against real git diffs (standard library only)."""
import os
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

SCRIPT = Path(__file__).with_name("ci_scope.py")


class CiScopeTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.repo = Path(self._tmp.name)
        self.git("init", "-q")
        self.write("README.md", "hi\n")
        self.write("docs/guide.md", "guide\n")
        self.write("docs/logo.png", "png\n")
        self.write("src/lib.rs", "fn main() {}\n")
        self.write("AGENTS.md", "policy\n")
        self.write("CONTRIBUTING.md", "policy\n")
        self.write(".github/workflows/ci.yml", "name: CI\n")
        self.write("crates/a/README.md", "crate\n")
        self.commit("base")
        self.base = self.rev()

    def git(self, *args):
        env = dict(os.environ, GIT_AUTHOR_NAME="t", GIT_AUTHOR_EMAIL="t@e", GIT_COMMITTER_NAME="t", GIT_COMMITTER_EMAIL="t@e")
        return subprocess.run(["git", *args], cwd=self.repo, check=True, capture_output=True, text=True, env=env).stdout

    def write(self, rel, text):
        p = self.repo / rel
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_text(text)

    def commit(self, msg):
        self.git("add", "-A")
        self.git("commit", "-q", "-m", msg)

    def rev(self):
        return self.git("rev-parse", "HEAD").strip()

    def classify(self, base=None, head="HEAD", cwd=None):
        out = subprocess.run(
            [sys.executable, str(SCRIPT), base or self.base, head],
            cwd=cwd or self.repo, check=True, capture_output=True, text=True,
        ).stdout.strip()
        return out

    def test_docs_only_change(self):
        self.write("README.md", "changed\n")
        self.write("docs/guide.md", "changed\n")
        self.write("docs/new.svg", "<svg/>\n")
        self.commit("docs")
        self.assertEqual("docs_only=true", self.classify())

    def test_mixed_docs_and_source(self):
        self.write("README.md", "changed\n")
        self.write("src/lib.rs", "fn other() {}\n")
        self.commit("mixed")
        self.assertEqual("docs_only=false", self.classify())

    def test_policy_markdown_is_not_documentation(self):
        for path in ("AGENTS.md", "CONTRIBUTING.md", "crates/a/README.md", "CHANGELOG.md"):
            with self.subTest(path=path):
                self.git("checkout", "-q", "-B", "t", self.base)
                self.write(path, "edited\n")
                self.commit("policy")
                self.assertEqual("docs_only=false", self.classify())

    def test_workflow_change(self):
        self.write(".github/workflows/ci.yml", "name: changed\n")
        self.commit("ci")
        self.assertEqual("docs_only=false", self.classify())

    def test_delete_of_source_file(self):
        (self.repo / "src/lib.rs").unlink()
        self.commit("delete")
        self.assertEqual("docs_only=false", self.classify())

    def test_delete_of_doc_file_is_docs_only(self):
        (self.repo / "docs/guide.md").unlink()
        self.commit("delete doc")
        self.assertEqual("docs_only=true", self.classify())

    def test_rename_from_source_into_docs(self):
        self.git("mv", "src/lib.rs", "docs/lib.md")
        self.commit("rename")
        self.assertEqual("docs_only=false", self.classify())

    def test_rename_from_docs_into_source(self):
        self.git("mv", "docs/guide.md", "src/guide.md")
        self.commit("rename")
        self.assertEqual("docs_only=false", self.classify())

    def test_empty_diff_runs_full_validation(self):
        self.assertEqual("docs_only=false", self.classify(base="HEAD"))

    def test_unknown_revision_runs_full_validation(self):
        self.assertEqual("docs_only=false", self.classify(base="no-such-rev"))

    def test_path_with_spaces_and_unicode(self):
        self.write("docs/한글 guide.md", "x\n")
        self.commit("unicode")
        self.assertEqual("docs_only=true", self.classify())
        self.write("src/한글 lib.rs", "x\n")
        self.commit("unicode src")
        self.assertEqual("docs_only=false", self.classify())

    def test_traversal_segment_is_not_documentation(self):
        sys.path.insert(0, str(SCRIPT.parent))
        from ci_scope import is_doc_path
        self.assertFalse(is_doc_path("docs/../src/x.md"))


if __name__ == "__main__":
    unittest.main()
