#!/usr/bin/env python3
"""Exercise ht reconnect and automatic Core startup on a private PTY."""
import json
from pathlib import Path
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
            assert hc("server", "restart")["pid"] != serve
            replacement = until(lambda: relays(view) - original, "replacement relay")
            until(lambda: not (original & relays(view)), "dead relay reaped")
            until(lambda: hc("get", address).get("pid") == pid, "same program after restart")
            view.send(b"echo RECONNECT_$(echo INPUT_OK)\r")
            until(lambda: b"RECONNECT_INPUT_OK" in view.read(), "input after reconnect")

            # No hc commands after stop: they could start Core and mask a failed retry.
            assert hc("server", "stop")["stopped"] is True
            until(lambda: relays(view) - replacement, "relay after stop")
            until(socket.exists, "ht starts Core again")
            view.detach()
            print(json.dumps({"survives_core_restart": True, "same_program_pid_after_reconnect": True,
                              "input_after_reconnect": True, "autostart_after_stop": True}))
        finally:
            view.cleanup()
            stop_private_core(env, shared=True)


if __name__ == "__main__":
    main()
