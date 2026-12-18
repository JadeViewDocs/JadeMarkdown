import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("changelog.py").resolve()


class ChangelogTest(unittest.TestCase):
    def test_tags_and_visible_changes(self):
        with tempfile.TemporaryDirectory() as temp:
            def git(*args):
                return subprocess.check_output(["git", "-C", temp, *args], stderr=subprocess.STDOUT,
                                               env={**os.environ, "GIT_CONFIG_NOSYSTEM": "1"})
            git("init")
            git("config", "user.name", "Test")
            git("config", "user.email", "test@example.invalid")
            git("commit", "--allow-empty", "-m", "feat: excluded baseline")
            git("tag", "v1.0.0")
            git("commit", "--allow-empty", "-m", "feat(renderer): text selection")
            git("tag", "v1.1.0-rc1")
            git("commit", "--allow-empty", "-m", "chore: internal")
            git("commit", "--allow-empty", "-m", "chore: internal", "-m", "Changelog: code copy")
            git("commit", "--allow-empty", "-m", "fix: noisy fix", "-m", "Changelog: skip")
            git("tag", "v1.1.0")
            output = Path(temp) / "CHANGELOG.md"
            command = [sys.executable, str(SCRIPT), "--version", "v1.1.0", "--output", str(output)]
            subprocess.run(command, cwd=temp, check=True)
            contents = output.read_text(encoding="utf-8")
            for expected in ("v1.0.0", "text selection", "code copy"):
                self.assertIn(expected, contents)
            for unwanted in ("excluded baseline", "v1.1.0-rc1", "noisy fix", "internal"):
                self.assertNotIn(unwanted, contents)
            failed = subprocess.run(command + ["--ref", "HEAD~1"], cwd=temp, capture_output=True)
            self.assertNotEqual(failed.returncode, 0)


if __name__ == "__main__":
    unittest.main()
