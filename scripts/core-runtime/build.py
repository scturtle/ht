#!/usr/bin/env python3
"""Build pinned local Core sources; never installs or restarts an existing Core."""
import argparse
import fcntl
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
import urllib.request

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE.parent))
import prepare_qwertty as vt

ADAPTER = ROOT / "crates/herdr-vt"
NOTICES = HERE / "vt-notices.txt"


def digest(path):
    result = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            result.update(block)
    return result.hexdigest()


def source_digest(source):
    result = hashlib.sha256()
    for parent, dirs, files in os.walk(source, followlinks=False):
        dirs[:] = sorted(d for d in dirs if d not in {".git", "target"})
        paths = [Path(parent) / name for name in files]
        paths += [Path(parent) / name for name in dirs if (Path(parent) / name).is_symlink()]
        for path in sorted(paths):
            if path.name == ".core-source.json":
                continue
            result.update(path.relative_to(source).as_posix().encode() + b"\0")
            result.update(("link:" + os.readlink(path)).encode() if path.is_symlink() else digest(path).encode())
    return result.hexdigest()


def archive(downloads, name, spec):
    path = downloads / f"{name}-{spec['sha256']}.tar.gz"
    path.parent.mkdir(parents=True, exist_ok=True)
    # Keep previous pins available for rollback; never overwrite their archives.
    # Reuse the old, unkeyed cache only when it matches this exact pin.
    legacy = path.parent / (name + ".tar.gz")
    if not path.exists() and legacy.exists() and digest(legacy) == spec["sha256"]:
        shutil.copy2(legacy, path)
    if not path.exists():
        with tempfile.NamedTemporaryFile(dir=path.parent, prefix=name + "-", delete=False) as stream:
            pending = Path(stream.name)
            try:
                with urllib.request.urlopen(spec["url"], timeout=90) as response:
                    shutil.copyfileobj(response, stream)
                stream.close()
                if digest(pending) != spec["sha256"]:
                    raise RuntimeError(f"download digest mismatch: {name}")
                pending.replace(path)
            finally:
                pending.unlink(missing_ok=True)
    if digest(path) != spec["sha256"]:
        raise RuntimeError(f"cached archive changed: {path}; refusing to overwrite it")
    return path


def unpack(archive_path, destination):
    destination.mkdir()
    with tarfile.open(archive_path) as packed:
        packed.extractall(destination, filter="data")
    entries = list(destination.iterdir())
    if len(entries) != 1 or not entries[0].is_dir():
        raise RuntimeError("expected one source archive root")
    return entries[0]


def replace_vt(core, engine):
    (core / "vendor/ghostty").rmdir()  # Empty submodule in the pinned archive.
    shutil.rmtree(core / "crates/ghostty-vt")
    engine.rename(core / "vendor" / vt.NAME)
    shutil.copytree(ADAPTER, core / "crates/herdr-vt", ignore=shutil.ignore_patterns("target", ".git"))

    # Replace the native-library notices, keeping Core's musl, Rust and Cargo licenses.
    for path in (core / "distribution/notices").glob("*.txt"):
        if path.stem in {"ghostty", "simdutf", "highway", "wuffs", "zig", "uucode", "uucode-unicode", "uucode-utf8"}:
            path.unlink()
    notices = core / "crates/herdr-core/THIRD-PARTY-NOTICES"
    text = notices.read_text()
    notices.write_text(text[:text.index("==== ")] + NOTICES.read_text() + "\n" + text[text.index("==== musl "):])


def prepare(cache, downloads):
    manifest_bytes = (HERE / "source.json").read_bytes()
    manifest = json.loads(manifest_bytes)
    bundle = hashlib.sha256(manifest_bytes)
    patches = [HERE / "patches" / name for name in manifest["patches"]]
    spec, vt_patches, identity = vt.inputs()
    bundle.update(identity.encode())
    bundle.update(source_digest(ADAPTER).encode())
    for path in [Path(__file__), Path(vt.__file__), NOTICES, *patches]:
        bundle.update(digest(path).encode())
    bundle = bundle.hexdigest()
    builds = cache / "prepared"
    builds.mkdir(parents=True, exist_ok=True)
    source = builds / bundle[:20]
    stamp = source / ".core-source.json"
    if source.exists():
        saved = json.loads(stamp.read_text())
        if saved["bundle_sha256"] != bundle or saved["source_sha256"] != source_digest(source):
            raise RuntimeError(f"generated sources changed: {source}; refusing to discard edits")
        return source
    archive_path = archive(downloads, "core", manifest["core"])
    with tempfile.TemporaryDirectory(dir=builds, prefix="prepare-") as scratch:
        scratch = Path(scratch)
        core = unpack(archive_path, scratch / "core-archive")
        replace_vt(core, vt.stage(scratch, spec, vt_patches))
        for patch in patches:
            subprocess.run(
                ["patch", "--batch", "--forward", "--fuzz=0", "--no-backup-if-mismatch", "-p1", "-i", str(patch)],
                cwd=core,
                check=True,
                stdout=sys.stderr,
            )
        stamp_data = {"bundle_sha256": bundle, "source_sha256": source_digest(core),
                      "core": manifest["core"]["commit"], "vt_sha256": identity}
        (core / ".core-source.json").write_text(json.dumps(stamp_data, indent=2) + "\n")
        core.rename(source)
    return source


def clean(cache):
    # Prepared sources may have been edited for an experiment. Check all
    # stamps before removing anything and never clean a caller-supplied path.
    prepared = cache / "prepared"
    for source in prepared.glob("*"):
        stamp = source / ".core-source.json"
        if (source.is_symlink() or not stamp.is_file()
                or json.loads(stamp.read_text())["source_sha256"] != source_digest(source)):
            raise RuntimeError(f"refusing to discard edits or unknown files: {source}")
    for name in ("prepared", "artifacts", "bin"):
        path = cache / name
        if path.exists():
            shutil.rmtree(path)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("prepare", "build", "test", "clean"))
    parser.add_argument("--debug", action="store_true", help="build an unoptimized Core (default: release)")
    parser.add_argument("--cache-dir", type=Path,
                        help="isolate downloads, prepared sources, artifacts and bin/herdr-core")
    args = parser.parse_args()
    cache = ROOT / "target/core"
    downloads = ROOT / ".local/hc/downloads"
    if args.cache_dir:
        if args.action == "clean":
            parser.error("clean only operates on the default build tree")
        cache = args.cache_dir.resolve()
        downloads = cache / "downloads"
    if args.action == "clean":
        if cache.parent.is_symlink() or cache.is_symlink():
            parser.error("refusing to clean through a symlink")
        if not cache.exists():
            return
    cache.mkdir(parents=True, exist_ok=True)
    # One active Cargo tree. Hold the lock through publication so a different
    # bundle cannot evict the artifacts of a build or test still in progress.
    with (cache / "build.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if args.action == "clean":
            clean(cache)
            return
        source = prepare(cache, downloads)
        if args.action == "prepare":
            print(source)
            return
        run_cargo(args, cache, source)


def run_cargo(args, cache, source):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("HC_", "HERDR_"))}
    artifacts = cache / "artifacts" / source.name
    if not args.cache_dir:
        for previous in artifacts.parent.glob("[0-9a-f]" * 20):
            if previous != artifacts and (source.parent / previous.name / ".core-source.json").is_file():
                shutil.rmtree(previous)
    env["CARGO_TARGET_DIR"] = str(artifacts)
    target = f"{platform.machine()}-unknown-linux-musl"
    command = ["cargo", args.action, "--locked", "--target", target]
    if args.action == "build":
        command += ["-p", "herdr-core"]
        if not args.debug:
            command += ["--release"]
    subprocess.run(command, cwd=source, env=env, check=True)
    if source_digest(source) != json.loads((source / ".core-source.json").read_text())["source_sha256"]:
        raise RuntimeError("build/test modified pinned sources; inspect before reuse")
    if args.action == "build":
        profile = "debug" if args.debug else "release"
        output = cache / "bin" / "herdr-core"
        output.parent.mkdir(parents=True, exist_ok=True)
        fd, pending = tempfile.mkstemp(prefix=output.name + "-", dir=output.parent)
        os.close(fd)
        pending = Path(pending)
        try:
            shutil.copy2(artifacts / target / profile / output.name, pending)
            pending.replace(output)  # Never expose a partial or failed build.
        finally:
            pending.unlink(missing_ok=True)
        print(output)


if __name__ == "__main__":
    main()
