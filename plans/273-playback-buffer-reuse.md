# Plan 273 · Reuse Library playback buffers on Windows and Linux

Proposed 2026-12-19 · P2 · Performance · S · Low risk · Independent

Written in checkout `ecc414c38` for main `b7924d69d`. Run `git merge-base --is-ancestor b7924d69d HEAD` and `git diff --stat b7924d69d..HEAD -- crates/videorc-backend/src/playback.rs crates/videorc-backend/src/frame_store.rs`. If the decoder or pool semantics changed, recheck the premise first. Only modify `crates/videorc-backend/src/playback.rs` and its inline tests. Keep macOS AVFoundation, capture, encoder, audio, frame store internals and playback protocol unchanged.

## Why this is worth a small change

The GPUI Library player requests up to 1920×1080 at `apps/videorc/src/screens/session_player/native.rs:275`. In `crates/videorc-backend/src/playback.rs:491–494,556–581`, each I420 read starts with `let mut bytes = vec![0_u8; self.frame_len()];` before `decoder.read_exact(&mut bytes)`. At full size this requests 3,110,400 bytes per frame, or 93.3 MB/s at 30 fps. That is allocation volume. The savings in CPU time and working set need measurement.

The thread already owns a `FrameStore::new(2)` at line 1008. `frame_store.rs:397–416,457–469,644–653,858` keeps initialized buffers when the last frame handle drops. Its `checkout_overwrite_buffer` is designed for complete writes. The current decoder never checks these spares out.

## Steps and checks

1. Add a deterministic test around the production read and publish path, with an in-memory reader and the existing store. Follow `frame_store.rs:946–969`, which fills each frame with a distinct value then checks `assert_eq!(store.stats().buffer_allocations, 2);`. Check the full payload including chroma. A fresh vector outside the pool bypasses its counters, so assert the exact warm-up count and reuse of a released allocation. Run `cargo test -p videorc-backend playback`. Confirm the reuse case detects the old implementation.
2. Check for an active decoder before allocating. Compute the frame length before borrowing the decoder mutably. In a short block acquire the store with the same poison recovery as `Thread::publish`, check out the buffer and drop the guard **before** blocking on FFmpeg. Keep the exact-read contract at lines 256–258. A failed or partial read must clear the decoder, publish nothing, emit no frame event and never reveal old pixels. No unsafe uninitialized storage. Re-run the same filter and `cargo test -p videorc-backend fixture_frames_reuse_the_recycled_buffer`. Require both to pass.
3. Test 300 equal-size successful reads with immediate publication and no held readers. Expect two pool allocations, then a flat count. Hold a reader across replacements and verify its pixels stay unchanged. Extra allocation during overlap is valid. Release it, seek, test a truncated final frame and restart with different pixels. Cover the deliberate late-frame discard at lines 720–738 separately. An unpublished buffer may drop without recycling. Avoid adding another pool to optimize that path.
4. On Windows and Linux, play the same local moving 1080p30 and 60 fps clips for 60 s each in a release build. Compare process CPU, peak private memory, published frames and drops to baseline. Pause, seek while paused, resume, mute, reach EOF, replay and close. Require correct first frames after seeks, no audible drift, no new drops and no decoder child left running. The existing `scripts/gpui-library-player-probe.mjs:17` checks macOS layer geometry only.

Run `cargo fmt --check --all`, `cargo test -p videorc-backend` and both `cargo clippy -p videorc-backend --all-targets -- -D warnings` and `cargo clippy --release -p videorc-backend -- -D warnings`. Require exit 0 and nonempty focused test runs on the relevant platforms. If adding Windows process tests, use explicit readiness channels and follow AGENTS.md's 25 focused and three full runs. Stop on reader corruption, a lock across I/O or repeatable playback regression. Record allocation counts and timing separately in the index.

## Later investigation

At `playback.rs:690–698` the playing thread requests a 2 ms timeout even when the next frame is much farther away. Profile wakeups separately. If material, compare a command-interruptible wait until the earliest frame, status or end deadline. Keep clock changes out of the buffer reuse patch so the results stay attributable.
