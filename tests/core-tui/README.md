# Core-backed TUI integration tests

These tests drive the real default Herdr client in `src/client/core/`,
`src/client/shell/` and `src/ui/`; this directory contains no alternative TUI.

The launcher and user instructions are in
[`scripts/core-tui/`](../../scripts/core-tui/README.md).
Pinned Core sources and patch documentation are in
[`scripts/core-runtime/`](../../scripts/core-runtime/README.md).

Run from the repository root:

```sh
just smoke                # all smoke gates, serially
just smoke keyboard copy  # selected gates only
just core-launcher-test
```

`just smoke organization` also checks direct pane selection in wide and narrow
clients sharing the same tab: the device-local focus changes without modifying
the shared layout or restarting either program.

`just smoke app-layout` starts `ht` with its default socket and layout selectors
in a private runtime, with an App-format fixture writer and real Core PTYs.
It checks both startup orders and that the App fixture can read the layout
and the first shell created by `ht`. Reattaching reclaims an old exited tab
without disturbing the surviving program. It also checks Tab creation, rename and keyboard/mouse reorder, Space creation,
rename and close, Tab number vs Pane cycling, independent focus, and that
scoped edits preserve unrelated PTYs and plugin data.
It does not launch the desktop GUI or a native mobile app.

Add new gates as `<name>-ui-smoke.py`; the runner discovers them automatically and
returns a nonzero status if any gate fails. The compatibility alias `existing-ui-smoke.py`
is not a separate gate.

The smoke recipe builds Herdr, the pinned Core, and the test-only `screen-oracle`.
Its isolated Cargo package depends only on `vt100` and `serde_json`; it decodes
captured PTY output, including host resize boundaries. It owns no application
PTY, Core connection or runtime state.

The Unix tests use private HOME/config/runtime/socket/PTY directories and clean
up only their own processes. Desktop clipboard access is disabled; OSC 52 is
captured instead.

The client requests `resize_notifications: true` in `terminal.attach` and checks
that the response confirms both resize notifications and automatic input.
An authoritative RESIZE precedes the first paint and every replacement paint.
Without a paint-completion marker, the client cannot distinguish replay bytes
from live bytes and does not wait for replay to finish before sending input.
Unit tests in `src/client/core` cover the frame contract.

`terminal-restore-ui-smoke.py` checks real TUI handoff to an outer shell on a
private PTY that never answers color queries. SIGTERM during a blocked Core
handshake must leave the tty untouched; during the first raw-mode probe it must
restore the tty. SIGINT/SIGTERM/SIGHUP, Ctrl+D closing the last pane, and
detach without Kitty keyboard reports must exit without a handoff query.
Explicit detach after Kitty reports uses a status query after disabling input
reporting, with a one-second deadline. The gate covers a missing reply and a
late `d` release followed by a split status reply and shell input in one write.
It checks that the tty settings are restored, input
reporting and the alternate screen are off, and the first shell command is
preserved. It also checks that colors are queried only at startup and on
manual config reload.

`kitty-exit-ui-smoke.py` is the separate **actual Kitty + SSH** gate. Run
`just smoke kitty-exit`; it requires Kitty/kitten, Xvfb, libX11/libXtst and
OpenSSH server/client. `CORE_TUI_KITTY`, `CORE_TUI_KITTEN` and `CORE_TUI_XVFB`
override executable paths. It creates its own virtual X display and loopback
SSH listener/keys, never connects to the user's display, SSH service or Core.
A TCP proxy adds 300ms each way by default (600ms RTT;
`CORE_TUI_SSH_DELAY_SECONDS` overrides the per-direction delay). Twelve Ctrl+D
exits (`CORE_TUI_KITTY_EXIT_RUNS`) vary early/normal timing and continuous motion,
wheel or both. Each run checks the exit code and restored tty settings. A
post-exit raw receiver records later input for 1.5 seconds without flushing;
for last-pane exit this capture is diagnostic. A final `Ctrl+A d` detach holds
`d` for 150 ms to separate press and release and requires an empty capture.
Owned processes/Core are stopped
in `finally`; logs and captures stay in the printed `/var/tmp/ht-kitty-*`
directory. This is loopback SSH under controlled latency.

`reconnect-ui-smoke.py` checks that after `server restart` the TUI replaces its
relay, restores the screen at the latest host size and delivers fresh input to
that same program, without replaying input typed during recovery. It then
stops the private Core and checks that the TUI starts it again without help
from another client.

`network-ui-smoke.py` kills the only viewer's relay on a delayed, fragmented
link. The same program must accept new input after a same-size reconnect
without receiving even a transient SIGWINCH during the gap.

`program-resume-ui-smoke.py` launches a foreground OSC 7577 fixture from a pane
created by `ht`. It stops the private Core, relaunches `ht`, and checks that the
same pane restores the program's working directory, exact arguments and input.
The fixture needs no actual agent, credentials or network. Core disables OSC 7577
under root, so this gate needs an ordinary user.

`graphics-ui-smoke.py` is the Kitty graphics gate: the host terminal must receive
the image transmission and its placement, a metadata-only update must not delete
the image, and the same image is never re-transmitted. Its host PTY reports cell
pixels (8x16), because a host that reports none has no measurable placement and
images are correctly skipped.

`icat-ui-smoke.py` adds the real application's prerequisite: `TIOCGWINSZ`
must report the pane's pixel dimensions, and ordinary `kitten icat` (without
`--use-window-size`) must exit successfully and emit an upload and placement.
Run `just smoke icat`; requires kitten (`CORE_TUI_KITTEN` overrides its path).
For a specific image, run `python3 tests/core-tui/icat-ui-smoke.py --image /path/to/image.png`.
Like the graphics gate it uses only a private Core and a pixel-aware host PTY.

`multiclient-ui-smoke.py` is the gate for the `latest` geometry policy: clients
that disagree on a pane's size converge on the last interacting client's grid,
the other side follows without misparsing and can reclaim by focusing the pane.
The retired paint/cells fixtures were removed; the recipes above are the current gates.

`existing-ui-smoke.py` supplies the shared PTY driver. Its old milestone main
function is historical and is not a current gate; use the recipes above.
