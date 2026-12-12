"""Offline checks for scripts/parity.sh. The stand-in programs read synthetic files only."""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


@unittest.skipUnless(shutil.which("rsync") and shutil.which("perl"), "parity requires rsync and perl")
class Parity(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.home = self.root / "test home"
        self.home.mkdir()
        self.program = self.root / "stand in"
        self.program.write_text("""#!/bin/sh
cd "$FREEHAND_HOME" || exit 10
find . -print | sort
printf '[%s]\\n' "$@"
""")
        self.program.chmod(0o700)

    def compare(self, other=None):
        script = Path(__file__).resolve().parents[1] / "scripts" / "parity.sh"
        return subprocess.run(
            ["bash", str(script), str(self.home)], text=True, capture_output=True, timeout=30,
            env=dict(HOME=str(self.root), TMPDIR=str(self.root), PATH=os.environ["PATH"],
                     FREEHAND_PY_BIN=str(self.program), FREEHAND_RS_BIN=str(other or self.program)),
        )

    def test_empty_home(self):
        comparison = self.compare()
        self.assertEqual(comparison.returncode, 0, comparison)
        self.assertEqual(comparison.stdout.count("0 of 0 the same"), 2)

    def test_only_session_and_trace_files_are_copied_and_names_are_literal(self):
        session_id = "one [example] *"
        session = self.home / "sessions" / session_id
        session.mkdir(parents=True)
        (session / "log").mkdir()
        (session / "log" / "journal.jsonl").touch()
        (self.home / "trace").mkdir()
        (self.home / "trace" / "requests.jsonl").touch()
        (self.home / "unrelated").touch()
        (session / "link").symlink_to(self.home / "unrelated")
        (session / "auth.json").touch()
        (self.home / "auth.lock").touch()
        comparison = self.compare()
        self.assertEqual(comparison.returncode, 0, comparison)
        self.assertEqual(comparison.stdout.count("1 of 1 the same"), 2)
        output, = self.root.glob("fh-parity.*")
        self.assertFalse((output / "snapshot").exists())
        self.assertFalse((output / "run").exists())
        listing = (output / "py/list.txt").read_text()
        self.assertIn("[--limit]\n[1]", listing)
        self.assertIn("log/journal.jsonl", listing)
        self.assertIn("trace/requests.jsonl", listing)
        for omitted in ["auth.json", "auth.lock", "unrelated", "link"]:
            self.assertNotIn(omitted, listing)
        for kind, suffix in [("export", ".md"), ("verify", ".txt")]:
            report = output / "rs" / kind / (session_id + suffix)
            self.assertIn(f"[--]\n[{session_id}]", report.read_text())

    def test_a_difference_in_exit_status_is_reported(self):
        (self.home / "sessions" / "sid").mkdir(parents=True)
        other = self.root / "other"
        other.write_text(self.program.read_text() + 'if [ "$1" = trace ]; then exit 1; fi\n')
        other.chmod(0o700)
        comparison = self.compare(other)
        self.assertEqual(comparison.returncode, 1, comparison)
        self.assertIn("export: 1 of 1 the same", comparison.stdout)
        self.assertIn("verify: 0 of 1 the same", comparison.stdout)
