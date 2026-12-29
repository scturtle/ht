#!/usr/bin/env python3
"""Install into a private HOME using fake builds, never the user's PATH."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

INSTALL = Path(__file__).resolve().parents[1] / "scripts/install.py"


class InstallTests(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory(dir="/var/tmp")
        self.addCleanup(scratch.cleanup)
        self.home = Path(scratch.name)
        self.dest = self.home / ".local/bin"
        self.build = self.home / "target"
        self.build.mkdir()
        for name in ("ht", "herdr-core"):
            (self.build / name).write_text(f'#!/bin/sh\ntest "$1" = --version || exit 1\necho {name}\n')

    def install(self):
        return subprocess.run([sys.executable, INSTALL, self.build / "ht", self.build / "herdr-core"],
                              env=dict(os.environ, HOME=str(self.home)), capture_output=True, text=True)

    def test_replaces_links_not_their_targets_and_survives_clean(self):
        self.dest.mkdir(parents=True)
        old = self.home / "old"
        old.write_text("old build")
        for name in ("ht", "herdr-core"):
            (self.dest / name).symlink_to(old)
        (self.dest / "hc").symlink_to("herdr-core")
        result = self.install()
        self.assertEqual(result.returncode, 0, result.stderr)
        shutil.rmtree(self.build)
        self.assertEqual(old.read_text(), "old build")
        self.assertEqual(os.readlink(self.dest / "hc"), "herdr-core")
        for name in ("ht", "herdr-core"):
            binary = self.dest / name
            self.assertFalse(binary.is_symlink())
            self.assertEqual(binary.stat().st_mode & 0o777, 0o755)
            self.assertEqual(subprocess.check_output([binary, "--version"], text=True).strip(), name)

    def test_failed_second_binary_preserves_both_installed_files(self):
        self.assertEqual(self.install().returncode, 0)
        self.assertEqual(os.readlink(self.dest / "hc"), "herdr-core")
        before = {p: p.lstat() for p in self.dest.iterdir()}
        (self.build / "herdr-core").write_text("#!/bin/sh\nexit 1\n")
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual(before, {p: p.lstat() for p in self.dest.iterdir()})

    def test_unrelated_hc_is_not_overwritten(self):
        self.dest.mkdir(parents=True)
        (self.dest / "hc").write_text("other tool")
        self.assertNotEqual(self.install().returncode, 0)
        self.assertEqual((self.dest / "hc").read_text(), "other tool")
        self.assertFalse((self.dest / "ht").exists())


if __name__ == "__main__":
    unittest.main()
