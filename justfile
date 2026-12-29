# herdr task runner (personal Core-only Linux build)

python := "python3"
musl_target := arch() + "-unknown-linux-musl"
ht_release := justfile_directory() / "target" / musl_target / "release/ht"

# Unit and contract tests (needs cargo-nextest, see README)
test: vendor-vt
    {{python}} tests/core-tui/test-harness.py
    cargo nextest run --locked --target {{musl_target}} --no-tests fail --status-level fail --final-status-level fail --failure-output final --success-output never
    just arch-test

# Enforce deterministic UI hot-path architecture boundaries
arch-test:
    {{python}} -m unittest scripts.test_ui_hot_path_architecture

# Run one nextest filter, e.g. `just test-one only_agent_state_changes`
test-one filter: vendor-vt
    cargo nextest run --locked --target {{musl_target}} --no-tests fail "{{filter}}" --status-level fail --final-status-level fail --failure-output final --success-output never

# Materialize Cargo's single patched VT dependency before calling Cargo directly.
vendor-vt:
    {{python}} scripts/prepare_qwertty.py

# Test upstream's own engine suite against the local patches.
test-vt: vendor-vt
    cargo test --locked --manifest-path .local/qwertty-term-vt/Cargo.toml --lib

# Build the pinned local Core; never installs and never restarts a running Core.
build-core:
    {{python}} scripts/core-runtime/build.py build

# Core build contracts and the pinned Core's own test suite
test-core:
    {{python}} tests/core-runtime/test-build.py
    {{python}} scripts/core-runtime/build.py test

# Build the test-only ANSI oracle (no production dependency).
oracle:
    cargo build --locked --manifest-path tests/core-tui/Cargo.toml --bin screen-oracle

# Run all private Core/TUI smoke gates, or only the named cases (e.g. smoke keyboard copy).
[unix]
[positional-arguments]
smoke *cases: build build-core oracle
    CORE_TUI_HC="$PWD/.local/hc/bin/herdr-core" {{python}} tests/core-tui/smoke.py "$@"

# The launcher script must retain the caller's stdin and never retarget its Core.
[unix]
core-launcher-test:
    {{python}} tests/core-tui/test-launcher.py

# Formatting and clippy without tests
[unix]
lint: vendor-vt
    cargo fmt --all --check
    cargo clippy --workspace --all-targets --locked --target {{musl_target}} -- -D warnings

# Everything a pre-commit needs: lint, unit tests and contract tests
check: lint test

# Build the static ht release binary with the Rust VT engine.
[unix]
build: vendor-vt
    cargo build --release --locked --target {{musl_target}} --bin ht

# Link the release binaries into ~/.local/bin so `ht` and `herdr-core` run from anywhere.
# Existing `hc` aliases point at the `herdr-core` link, so they follow the rebuild.
install: build build-core
    @mkdir -p ~/.local/bin
    @ln -sf "{{ht_release}}" ~/.local/bin/ht
    @ln -sf "{{justfile_directory()}}/.local/hc/bin/herdr-core" ~/.local/bin/herdr-core
    @echo "ht         -> {{ht_release}}"
    @echo "herdr-core -> {{justfile_directory()}}/.local/hc/bin/herdr-core"
    @echo "hc         -> herdr-core (existing alias)"

# Run ignored profiles serially and fail if a renamed filter no longer matches.
_profile filter: vendor-vt
    cargo nextest run --release --locked --target {{musl_target}} --bin ht --no-tests fail --run-ignored only --no-capture "{{filter}}"

# Profile one visible pane as active-tab membership and background tabs scale
bench-render-scale: (_profile "render_scale_profile")

# Test-only stage clocks; no profiling checks or timers enter production rendering.
bench-render-stages: (_profile "render_stage_profile")

# Profile native parsing, scrollback reads, search and reflow (optional HT_PROFILE_ROWS).
bench-history: (_profile "history_profile_")

# Profile full and retained text and static-image updates.
bench-retained-graphics: (_profile "render_scale_profile_retained_graphics")

# Print default config
default-config: vendor-vt
    cargo run --release --locked --target {{musl_target}} -- --default-config
