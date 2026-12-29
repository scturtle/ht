#!/usr/bin/env python3
"""Stage the pinned, patched Rust VT dependency without editing Cargo's registry."""
import fcntl
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
NAME = "qwertty-term-vt"
DEST = ROOT / ".local" / NAME
PATCHES = ROOT / "vendor/patches" / NAME


def archive(crate, digest):
    home = Path(os.environ.get("CARGO_HOME", Path.home() / ".cargo"))
    cache = home / "registry/cache"
    cached = next(cache.glob(f"*/{crate}.crate"), None)
    if cached:
        data = cached.read_bytes()
    else:
        url = f"https://static.crates.io/crates/{NAME}/{crate}.crate"
        with urllib.request.urlopen(url, timeout=90) as response:
            data = response.read()
    if hashlib.sha256(data).hexdigest() != digest:
        raise SystemExit(f"checksum mismatch for {crate}.crate")
    return io.BytesIO(data)


def inputs():
    manifest = (ROOT / f"vendor/{NAME}.json").read_bytes()
    spec = json.loads(manifest)
    if sorted(spec["patches"]) != sorted(p.name for p in PATCHES.glob("*.patch")):
        raise SystemExit(f"patch inventory differs from vendor/{NAME}.json")
    patches = [(PATCHES / name).read_bytes() for name in spec["patches"]]
    identity = hashlib.sha256(manifest)
    for patch in patches:
        identity.update(hashlib.sha256(patch).digest())
    return spec, patches, identity.hexdigest()


def stage(work, spec, patches):
    crate = f"{NAME}-{spec['version']}"
    with tarfile.open(fileobj=archive(crate, spec["sha256"])) as packed:
        packed.extractall(work, filter="data")
    source = Path(work) / crate
    for patch in patches:
        subprocess.run(
            ["patch", "--batch", "--forward", "--fuzz=0", "--no-backup-if-mismatch", "-p1"],
            cwd=source, input=patch, check=True, stdout=sys.stderr,
        )
    return source


def prepare():
    spec, patches, identity = inputs()
    stamp = DEST / ".herdr-source"
    if stamp.is_file() and stamp.read_text() == identity:
        return
    with tempfile.TemporaryDirectory(dir=DEST.parent, prefix="vt-") as work:
        source = stage(work, spec, patches)
        (source / stamp.name).write_text(identity)
        if DEST.exists():
            if not stamp.is_file():
                raise SystemExit(f"refusing to replace unmanaged directory: {DEST}")
            DEST.rename(Path(work) / "previous")
        source.rename(DEST)


if __name__ == "__main__":
    DEST.parent.mkdir(exist_ok=True)
    with (DEST.parent / f"{NAME}.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        prepare()
