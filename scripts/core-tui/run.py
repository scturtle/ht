#!/usr/bin/env python3
"""Select the isolated runtime without redirecting the TUI\'s standard input."""
import hashlib
import os
from pathlib import Path
import platform
import sys
root = Path(sys.argv[1])
hc = Path(os.environ.get('CORE_TUI_HC', root / 'target/core/bin/herdr-core')).resolve()
home = Path(os.environ.get('CORE_UI_HOME', root / '.local/core-tui/existing')).resolve()
config = os.environ.get('CORE_UI_CONFIG')
env = {k:v for k,v in os.environ.items() if not k.startswith(('HERDR_', 'HC_'))}
if not hc.is_file():
    sys.exit(f'Core missing: {hc}. Build it with just build, or set CORE_TUI_HC to a compatible patched binary.')
# Start and stop select the same private hc session and XDG homes. Leave
# HC_SOCKET unset so hc and ht derive the session socket by the same rule.
session_name = 'trial-' + hashlib.sha1(str(home).encode()).hexdigest()[:12]
env.update(HC_SESSION=session_name,
           XDG_RUNTIME_DIR=str(home / 'run'), XDG_STATE_HOME=str(home / 'state'),
           XDG_CONFIG_HOME=str(home / 'config'))
if sys.argv[2:] == ['--stop']:
    os.execve(hc, [str(hc), 'server', 'stop'], env)
if sys.argv[2:]:
    sys.exit('usage: run.sh [--stop]')
env.update(HERDR_CORE_BIN=str(hc))
# Opt-in replacement identity; never inherit an outer TUI's HERDR_* identity.
if 'CORE_UI_CLIENT_ID' in os.environ:
    env['HERDR_CORE_CLIENT_ID'] = os.environ['CORE_UI_CLIENT_ID']
if config:
    env['HERDR_CONFIG_PATH'] = str(Path(config).resolve())
print(f'Core-backed Herdr TUI; isolated runtime: {home}', flush=True)
if config:
    print(f'UI configuration: {env["HERDR_CONFIG_PATH"]}', flush=True)
else:
    print('Uses your normal Herdr configuration, including custom keybindings.', flush=True)
if config and Path(config).resolve() == (root / 'scripts/core-tui/try-config.toml').resolve():
    print('Trial keys: Ctrl+b or F12 prefix; prefix+p/n switch panes; prefix+q or F10 detach.', flush=True)
else:
    print('An outer Herdr/tmux may capture the same prefix. Optional trial config: scripts/core-tui/try-config.toml', flush=True)
target = f'{platform.machine()}-unknown-linux-musl'
client = root / os.environ.get('CARGO_TARGET_DIR', 'target/client')
os.execve(client / target / 'release/ht',
          ['ht', '--core-home', str(home), '--core-session', session_name], env)
