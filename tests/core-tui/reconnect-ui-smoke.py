#!/usr/bin/env python3
"""Exercise ht reconnect and automatic Core startup on a private PTY."""
import json
from pathlib import Path
import shlex
import subprocess
import tempfile

from harness import HC, Viewer, isolated_env, private_socket, stop_private_core, until


def relays(view):
    children = subprocess.run(["pgrep", "-P", str(view.pid)], capture_output=True, text=True)
    result = set()
    for pid in children.stdout.split():
        try:
            args = Path(f"/proc/{pid}/cmdline").read_bytes().split(b"\0")
        except OSError:
            continue
        if b"connect" in args and Path(args[0].decode()) == HC:
            result.add(pid)
    return result


def main():
    with tempfile.TemporaryDirectory(prefix="hc-reconnect-ui-", dir="/var/tmp") as scratch:
        home = Path(scratch)
        env = isolated_env(home, home / "core")
        # Both ht and hc restart must use the same state directory and session.
        env["HC_SESSION"] = "default"
        socket = private_socket(env, shared=True)
        Path(env["HERDR_CONFIG_PATH"]).write_text('[keys]\ndetach = "f10"\n')

        def hc(*args):
            return json.loads(subprocess.check_output([str(HC), "--json", *args], env=env, timeout=20))

        # Hold the replacement relay inside hello until ht has actually handled
        # a host resize. A timer alone races with reconnect on fast machines.
        pause = home / "pause"
        wrapper = home / "delayed-connect"
        wrapper.write_text(f'''#!/bin/sh
if test -e "$HOME/pause"; then
    touch "$HOME/connecting"
    while test -e "$HOME/pause"; do sleep 0.02; done
fi
exec {shlex.quote(str(HC))} "$@"
''')
        wrapper.chmod(0o700)
        env["HERDR_CORE_BIN"] = str(wrapper)
        view = Viewer(env, shared=True)
        try:
            until(lambda: b"\x1b[?2026l" in view.read(), "ht starts Core and paints the empty layout")
            view.send(b"\x01c")
            terminal = until(lambda: hc("ls")["terminals"], "first pane")[0]
            address = terminal["address"]
            pid = hc("get", address)["pid"]
            serve = hc("server", "status")["pid"]
            original = until(lambda: relays(view), "initial relay")
            view.send(b"echo RECONNECT_$(echo READY)\r")
            until(lambda: b"RECONNECT_READY" in view.read(), "initial shell output")

            # Restart preserves programs. Only the Core and relay should change.
            pause.touch()
            assert hc("server", "restart")["pid"] != serve
            until((home / "connecting").exists, "blocked replacement relay")
            view.send(b'touch "$HOME/should-not-run"\r')
            for cols, rows in [(92, 25), (81, 23)]:
                view.resize(cols, rows)
                start = view.resizes[-1][0]
                until(lambda: b"\x1b[?1004h" in view.read()[start:], "resize handled during outage")
            pause.unlink()
            replacement = until(lambda: relays(view) - original, "replacement relay")
            until(lambda: not (original & relays(view)), "dead relay reaped")
            until(lambda: (t := hc("get", address)) and (t.get("pid"), t["cols"], t["rows"]) == (pid, 81, 22),
                  "same program at latest size before new input")
            until(lambda: b"RECONNECT_READY" in view.read()[start:], "reconnected shell is painted")
            view.send(b"echo RECONNECT_$(echo INPUT_OK)\r")
            until(lambda: b"RECONNECT_INPUT_OK" in view.read(), "input after reconnect")
            assert not (home / "should-not-run").exists(), "input typed during recovery was replayed"

            # No hc commands after stop: they could start Core and mask a failed retry.
            assert hc("server", "stop")["stopped"] is True
            until(lambda: relays(view) - replacement, "relay after stop")
            until(socket.exists, "ht starts Core again")
            view.detach()
            print(json.dumps({"survives_core_restart": True, "same_program_pid_after_reconnect": True,
                              "latest_resize_restored": True, "outage_input_discarded": True,
                              "input_after_reconnect": True, "autostart_after_stop": True}))
        finally:
            pause.unlink(missing_ok=True)
            view.cleanup()
            stop_private_core(env, shared=True)


if __name__ == "__main__":
    main()
