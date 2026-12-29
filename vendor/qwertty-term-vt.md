# qwertty-term-vt 0.5.1: shared client and Core patches

`just vendor-vt` prepares the only VT implementation selected by Cargo's
`[patch.crates-io]`. `scripts/prepare_qwertty.py` checks the original registry
`.crate` against the SHA-256 in `qwertty-term-vt.json` and applies the listed
patches in order without fuzz. The extracted tree is disposable; delete it
and rerun the recipe to rebuild from scratch. Change patches, not registry files.

1. `0001-shared-image-storage.patch` — share the root and animation canvases as
   `Arc<Vec<u8>>`. `Arc::new` takes ownership of the loader's allocation; pixel
   edits use `Arc::make_mut` so queued uploads remain stable. Pending images and
   saved state still take ordinary vectors at their boundaries. Remove once the
   engine provides equivalent shared access to the current frame.
2. `0002-retain-encoded-png.patch` — keep a smaller PNG after Kitty zlib
   decompression and normal PNG decoding, checking through the end of the
   stream. Charge both representations; drop the optional encoding if the
   image alone would exceed the store limit. `delivery_data()` exposes it only
   for an unchanged root. Other frames, edited canvases and restored pixel
   snapshots use pixels. Remove when upstream exposes an equivalent validated
   wire representation with storage accounting.

3. `0003-borrowed-grid-rows.patch` — expose row flags, sibling cells and
   adjacent physical rows through lifetime-bound `GridRef`s. Each row is
   bounded by both the current grid and the backing page width. This keeps
   pointer traversal inside the engine and avoids repeated searches from the
   start of history. Remove when the public API supports safe row iteration.
   Verify with `just check` and `HT_PROFILE_ROWS=100000 just bench-history`.

4. `0004-native-image-size.patch` — carry the absence of explicit columns and
   rows through placement resolution. Matching source and destination sizes
   alone cannot distinguish native pixels from an exact grid fit. Remove when
   the resolver exposes the requested sizing mode.

5. `0005-core-checkpoints.patch` — expose the keyboard flag ring, bounded
   PNG decoding and capture without the graphics registry. Core keeps
   cursor movement and grid placeholders but emits no newer image records
   in its v1 checkpoints. Remove when all three operations are public.
   Verify with `just test-core` and `just smoke keyboard graphics reconnect`.

For upgrades, update both pins in `crates/herdr-vt/Cargo.toml`, verify the
registry checksum and rebase the patches. Run `just vendor-vt`, refresh
`Cargo.lock`, the Core lock patch and license notices, then run `just test-vt`,
`just test-core`, `just check` and the graphics smoke gates. The client
regressions in `crates/herdr-vt/src/png_forward_tests.rs` and
`src/kitty_graphics/surface_collector_tests.rs` cover byte identity, invalid
input, storage pressure, shared ownership and 4K transaction budgeting.
