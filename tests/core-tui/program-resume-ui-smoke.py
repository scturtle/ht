#!/usr/bin/env python3
"""An ht-created pane resumes a foreground OSC 7577 program after Core stop."""
import json
import os
from pathlib import Path
import shlex
import subprocess
import sys
import tempfile

import harness as H


# Use a real foreground process but no agent, credentials, or network. The
# authenticated report uses the same protocol as Pi's session reporter.
REPORTER = r'''
import base64
import hashlib
import os
from pathlib import Path
import sys
import time

mode, cwd, arg = sys.argv[1:]
assert arg == "two words", sys.argv
assert os.environ["OSC7577_TOKEN"]
if mode == "arm":
    def encode(word):
        return base64.b64encode(word.encode()).decode()

    argv = ",".join(map(encode, ("resume-fixture", "resumed", cwd, arg)))
    body = f"pid={os.getpid()}:time={int(time.time())}:argv={argv}:cwd={encode(cwd)}"
    mac = hashlib.sha256(f"{body}:{os.environ['OSC7577_TOKEN']}".encode()).hexdigest()
    print(f"\x1b]7577;{body}:mac={mac}\x1b\\PROGRAM_RESUME_ARMED", flush=True)
else:
    assert mode == "resumed" and Path.cwd() == Path(cwd), (mode, Path.cwd())
    print("PROGRAM_RESUME_RESTORED", flush=True)

for line in sys.stdin:
    if mode == "resumed":
        print(f"RESUME_INPUT_{line.strip()}", flush=True)
'''


def run(home):
    core = home / "c"
    env = H.isolated_env(home, core)
    env.update(XDG_STATE_HOME=str(core / "state"), XDG_CONFIG_HOME=str(core / "config"))
    H.configure_bash_prompt(home, core, "resume$ ")
    (home / "config.toml").write_text('[keys]\ndetach = "f10"\n')
    work = home / "work space"
    work.mkdir()
    program = home / "resume-fixture"
    program.write_text(f"#!{sys.executable}\n{REPORTER}")
    program.chmod(0o700)
    env["PATH"] = f"{home}:{env['PATH']}"
    socket = H.private_socket(env)

    def hc(*args):
        return json.loads(subprocess.run(
            [str(H.HC), "--json", *args], env=dict(env, HC_SOCKET=str(socket)),
            capture_output=True, text=True, timeout=10, check=True,
        ).stdout)

    def shows(marker):
        try:
            H.until(lambda: marker in viewer.read(), marker.decode())
        except AssertionError as error:
            raise AssertionError(f"{error}; terminal tail={viewer.output[-600:]!r}") from error

    viewer = None
    try:
        viewer = H.Viewer(env)
        shows(b"resume$")
        initial, = hc("ls")["terminals"]
        address, pid = initial["address"], hc("get", initial["address"])["pid"]
        # Keep the shell as the pane leader, as when starting Pi at a prompt.
        viewer.send((shlex.join([str(program), "arm", str(work), "two words"]) + "\r").encode())
        shows(b"PROGRAM_RESUME_ARMED")
        assert b"\x1b]7577;" not in viewer.output, "resume report reached the host terminal"
        viewer.detach()

        H.stop_private_core(env)
        assert not socket.exists()
        # Starting ht again starts this Core. The saved pane should run the
        # fixture with its original arguments and reported working directory.
        viewer = H.Viewer(env)
        shows(b"PROGRAM_RESUME_RESTORED")
        restored, = hc("ls")["terminals"]
        assert restored["address"] == address, restored
        record = hc("get", address)
        assert record["pid"] != pid and record["cwd"] == str(work), record
        viewer.send(b"works\r")
        shows(b"RESUME_INPUT_works")
        print(json.dumps(dict(osc_7577=True, same_pane=True, restored_cwd_and_argv=True,
                              interactive_after_core_stop=True)))
    finally:
        try:
            if viewer is not None:
                viewer.cleanup()
        finally:
            H.stop_private_core(env)


if __name__ == "__main__":
    if os.geteuid() == 0:
        print("Skipping: Core disables OSC 7577 for root")
    else:
        with tempfile.TemporaryDirectory(prefix="ht-resume-", dir="/var/tmp") as scratch:
            run(Path(scratch))
