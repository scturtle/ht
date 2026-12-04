#!/usr/bin/env python3
"""Real TUI coverage for pane mouse input, scrollback editor, and tab-bar Close."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

import harness as UI

ORACLE = Path(os.environ.get(
    "CORE_UI_ORACLE", Path(__file__).parent / "target/debug/screen-oracle"
)).resolve()


def main():
    with tempfile.TemporaryDirectory(prefix="hc-pane-actions-", dir="/var/tmp") as scratch:
        home = Path(scratch)
        env = UI.isolated_env(home, home / "core")
        source = home / "source"
        source.write_text(f"#!{sys.executable}\n" + '''import os
from pathlib import Path
import tty

tty.setraw(0)
os.write(1, b"\\x1b[?1002h\\x1b[?1006h")
os.write(1, ("EDITOR_HISTORY 中文\\r\\n" + "filler\\r\\n" * 40 + "PANE_READY").encode())
with (Path.home() / "mouse").open("ab", buffering=0) as received:
    while data := os.read(0, 4096):
        received.write(data)
''')
        source.chmod(0o700)
        editor = home / "editor"
        editor.write_text('''#!/bin/sh
set -eu
[ "$1" = --test-editor ]
cp -- "$2" "$HOME/captured"
printf '%s\\n' "$2" > "$HOME/editor-path"
printf 'EDITOR_READY\\n'
read -r unused
''')
        editor.chmod(0o700)
        env.update(VISUAL=f"{shlex.quote(str(editor))} --test-editor", EDITOR="false", TMPDIR=scratch)
        Path(env["HERDR_CONFIG_PATH"]).write_text(
            f'[terminal]\ndefault_shell = "{source}"\n[keys]\ndetach = "f10"\n'
        )
        viewer = None

        def screen():
            return subprocess.run(
                [str(ORACLE), "100", "28"], input=viewer.read(), capture_output=True,
                timeout=5, check=True,
            ).stdout.decode().splitlines()

        def locate(label):
            return next(((line.index(label) + 1, row)
                         for row, line in enumerate(screen(), 1) if label in line), None)

        def hc(*args):
            return json.loads(subprocess.run(
                [str(UI.HC), "--json", *args], env=env, capture_output=True,
                timeout=15, check=True,
            ).stdout)

        def click(button, x, y):
            viewer.send(f"\x1b[<{button};{x};{y}M\x1b[<{button};{x};{y}m".encode())

        try:
            viewer = UI.Viewer(env)
            x, y = UI.until(lambda: locate("PANE_READY"), "mouse-reporting source pane")
            pane, = hc("ls")["terminals"]
            address = pane["address"]
            pid = hc("get", address)["pid"]
            click(2, x, y)
            expected = f"\x1b[<2;{x};{y}M\x1b[<2;{x};{y}m".encode()
            mouse_log = home / "mouse"
            UI.until(lambda: mouse_log.exists() and expected in mouse_log.read_bytes(),
                     "right-click press and release at the source PTY")
            assert not locate("Close pane"), "a pane-content click must not open a menu"

            viewer.send(b"\x01e")
            UI.until(lambda: locate("EDITOR_READY"), "editor opened by prefix+e")
            assert "EDITOR_HISTORY 中文" in (home / "captured").read_text()
            snapshot = Path((home / "editor-path").read_text().strip())
            assert snapshot.is_file() and snapshot.stat().st_mode & 0o777 == 0o600

            x, y = UI.until(lambda: locate("Scrollback"), "new Scrollback tab")
            click(2, x, y)
            x, y = UI.until(lambda: locate("Close pane"), "Close pane in the tab-bar menu")
            click(0, x, y)
            UI.until(lambda: not snapshot.exists(), "editor snapshot cleaned up on close")
            UI.until(lambda: locate("PANE_READY"), "back at source pane")
            assert hc("get", address)["pid"] == pid
            viewer.detach()
            print("Pane right-click passthrough, Core scrollback export and editor tab close passed")
        except Exception:
            if viewer is not None:
                print("\n".join(screen()))
            raise
        finally:
            if viewer is not None:
                viewer.cleanup()
            UI.stop_private_core(env)


if __name__ == "__main__":
    main()
