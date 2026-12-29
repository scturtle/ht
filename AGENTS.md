# herdr (personal Core-only fork)

A personal Linux-only fork of Herdr where **`herdr-core` is the only runtime**.
There is no private Herdr server, no federation, no release channel, and no
upstream merge path. This file describes what still matters when changing code.

## Supported environment

Build and run this fork on Linux only. kitty is the only supported outer
terminal for `ht`; do not add compatibility paths for other hosts. The client
requests all keys with associated text from kitty. This is a host policy, not
a pane policy: encode input for each pane's negotiated mode, including plain
shell input when the application requests no keyboard enhancements.

## Runtime shape

- Core owns PTYs, screens and the shared session document. The client owns
  rendering, input translation, focus and presentation preferences.
- `src/client/core/` is the adapter: one `hc connect` relay per client, ordered
  attach per pane, snapshot + surface frames into the original shell UI.
- The original UI in `src/client/shell/` and `src/ui/` is reused unchanged. Do
  not add a second chrome renderer.
- Only enable actions the adapter actually implements (`src/client/core/methods.rs`).
  Check required Core methods (including `terminal.label`) at handshake; the UI
  does not negotiate a separate method list.
- `herdr-app` is the only layout document. Use scoped CAS edits without
  discarding unrelated fields or changing App geometry.
- Wire kinds: DATA=0, CREDIT=1, CLOSE=2, RESIZE=3, FOCUS=4, FACTS=5,
  AUTOMATIC_INPUT=6. Ordered attach sends an authoritative RESIZE before every
  first/replacement paint.
- Geometry policy is `latest`: one PTY has one size, so the last interacting
  client owns a pane's grid and others follow it.
- Killing the relay must never stop Core. Dropping the client leaves holders
  and programs alive.

## Principles

- **State is separated from runtime.** `Model`/`Organization` are pure data,
  testable without PTYs or async.
- **Render is pure.** Composition handles geometry; drawing never mutates state.
- **No god objects.** Keep `client/core` split by concern.
- **Platform code lives in `src/platform/`.** This fork is Linux-only: there is
  no `#[cfg(windows)]` or `#[cfg(target_os = "macos")]` code, and no Windows or
  macOS build. Add platform behavior in `src/platform/linux.rs` or
  `src/platform/unix_common.rs`.

## Multiplicative performance paths

Treat work reachable from view computation, rendering, PTY parsing, detection
and frame fanout as multiplicative: identify the frequency (per byte, event, or
render) and the cardinality (panes, tabs, workspaces) before adding work.

Inside pane-scaled loops: use narrow terminal accessors, never collect
aggregate input state, format snapshots, inspect process trees, or allocate when
one scalar fact is enough. Keep terminal-core lock duration minimal, and preserve
hidden-pane/retained-render early exits.

`just bench-render-scale` profiles fixed geometry at 1 and 15+ panes when a
change widens work in one of these loops.

Use `just bench-pty` to profile the complete client PTY write path, including
lock acquisition and responses, at 256-byte and 16 KiB chunk sizes.

Use `just bench-graphics` to measure PTY input, image collection, host
planning and inline output separately for PNGs, file-backed RGBA updates,
moves, deletion and retained placements. It excludes the outer PTY and SSH.

`just bench-history` measures native stream ingestion, range reads, search
and reflow at 120 columns, plus full pane pixel and grid resizes.
Set `HT_PROFILE_ROWS=100000` for a deep history
(default 10000). These are ignored release tests, not timing assertions.
Use borrowed screen rows for sequential reads; do not resolve history from
the top for every cell or build per-cell owned strings under the pane lock.

## Terminal engine

Both ht and Core use `crates/herdr-vt/` with the native Rust APIs of
`qwertty-term-vt` and `qwertty-term-input`. Upgrade the pinned versions together
and recheck the page ownership and retained pin assumptions in the adapter's
`Send` implementations. Verify changes with the scrollback, dirty-row, keyboard,
copy and graphics tests. Run `just vendor-vt` before direct Cargo commands;
client recipes do this automatically. Keep the VT pin and patch list in
`vendor/qwertty-term-vt.json`, document changes in `vendor/qwertty-term-vt.md`
and run `just test-vt` after patch changes. Never edit Cargo's registry.
Keep image payloads shared through host output. The VT charges both decoded
pixels and any retained PNG against its storage limit.

Use qwertty's native query syntax, terminators and reply timing. Do not add
parallel parsers or patches for unsupported encodings such as raw C1
XTGETTCAP. Core leaves XTGETTCAP replies to the viewer.

The shared `TerminalState` has two roles: `Terminal` (client) and
`CoreTerminal` (PTY owner). Keep host effects and access to image files
role-specific. Core must never consume a viewer's temporary file or shared
memory. Its builder copies the shared crate and stages the same Rust engine
from the manifest and patches, not from the client's generated tree.
Keep both Cargo locks and the Core VT notices in sync. Run `just test-core`
for Core changes. Edit the current checkout directly and reuse the default
build directories rather than creating per-phase copies.

## Testing

```bash
just test     # cargo nextest + architecture contract tests
just check    # fmt + clippy -D warnings + the above
```

Real-TUI gates drive the actual launcher against a private Core/PTY:

```bash
just smoke                    # all smoke gates, serially
just smoke keyboard graphics  # selected gates only
just core-launcher-test
```

Use `just build` for both ht and herdr-core. The default build trees are
`target/client/` and `target/core/`.
`just install` copies standalone executables into `~/.local/bin/`; it never
restarts Core. Use `just clean` for default build outputs, not a blanket
removal of `target/` or `.local/`. Core archives stay in `.local/hc/downloads/`.
`source.json` lists the patches documented in `scripts/core-runtime/README.md`.

Unit tests live next to the code (`#[cfg(test)] mod tests`). New adapter
behavior should be testable with `Model::new(...)` and `Organization` without
PTYs. Use `just test-one <filter>` for a single test.

When testing a new build from inside an existing Herdr session, clear inherited
overrides so the debug binary talks to its own server:

```bash
env -u HERDR_SOCKET_PATH -u HERDR_CLIENT_SOCKET_PATH cargo run -- <command>
```

## Code conventions

- No `unwrap()` in production code; use `tracing` for logging; `#[allow]` only
  with a comment explaining why.
- Don't add dependencies without a reason; check whether an existing one covers
  the need.
- Commit style: lowercase conventional commits, no emojis, no AI co-author
  lines. Do not create tags.

## Repository policy

- Treat the upstream repository `herdrdev/herdr` (currently `origin`) as
  read-only. Never push to it, file issues there, or open pull requests
  targeting it, including pull requests from the personal fork.
- Push only to the personal fork `scturtle/herdr` (currently `scturtle`)
  and only on explicit request. Verify the push URL before pushing; remote
  names alone do not identify the destination.

## Local notes

- Local PRDs and planning notes go under `backlog/` (ignored by git);
  `backlog/prd-archive/` keeps retired planning material.
- The CLI surface is intentionally tiny: `--core`, `--version`, `--default-config`,
  `--help`, and `config …`. There is no agent-facing API or CLI bridge.
