"""Check local packaging with tiny stand-in apps and no mounts, signing identities or real builds."""

import hashlib
import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


@unittest.skipUnless(shutil.which("shasum"), "local images require shasum")
class LocalImage(unittest.TestCase):
    def setUp(self):
        sandbox = tempfile.TemporaryDirectory()
        self.addCleanup(sandbox.cleanup)
        self.root = Path(sandbox.name) / "test checkout"
        scripts = self.root / "scripts"
        scripts.mkdir(parents=True)
        for script in ("release-lib.sh", "local-dmg.sh"):
            shutil.copy(Path(__file__).resolve().parents[1] / "scripts" / script, scripts)
        (self.root / "Cargo.toml").write_text('[package]\nversion = "0.1.5-r1"\n')
        self.out = self.root / "dist"
        self.image = self.out / "freehand-rust-0.1.5-r1-local-arm64.dmg"
        self.bin = self.root / "bin"
        self.bin.mkdir()

        def command(path, body):
            path.write_text("#!/bin/sh\nset -eu\n" + body + "\n")
            path.chmod(0o700)

        command(scripts / "check-app.sh", 'test -d "$1"')
        command(self.bin / "uname", 'if [ "$1" = -m ]; then echo arm64; else echo Darwin; fi')
        command(self.bin / "ditto", 'cp -R "$1" "$2"')
        command(self.bin / "dwarfdump", 'echo "UUID: $(cat "$2") (arm64) $2"')
        command(self.bin / "hdiutil", """
if [ "$1" = verify ]; then
    test -s "$3" && test -z "${FAIL_VERIFY:-}"
    exit
fi
while [ "$1" != -srcfolder ]; do shift; done
test "$(readlink "$2/Applications")" = /Applications
test -d "$2/Freehand Rust.app" && test -d "$2/Freehand Workbench.app"
for output in "$@"; do :; done
echo image > "$output"
""")
        native = self.root / "build/Freehand Rust.app/Contents/MacOS/freehand"
        shell = self.root / "build/workbench/mac-arm64/Freehand Workbench.app"
        self.bundled = shell / "Contents/Resources/freehand/freehand"
        for exe in native, self.bundled:
            exe.parent.mkdir(parents=True)
            exe.write_text("same")

    def package(self, **env):
        result = subprocess.run([self.root / "scripts/local-dmg.sh"], cwd=self.bin, capture_output=True,
                                env=dict(PATH=f"{self.bin}:/usr/bin:/bin", **env), timeout=20)
        self.assertFalse(list(self.out.glob(".local-dmg.*")))
        return result

    def test_image_and_checksum_are_replaced_only_after_verification(self):
        result = self.package()
        self.assertEqual(result.returncode, 0, result.stderr)
        checksum = self.out / (self.image.name + ".sha256")
        digest = hashlib.sha256(self.image.read_bytes()).hexdigest()
        self.assertEqual(checksum.read_text(), f"{digest}  {self.image.name}\n")
        self.image.write_text("previous")
        checksum.write_text("previous sum")
        self.assertNotEqual(self.package(FAIL_VERIFY="1").returncode, 0)
        self.assertEqual(self.image.read_text(), "previous")
        self.assertEqual(checksum.read_text(), "previous sum")

    def test_different_rust_builds_cannot_be_paired(self):
        self.bundled.write_text("older")
        result = self.package()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(b"different Rust builds", result.stderr)
        self.assertFalse(self.image.exists())
