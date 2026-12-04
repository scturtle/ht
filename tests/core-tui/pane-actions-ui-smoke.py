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
os.write(1, ("EDITOR_HISTORY 中文\\r\\n" + "filler\\r\\n" * 40 + f"PANE_READY:{os.getpid()}").encode())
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
        env.update(VISUAL=f"{shlex.quote(str(editor))} --test-editor", EDITOR="false",
                   TMPDIR=scratch, HERDR_CORE_CLIENT_ID="pane-actions-smoke")
        Path(env["HERDR_CONFIG_PATH"]).write_text(
            f'[terminal]\ndefault_shell = "{source}"\n[keys]\ndetach = "f10"\nlast_pane = "f9"\n'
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
            UI.until(lambda: locate("PANE_READY"), "first mouse-reporting pane")
            first, = hc("ls")["terminals"]
            first_address = first["address"]
            first_ready = f'PANE_READY:{hc("get", first_address)["pid"]}'
            viewer.send(b"\x01c")
            address = UI.until(
                lambda: next((pane["address"] for pane in hc("ls")["terminals"]
                              if pane["address"] != first_address), None),
                "second pane address",
            )
            pid = hc("get", address)["pid"]
            origin_ready = f"PANE_READY:{pid}"
            x, y = UI.until(lambda: locate(origin_ready), "second pane receives focus")
            click(2, x, y)
            expected = f"\x1b[<2;{x};{y}M\x1b[<2;{x};{y}m".encode()
            mouse_log = home / "mouse"
            UI.until(lambda: mouse_log.exists() and expected in mouse_log.read_bytes(),
                     "right-click press and release at the source PTY")
            assert not locate("Close pane"), "a pane-content click must not open a menu"

            for close_with_menu in (False, True):
                viewer.send(b"\x01e")
                UI.until(lambda: locate("EDITOR_READY"), "editor opened by prefix+e")
                assert "EDITOR_HISTORY 中文" in (home / "captured").read_text()
                snapshot = Path((home / "editor-path").read_text().strip())
                assert snapshot.is_file() and snapshot.stat().st_mode & 0o777 == 0o600

                if close_with_menu:
                    x, y = UI.until(lambda: locate("Scrollback"), "new Scrollback tab")
                    click(2, x, y)
                    x, y = UI.until(lambda: locate("Close pane"), "Close pane in the tab-bar menu")
                    click(0, x, y)
                else:
                    viewer.send(b"\r")  # Finish the editor normally.

                UI.until(lambda: not snapshot.exists(), "editor snapshot cleaned up")
                UI.until(lambda: locate(origin_ready), "focus returns to the exact source pane")
                assert not locate("Scrollback"), "finished editor tab must disappear"
                assert hc("get", address)["pid"] == pid

            viewer.send(b"\x01c")
            third = UI.until(
                lambda: next((pane["address"] for pane in hc("ls")["terminals"]
                              if pane["address"] not in (first_address, address)), None),
                "third regular pane address",
            )
            third_pid = hc("get", third)["pid"]
            third_ready = f"PANE_READY:{third_pid}"
            UI.until(lambda: locate(third_ready), "third regular pane focused")
            viewer.detach()
            viewer = UI.Viewer(env)
            UI.until(lambda: locate(third_ready), "restore active pane on reattach")
            viewer.send(b"\x01x")
            UI.until(lambda: locate(origin_ready), "regular pane close uses persisted history")

            viewer.send(b"\x1b[20~")  # F9: last_pane
            UI.until(lambda: locate(first_ready), "last_pane skips the closed tab")
            viewer.send(b"\x1b[20~")
            UI.until(lambda: locate(origin_ready), "last_pane toggles back")
            assert hc("get", address)["pid"] == pid

            viewer.detach()
            print("Mouse input, scrollback exit, pane close and reattach focus history passed")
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
