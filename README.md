# ht

A personal, Linux-only fork of [Herdr](https://github.com/herdrdev/herdr), using
**herdr-core as its only runtime** and reusing the original terminal UI.

**Supported environment: kitty on Linux.** Run `ht` in the kitty terminal
emulator. This restriction is on the outer terminal, not the programs in your
panes: ordinary shells and TUIs do not need to implement the Kitty keyboard
protocol.

- Workspaces, tabs, split panes, keyboard and mouse controls.
- Multiple clients share running programs while keeping independent focus.
- The last interacting client controls a pane's size; other clients follow it.
- Detaching leaves programs running. When the last interactive viewer leaves,
  the PTY keeps its grid and pixel size until another viewer takes control.
- Copy, search and local diagnostics are built in.

## Build

A working installation needs **two binaries**, built independently. The build
recipes target static musl on the host architecture (`x86_64` or `aarch64`),
so neither binary requires glibc at runtime.

| Component | Terminal role | Output |
|---|---|---|
| Client (`ht`) | `herdr_vt::Terminal` | `target/<arch>-unknown-linux-musl/release/ht` |
| Core (`hc`) | `herdr_vt::CoreTerminal` | `.local/hc/bin/herdr-core` |

### 1. Prepare dependencies

Install Rust 1.100.0 with clippy and rustfmt through
[rustup](https://rustup.rs/) (`rust-toolchain.toml` pins the channel) and
`just`, which drives every build recipe, plus `cargo-nextest` for `just test`,
with `cargo install` into `~/.local/bin` kept on `PATH`. From the repository
root, add the musl standard library for the pinned toolchain:

```sh
rustup target add "$(uname -m)-unknown-linux-musl"
```

### 2. Prepare the Rust terminal engine

Both binaries use [herdr-vt](crates/herdr-vt/) and the same pinned
[qwertty-term](https://github.com/joshka/qwertty-term) VT and input crates.
They share code, not live state: Core still sends VT bytes to each viewer.
Neither build requires Zig, bindgen or libclang.
Python 3 and GNU patch are required. The client recipes run `just vendor-vt`;
run it yourself before using Cargo directly. It verifies the crate from Cargo's
cache or crates.io and applies the [local patches](vendor/qwertty-term-vt.md)
under `.local/qwertty-term-vt`, never in the registry. The
[Core builder](scripts/core-runtime/README.md) stages the same sources
independently inside its verified bundle.

Kitty uploads share immutable buffers through the client. Validated PNGs are
forwarded unchanged when smaller than their pixels and within the storage limit.
No producer file needs to remain available after upload.

### 3. Build the client and Core

```sh
just build        # client: build ht with Cargo
just build-core   # Core: fetch, patch, build and atomically publish herdr-core
```

When invoking Cargo directly for the client, pass
`--target "$(uname -m)-unknown-linux-musl"` to select the same target.

### 4. Install (optional)

`just install` builds both components and symlinks `ht` and `herdr-core` into
`~/.local/bin`.

### Working directories

Keep `.local/core-tui/` (trial runtime home and personal config). Core rebuilds
`.local/hc/` on demand. Client Cargo outputs stay in `target/`.

## Run

```sh
HERDR_CORE_BIN="$PWD/.local/hc/bin/herdr-core" \
  "./target/$(uname -m)-unknown-linux-musl/release/ht"
```

With both binaries on `PATH` (via `just install`), launch with `ht`. It
connects to the default Core or starts it if needed. The iOS App and `ht`
can connect in either order: point the App at the same Linux user and Core
endpoint (normally `$XDG_RUNTIME_DIR/herdr-core/default.sock`). Both use the
`herdr-app` layout document. In an empty layout, press `Ctrl+a` then `c` to
open the first shared tab.

Set `HC_SOCKET` to select a specific socket. Both launch and reconnect use
`hc connect`, which can start Core if needed. Detach all `ht` clients before
running `hc server stop` so they don't start it again.

When a kept pane loses its program, Core 0.1.23 can restore the program's
session via OSC 7577 if the program registered a resume command (as Pi does);
otherwise it opens a shell.

### Core state and runtime directories

- `XDG_STATE_HOME` defaults to `~/.local/state`; Core stores each session under
  `$XDG_STATE_HOME/herdr-core/<session>/`. If several machines share a home
  directory, use a distinct state home on each host (for example,
  `XDG_STATE_HOME="$HOME/.local/state/$(hostname -s)"`) so their sessions do not
  share state.
- Core sockets normally live under `/run/user/<uid>/herdr-core/` on Linux.
  Set `XDG_RUNTIME_DIR` to a private, host-local directory other than
  `/run/user/<uid>` to put the sockets under `$XDG_RUNTIME_DIR/herdr-core/` and
  start Core and its holders without systemd user services. This does not
  guarantee they will survive logout.

## Configuration

Edit `~/.config/herdr/config.toml` (or `HERDR_CONFIG_PATH`).

## License

[Apache License 2.0](LICENSE). Based on Herdr by its original contributors.
