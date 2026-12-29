#!/usr/bin/env python3
"""Install standalone binaries without following old links or restarting Core."""
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile


def install(client, core):
    dest = Path.home() / ".local/bin"
    dest.mkdir(parents=True, exist_ok=True)
    alias = dest / "hc"
    if os.path.lexists(alias) and not (alias.is_symlink() and alias.resolve() == (dest / "herdr-core").resolve()):
        sys.exit(f"refusing to replace unrelated {alias}; move it before installing")

    # Stage both on the destination filesystem before publishing either one.
    # rename replaces the directory entry, not a link's target or a running ELF.
    with tempfile.TemporaryDirectory(dir=dest, prefix=".herdr-") as tmp:
        stage = Path(tmp)
        for name, source in (("ht", client), ("herdr-core", core)):
            target = dest / name
            if not target.is_symlink() and target.exists() and not target.is_file():
                sys.exit(f"refusing to replace {target}")
            binary = stage / name
            shutil.copyfile(source, binary)
            binary.chmod(0o755)
            subprocess.run([binary, "--version"], check=True)
        (stage / "hc").symlink_to("herdr-core")
        for name in ("herdr-core", "ht", "hc"):
            (stage / name).replace(dest / name)
    print(f"Installed ht, herdr-core and hc -> herdr-core in {dest}")


if __name__ == "__main__":
    install(*sys.argv[1:])
