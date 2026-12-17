# abner-apple-frc: Apple FRC interpolation for Abner

Abner processor `apple.frc` (category Interpolation). It runs Apple's FRC frame interpolation, the engine behind Compressor's "Best (Machine Learning)" retiming, through the `FRC.framework` that ships with macOS, using this repository's [`frc`](../frc) crate. No Apple code or model is bundled or copied.

- **Modes:** `retime` (the default: 2x/3x/4x or 24/25/29.97/30/50/59.94/60/120 fps, with rational grid scheduling), `leave-one-out` and `in-between` (`phase` 0.05–0.95). The scheduling is forked from Abner's RIFE Metal adapter.
- **Formats:** negotiates unclipped RGB float32 (preferred) or legacy RGB16. Frames that land on a source timestamp are returned bit-exact. FRC itself works in float16 and clips nothing.
- **Work per pair:** one forward/backward flow estimate per source pair, then every phase needed between that pair in one synthesis call. The second frame's converted buffer is reused as the next pair's first.
- **State:** FRC's synthesizer filters temporally across pairs. `reset` (between Abner's preview renders and export ranges) creates a new one, so unrelated sequences start from the same state. Output is not bit-deterministic (≈ MAE 0.4/65535 run to run).
- **Guard:** an output is suspect when its 16×16 block means are further from the 50/50 blend of its sources than the sources are from each other, plus 0.02. Then the pair is run again on a fresh synthesizer. A frame that reproduces (within 0.002 mean difference) is FRC's real answer and is emitted (pure noise, for example). One that does not is replaced by the retry, and if the retry is also suspect the job ends with an error instead of emitting it. Not tested against a real transient failure, which did not recur in 1,500 runs.
- **Sizes:** 16..8192 on each side. Portrait frames are transposed for FRC and back, and odd sizes are cropped from FRC's padded output (see [the size map](../../evidence/2026-12-16-frc-split-api/REPORT.md)).

Requires macOS on Apple silicon; verified on macOS 26.5 (25F71). If FRC's private classes change, session creation fails with an error naming the macOS build.

## Compose into Abner

Abner keeps external processors out of its repository: link this crate into Abner's gitignored `plugins/` directory and build the composed launcher.

```sh
ln -s ../../apple-compressor-rs/crates/abner-apple-frc ~/src/abner/plugins/abner-apple-frc
cd ~/src/abner
cargo build-with-plugins --release
target/release/abner-with-plugins --check-processor apple.frc '{}'
```

The crate depends on `abner-processor-api` by path (`../../../abner/crates/processor-api`), so it expects the two checkouts side by side.

## Test

```sh
cargo test --release --manifest-path crates/abner-apple-frc/Cargo.toml
cargo clippy --all-targets --manifest-path crates/abner-apple-frc/Cargo.toml -- -D warnings
```

The tests run FRC on the GPU and Neural Engine.

## Progress, cancellation and log output

- Each call reports frame progress in steps: the motion estimate, then the synthesized phases (one FRC call). Reports are spaced at least 100 ms apart, so fast calls report none and a line-per-change log stays readable.
- The phase name is `Interpolating` while working and between calls (`Waiting for the next frame` before the first pair), so a host that logs phase changes logs one line per render. When the stream finishes it reads, for example, `Complete · 96 of 192 frames interpolated`, adding how many broken frames were re-synthesized when there were any.
- Cancellation is checked before the estimate, before synthesis and before the frames are read back, including during a broken-frame retry. Measured 2026-12-17 on macOS 26.5 (M4 Pro), cancel to return: at most 22 ms at 1080p 2x and 98 ms at 4K 4x, against 40 ms and 217 ms before. The synthesis call itself cannot be interrupted.
- FRC.framework prints its own NSLog lines: an `Using ANE runtime compilation` notice per compiled model and a `Mean: …, STD: …` statistics line per synthesis. The session filters exactly those (`frc::quiet_framework_log`, process-wide; every other NSLog line is still written to stderr). Set `APPLE_FRC_LOG=1` to keep them.
