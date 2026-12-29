#!/usr/bin/env python3
"""Pinned Core build contracts, using tiny local archives and no runtime."""
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import sys
import tarfile
import tempfile
import unittest
from unittest.mock import patch

BUILDER = Path(__file__).resolve().parents[2] / "scripts/core-runtime/build.py"


class SourcePreparationTests(unittest.TestCase):
    def setUp(self):
        self.scratch = tempfile.TemporaryDirectory(prefix="hc-build-contract-", dir="/var/tmp")
        self.addCleanup(self.scratch.cleanup)
        self.root = Path(self.scratch.name)
        self.here = self.root / "scripts/core-runtime"
        self.here.mkdir(parents=True)
        self.builder = self.here / "build.py"
        shutil.copy2(BUILDER, self.builder)
        inputs = self.root / "inputs"
        (inputs / "core/vendor/ghostty").mkdir(parents=True)
        (inputs / "core/README").write_text("old\n")
        (inputs / "core/crates/ghostty-vt").mkdir(parents=True)
        (inputs / "core/crates/ghostty-vt/build.rs").write_text("unused")
        (inputs / "core/crates/herdr-core").mkdir()
        (inputs / "core/crates/herdr-core/THIRD-PARTY-NOTICES").write_text("==== obsolete\n==== musl fixture\n")
        (self.root / "crates/herdr-vt/src").mkdir(parents=True)
        (self.root / "crates/herdr-vt/src/lib.rs").write_text("adapter")
        (self.here / "vt-notices.txt").write_text("native VT\n")
        shutil.copy2(BUILDER.parent.parent / "prepare_qwertty.py", self.here.parent)
        crate = "qwertty-term-vt-1"
        (inputs / crate).mkdir()
        (inputs / crate / "README").write_text("before\n")
        registry = self.root / "cargo/registry/cache/fixture"
        registry.mkdir(parents=True)
        cargo_home = patch.dict(os.environ, CARGO_HOME=str(self.root / "cargo"))
        cargo_home.start()
        self.addCleanup(cargo_home.stop)
        vt_archive = registry / f"{crate}.crate"
        with tarfile.open(vt_archive, "w:gz") as output:
            output.add(inputs / crate, arcname=crate)
        vt_patches = self.root / "vendor/patches/qwertty-term-vt"
        vt_patches.mkdir(parents=True)
        self.vt_patch = vt_patches / "fixture.patch"
        self.vt_patch.write_text("--- a/README\n+++ b/README\n@@ -1 +1 @@\n-before\n+patched\n")
        (self.root / "vendor/qwertty-term-vt.json").write_text(json.dumps({
            "version": "1", "sha256": hashlib.sha256(vt_archive.read_bytes()).hexdigest(),
            "patches": ["fixture.patch"],
        }))
        archive = self.root / "core.tar.gz"
        with tarfile.open(archive, "w:gz") as output:
            output.add(inputs / "core", arcname="core")
        manifest = {"patches": ["fixture.patch"],
                    "core": {"commit": "fixture", "url": archive.as_uri(),
                             "sha256": hashlib.sha256(archive.read_bytes()).hexdigest()}}
        (self.here / "source.json").write_text(json.dumps(manifest))
        patches = self.here / "patches"
        patches.mkdir()
        (patches / "fixture.patch").write_text(
            "--- a/README\n+++ b/README\n@@ -1 +1 @@\n-old\n+new\n"
        )

    def prepare(self):
        return subprocess.run([sys.executable, str(self.builder), "prepare"],
                              capture_output=True, text=True, timeout=15)

    def test_fresh_prepare_stdout_is_only_the_verified_source_path(self):
        prepared = self.prepare()
        self.assertEqual(prepared.returncode, 0, prepared.stderr)
        self.assertEqual(len(prepared.stdout.splitlines()), 1, prepared.stdout)
        source = Path(prepared.stdout.strip())
        self.assertEqual(source.parent, self.root / "target/core/prepared")
        self.assertEqual((source / "README").read_text(), "new\n")
        self.assertIn("patching file", prepared.stderr)
        self.assertFalse((source / "vendor/ghostty").exists())
        self.assertFalse((source / "crates/ghostty-vt").exists())
        self.assertEqual((source / "vendor/qwertty-term-vt/README").read_text(), "patched\n")
        self.assertEqual((source / "crates/herdr-vt/src/lib.rs").read_text(), "adapter")
        self.assertEqual((source / "crates/herdr-core/THIRD-PARTY-NOTICES").read_text(),
                         "native VT\n\n==== musl fixture\n")

    def test_engine_and_adapter_are_both_part_of_the_bundle(self):
        first = self.prepare()
        self.assertEqual(first.returncode, 0, first.stderr)
        self.vt_patch.write_text(self.vt_patch.read_text().replace("+patched", "+different"))
        second = self.prepare()
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertNotEqual(first.stdout, second.stdout)
        self.assertEqual((Path(second.stdout.strip()) / "vendor/qwertty-term-vt/README").read_text(), "different\n")
        (self.root / "crates/herdr-vt/src/lib.rs").write_text("new adapter")
        third = self.prepare()
        self.assertEqual(third.returncode, 0, third.stderr)
        self.assertNotEqual(second.stdout, third.stdout)

    def test_build_publishes_the_musl_artifact_instead_of_a_stale_host_build(self):
        tools = self.root / ".local/toolchain"
        tools.mkdir(parents=True)
        cargo = tools / "cargo"
        cargo.write_text(f"#!{sys.executable}\n" + '''\
import os
from pathlib import Path
import sys

args = sys.argv[1:]
assert args[0] == "build" and "--locked" in args and "--release" in args
assert args[args.index("-p") + 1] == "herdr-core"
assert not (Path.cwd() / "crates/ghostty-vt").exists()
artifacts = Path(os.environ["CARGO_TARGET_DIR"])
target = args[args.index("--target") + 1]
for prefix, payload in [(artifacts, "stale host build"), (artifacts / target, target)]:
    out = prefix / "release/herdr-core"
    out.parent.mkdir(parents=True, exist_ok=True)
    out.write_text(payload)
    out.chmod(0o755)
''')
        cargo.chmod(0o755)
        env = dict(os.environ, PATH=f"{tools}:{os.environ['PATH']}")
        built = subprocess.run([sys.executable, str(self.builder), "build"], env=env,
                               capture_output=True, text=True, timeout=15)
        self.assertEqual(built.returncode, 0, built.stderr)
        output = self.root / "target/core/bin/herdr-core"
        self.assertEqual(built.stdout.strip(), str(output))
        self.assertEqual(output.read_text(), f"{platform.machine()}-unknown-linux-musl")
        self.assertTrue(os.access(output, os.X_OK))

        output.write_text("stable")
        trial = self.root / "trial"
        built = subprocess.run([sys.executable, str(self.builder), "build", "--cache-dir", str(trial)],
                               env=env, capture_output=True, text=True, timeout=15)
        self.assertEqual(built.returncode, 0, built.stderr)
        self.assertEqual(Path(built.stdout.strip()), trial / "bin/herdr-core")
        self.assertEqual((trial / "bin/herdr-core").read_text(), f"{platform.machine()}-unknown-linux-musl")
        self.assertEqual(output.read_text(), "stable")
        self.assertTrue((trial / "downloads").is_dir())

        artifacts = self.root / "target/core/artifacts"
        old = next(artifacts.iterdir())
        (self.root / "crates/herdr-vt/src/lib.rs").write_text("new adapter")
        subprocess.run([sys.executable, self.builder, "build"], env=env, check=True,
                       capture_output=True, timeout=15)
        self.assertFalse(old.exists())
        self.assertEqual(len(list(artifacts.iterdir())), 1)
        self.assertTrue((self.root / "target/core/prepared" / old.name).exists())

    def test_concurrent_prepares_publish_one_verified_bundle(self):
        command = [sys.executable, str(self.builder), "prepare"]
        with subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True) as first:
            second = self.prepare()
            path, error = first.communicate(timeout=15)
            self.assertEqual(first.returncode, 0, error)
        self.assertEqual(second.returncode, 0, second.stderr)
        self.assertEqual(path, second.stdout)
        self.assertEqual((Path(path.strip()) / "README").read_text(), "new\n")

    def test_cached_prepare_is_stable_and_never_discards_edits(self):
        prepared = self.prepare()
        self.assertEqual(prepared.returncode, 0, prepared.stderr)
        source = Path(prepared.stdout.splitlines()[-1])
        again = self.prepare()
        self.assertEqual(again.returncode, 0, again.stderr)
        self.assertEqual(again.stdout.strip(), str(source))
        (source / "README").write_text("local edits\n")
        refused = self.prepare()
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("refusing to discard edits", refused.stderr)
        self.assertEqual((source / "README").read_text(), "local edits\n")

    def test_clean_refuses_edits_then_removes_only_default_build_outputs(self):
        result = self.prepare()
        self.assertEqual(result.returncode, 0, result.stderr)
        source = Path(result.stdout.strip())
        cache = self.root / "target/core"
        binary = cache / "bin/herdr-core"
        binary.parent.mkdir()
        binary.write_text("published")
        (cache / "artifacts").mkdir()
        archive = next((self.root / ".local/hc/downloads").glob("*.tar.gz"))
        trial = self.root / "target/trial"
        trial.mkdir()
        command = [sys.executable, self.builder, "clean"]
        (source / "README").write_text("local edits")
        refused = subprocess.run(command, capture_output=True, text=True, timeout=15)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("refusing to discard edits", refused.stderr)
        self.assertEqual(binary.read_text(), "published")
        self.assertEqual((source / "README").read_text(), "local edits")

        (source / "README").write_text("new\n")
        subprocess.run(command, check=True, timeout=15)
        subprocess.run(command, check=True, timeout=15)
        self.assertFalse(source.exists())
        self.assertFalse(binary.exists())
        self.assertFalse((cache / "artifacts").exists())
        self.assertTrue(archive.exists())
        self.assertTrue(trial.is_dir())

    def test_clean_does_not_follow_target_symlink(self):
        elsewhere = self.root / "external"
        protected = elsewhere / "core/bin"
        protected.mkdir(parents=True)
        (self.root / "target").symlink_to(elsewhere)
        refused = subprocess.run([sys.executable, self.builder, "clean"],
                                 capture_output=True, text=True, timeout=15)
        self.assertNotEqual(refused.returncode, 0)
        self.assertTrue(protected.is_dir())

    def test_upgrading_a_pin_keeps_previous_sources_and_archives(self):
        first = self.prepare()
        self.assertEqual(first.returncode, 0, first.stderr)
        old_source = Path(first.stdout.strip())
        manifest_path = self.here / "source.json"
        manifest = json.loads(manifest_path.read_text())
        old_sha = manifest["core"]["sha256"]
        downloads = self.root / ".local/hc/downloads"
        old_archive = downloads / f"core-{old_sha}.tar.gz"
        old_bytes = old_archive.read_bytes()
        (self.root / "inputs/core/new-file").write_text("new pin\n")
        upgraded = self.root / "core-v2.tar.gz"
        with tarfile.open(upgraded, "w:gz") as output:
            output.add(self.root / "inputs/core", arcname="core")
        new_sha = hashlib.sha256(upgraded.read_bytes()).hexdigest()
        manifest["core"] = {"commit": "fixture-v2", "url": upgraded.as_uri(), "sha256": new_sha}
        manifest_path.write_text(json.dumps(manifest))
        second = self.prepare()
        self.assertEqual(second.returncode, 0, second.stderr)
        new_source = Path(second.stdout.strip())
        self.assertNotEqual(old_source, new_source)
        self.assertEqual((old_source / "README").read_text(), "new\n")
        self.assertEqual((new_source / "new-file").read_text(), "new pin\n")
        self.assertEqual(old_archive.read_bytes(), old_bytes)
        self.assertEqual((downloads / f"core-{new_sha}.tar.gz").read_bytes(), upgraded.read_bytes())

    def test_matching_legacy_archive_is_reused_without_overwriting_it(self):
        downloads = self.root / ".local/hc/downloads"
        downloads.mkdir(parents=True)
        legacy = downloads / "core.tar.gz"
        original = self.root / "core.tar.gz"
        original_bytes = original.read_bytes()
        legacy.write_bytes(original_bytes)
        original.unlink()  # Download would fail; the verified legacy cache must suffice.
        prepared = self.prepare()
        self.assertEqual(prepared.returncode, 0, prepared.stderr)
        self.assertEqual(legacy.read_bytes(), original_bytes)
        sha = hashlib.sha256(original_bytes).hexdigest()
        self.assertEqual((downloads / f"core-{sha}.tar.gz").read_bytes(), original_bytes)

    def test_corrupt_pinned_archive_is_refused_not_overwritten(self):
        prepared = self.prepare()
        self.assertEqual(prepared.returncode, 0, prepared.stderr)
        manifest_path = self.here / "source.json"
        manifest = json.loads(manifest_path.read_text())
        archive = self.root / ".local/hc/downloads" / f"core-{manifest['core']['sha256']}.tar.gz"
        archive.write_bytes(b"corrupt cache")
        # Force a fresh bundle so preparation must read its archives again.
        manifest_path.write_text(manifest_path.read_text() + "\n")
        refused = self.prepare()
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("cached archive changed", refused.stderr)
        self.assertEqual(archive.read_bytes(), b"corrupt cache")


if __name__ == "__main__":
    unittest.main()
