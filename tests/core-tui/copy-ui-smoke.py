#!/usr/bin/env python3
"""Exercise default-entry Core copy-mode through the real TUI in a private PTY.

This is a focused gate, NOT the whole Core-only migration acceptance suite.
Native desktop clipboard access is disabled; OSC 52 is captured, not executed.
No default Core/Herdr session, home, config, systemd unit or user clipboard is used.
"""
import base64
import json
import os
from pathlib import Path
import re
import subprocess
import tempfile

import harness as UI

ORACLE = Path(os.environ.get(
    "CORE_UI_ORACLE", Path(__file__).parent / "target/debug/screen-oracle"
)).resolve()


def main():
    with tempfile.TemporaryDirectory(prefix="hc-copy-ui-", dir="/var/tmp") as scratch:
        project = Path(scratch) / "project"
        project.mkdir()
        os.chdir(project)
        home = Path(scratch)
        core = home / "core"
        env = UI.isolated_env(home, core)
        env.update(
            HOME=str(home), SHELL="/bin/bash", TERM="xterm-256color",
            CORE_TUI_HOME=str(core), HERDR_CORE_BIN=str(UI.HC), HERDR_CORE_CLIENT_ID="copy-smoke",
            HC_SESSION="gate-" + __import__("hashlib").sha1(str(core).encode()).hexdigest()[:12],
            XDG_RUNTIME_DIR=str(core / "run"), XDG_STATE_HOME=str(home / "state"),
            XDG_CONFIG_HOME=str(home / "config"),
            HERDR_CONFIG_PATH=str(home / "config.toml"),
            HERDR_SOCKET_PATH=str(home / "forbidden-old.sock"),
            HERDR_CLIENT_SOCKET_PATH=str(home / "forbidden-client.sock"),
        )
        (home / "config.toml").write_text('''[keys]
detach = "f10"

[advanced]
scrollback_limit_lines = 1000
''')
        UI.configure_bash_prompt(home, core, "copy$ ")
        if not ORACLE.is_file():
            raise RuntimeError("screen-oracle missing; run just smoke copy")
        viewer = None

        def hc(*args):
            result = subprocess.run(
                [str(UI.HC), "--json", *args], env=env, capture_output=True,
                text=True, timeout=15, check=True,
            )
            return json.loads(result.stdout)

        def screen():
            return subprocess.run(
                [str(ORACLE), "100", "28"], input=viewer.read(), capture_output=True,
                timeout=5, check=True,
            ).stdout.decode(errors="replace")

        def copied():
            return [
                base64.b64decode(match)
                for match in re.findall(rb"\x1b\]52;c;([^\x07\x1b]*)(?:\x07|\x1b\\)", viewer.read())
            ]

        try:
            viewer = UI.Viewer(env)
            UI.until(lambda: "copy$" in screen(), "default Core TUI")
            address = hc("ls")["terminals"][0]["address"]
            pid = hc("get", address)["pid"]
            viewer.send(b"stty -echo; printf 'ECHO_DISABLED\\n'\r")
            UI.until(lambda: "ECHO_DISABLED" in screen(), "quiet test shell")
            payload = (
                "\\033[2J\\033[3J\\033[Halpha needle one\\nA中文B\\nbeta needle two\\n\\nend marker\\n"
                + "".join(f"history filler {i}\\n" for i in range(80)) + "COPY_READY\\n"
            )
            viewer.send(f"printf '{payload}'\r".encode())
            UI.until(lambda: "COPY_READY" in screen(), "known retained terminal text")
            viewer.send(b"\x01[")  # Default Ctrl+A prefix then [.
            UI.until(
                lambda: re.search(r"\+\s+COPY\s+J/K \^e/\^y scroll\s+H/M/L jump\s+z center",
                                  screen().splitlines()[-1]),
                "copy-mode hints sit after the new-tab button",
            )
            viewer.send(b"/needle")
            UI.until(
                lambda: re.search(r"\+\s+COPY\s+/needle.*enter search  esc cancel",
                                  screen().splitlines()[-1]),
                "copy search prompt and hints sit after the new-tab button",
            )
            viewer.send(b"\r")
            UI.until(lambda: "1/2" in screen(), "endpoint-backed search result")
            UI.until(lambda: "alpha needle one" in screen(), "search scrolls into retained history")
            viewer.send(b"y")
            UI.until(lambda: b"needle" in copied(), "search-match copy over captured OSC 52")
            assert "unexpected" not in screen(), "pane.scroll must return pane info, not a generic acknowledgement"
            viewer.send(b"\x01[")
            UI.until(lambda: " COPY " in screen(), "copy-mode reentry")
            # The existing shell queues async word motions before the copy.
            viewer.send(b"g0vwey")
            UI.until(lambda: b"alpha needle" in copied(), "word motion + selection + copy pipeline")
            assert "unexpected" not in screen(), "scrollback/copy must not raise an endpoint result error"
            viewer.send(b"\x01[g0jlvly")
            UI.until(lambda: "中文".encode() in copied(), "one l steps over a wide glyph in history")
            viewer.send(b"\x01[g0j$\x1b[Dv\x1b[D\x1b[Dy")
            UI.until(lambda: "A中文".encode() in copied(), "left arrows skip wide trailing cells")
            viewer.send(b"printf 'COPY_EXIT_%s\\n' OK\r")
            UI.until(lambda: "COPY_EXIT_OK" in screen(), "copy-mode exits to terminal input")
            # Pause the producer between bursts so each checkpoint is deterministic.
            viewer.send(
                b"printf 'LIVE_ENTRY_READY\n'; "
                b"while [ ! -e emit ]; do sleep 0.05; done; "
                b"for ((i=0;i<40;i++)); do printf 'live update %s\n' \"$i\"; done; "
                b"printf 'LIVE_BEFORE_ENTER\n'; : > emitted; "
                b"while [ ! -e resume ]; do sleep 0.05; done; "
                b"for ((i=0;i<40;i++)); do printf 'resumed update %s\n' \"$i\"; done; "
                b"printf 'LIVE_AFTER_ENTER\n'\r"
            )
            UI.until(lambda: "LIVE_ENTRY_READY" in screen(), "producer ready at the live tail")
            viewer.send(b"\x1b[<64;10;10M" * 4)
            UI.until(lambda: "LIVE_ENTRY_READY" not in screen(), "wheel scrolls away from the live tail")
            viewer.send(b"\x01[")
            UI.until(lambda: " COPY " in screen(), "enter copy mode from an already scrolled viewport")
            viewer.send(b"\x1b[5~" * 2)
            UI.until(lambda: "history filler 10 " in screen(), "Page Up shows older scrollback")
            (project / "emit").touch()
            UI.until(lambda: (project / "emitted").exists(), "new output arrives during copy mode")
            assert "LIVE_BEFORE_ENTER" not in screen(), "copy viewport stays in scrollback"
            viewer.send(b"\r")
            UI.until(lambda: "LIVE_BEFORE_ENTER" in screen(), "Enter returns to the latest output")
            assert " COPY " not in screen(), "Enter exits copy mode"
            (project / "resume").touch()
            UI.until(lambda: "LIVE_AFTER_ENTER" in screen(), "viewport follows output again after Enter")

            for name, key in [("q", b"q"), ("Esc", b"\x1b")]:
                viewer.send(b"\x1b[<64;10;10M" * 4)
                UI.until(lambda: "LIVE_AFTER_ENTER" not in screen(), f"scroll away before testing {name}")
                viewer.send(b"\x01[")
                UI.until(lambda: " COPY " in screen(), f"enter copy mode before testing {name}")
                viewer.send(key)
                UI.until(lambda: "LIVE_AFTER_ENTER" in screen(), f"{name} returns to the latest output")
                assert " COPY " not in screen(), f"{name} exits copy mode"

            # Enter at the live tail, let more than a page pass, then pin history
            # while another burst crosses the scrollback pruning threshold.
            viewer.send(
                b"for ((i=0;i<5000;i++)); do "
                b"if ((i==1200 || i==1275)); then "
                b"while [ ! -e burst-$i ]; do sleep 0.02; done; fi; "
                b"printf 'stream_%04d\\n' \"$i\"; done; : > stream-done\r"
            )
            UI.until(lambda: "stream_1199" in screen(), "initial stream")
            viewer.send(b"\x01[")
            UI.until(lambda: " COPY " in screen(), "copy while following the live tail")
            (project / "burst-1200").touch()
            UI.until(lambda: "stream_1274" in screen(), "live tail advances in copy mode")
            viewer.send(b"\x1b[5~")
            UI.until(lambda: "stream_1274" not in screen(), "pin the previous page")

            def first_stream_row():
                return int(re.search(r"stream_(\d+)", screen()).group(1))

            top = first_stream_row()
            (project / "burst-1275").touch()
            UI.until(lambda: (project / "stream-done").exists(), "history grows while paged up")
            for step in range(1, 6):
                viewer.send(b"j")
                UI.until(lambda: first_stream_row() == top + step, f"j advances one row: {step}")
            # This row would be long gone under the configured 1000-row limit.
            viewer.send(b"HVy")
            expected = f"stream_{top + 5:04d}".encode()
            UI.until(lambda: any(expected in data for data in copied()), "copy before pruning")
            UI.until(lambda: "stream_4999" in screen(), "return to the stream tail")
            viewer.send(b"\x01[g")
            UI.until(lambda: "stream_4999" not in screen(), "oldest retained page after exit")
            assert first_stream_row() > top + 5, "copy exit must restore the configured limit"
            # Re-enter in the same input batch as exit. H must see the live
            # top, not the oldest retained row we are currently looking at.
            viewer.send(b"q\x01[HVy")
            UI.until(lambda: "stream_4999" in screen(), "leave the retained page")
            expected = f"stream_{first_stream_row():04d}".encode()
            UI.until(lambda: any(expected in data for data in copied()), "copy from fresh reentry")

            assert hc("get", address)["pid"] == pid
            assert not (home / "forbidden-old.sock").exists()
            assert not (home / "forbidden-client.sock").exists()
            viewer.detach()
            print(json.dumps({
                "default_entry": True, "real_tui_copy_mode": True,
                "search_match_copy": True, "word_selection_pipeline": True,
                "wide_character_motion": True, "scrollback_endpoint_result": True,
                "exit_restores_terminal_input": True, "exit_follows_live_output": True,
                "streaming_copy_single_row_steps": True, "copy_retention_until_exit": True,
                "same_program_pid": True,
                "clipboard": "captured OSC52 only", "no_old_sockets": True,
                "full_migration_acceptance": False,
            }))
        except Exception:
            if viewer is not None:
                print("TUI screen:", screen())
                print("Copied payloads:", copied())
            raise
        finally:
            if viewer is not None:
                viewer.cleanup()
            socket = Path(env["XDG_RUNTIME_DIR"]) / "herdr-core" / f"{env['HC_SESSION']}.sock"
            if socket.exists():
                UI.stop_private_core(env)


if __name__ == "__main__":
    main()
