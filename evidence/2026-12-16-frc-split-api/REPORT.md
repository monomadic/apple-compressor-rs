# FRC split API: repeatability, temporal state and supported sizes

Investigation date: 2026-12-16. macOS 26.5 (25F71), Apple M4 Pro, 48 GB. FRC.framework loaded from the dyld shared cache (`/System/Library/PrivateFrameworks/FRC.framework/FRC`). This is groundwork for the `apple.frc` Abner plugin: it checks the private `FRCOpticalFlowEstimator` + `FRCFrameSynthesizer` path (the classes in Compressor's December 15 stack) before building on it. Everything here is observed behaviour of the private API on this machine, not a documented contract.

Test pair: `src5.rgb48`/`src6.rgb48` (640×360, from the [direct Espresso experiment](../2026-12-16-espresso-direct/REPORT.md); kept in the ignored `research/local/2026-12-16-espresso-direct/frames/`). MAE is in 16-bit units.

## Findings

1. **The gross split-batch failure did not reproduce in 1,500 runs.** The December 16 report recorded one badly wrong frame (MAE 3340) in 20 `split-batch` runs. Here ([outliers.json](outliers.json)), 0 gross failures occurred in:
   - 200 sequential cold runs of `tools/frc_interpolate.m split-batch` rebuilt from the current source;
   - 200 cold runs as four concurrent loops (GPU and Neural Engine contention);
   - 100 cold runs of the exact December 16 binary;
   - about 1,000 in-process iterations with one estimator and synthesizer (`tools/frc_split_stress.m`), with and without reversed "decoy" pairs between calls, with the single-destination and the batch call, and after filling 1.6 GB of Metal memory with junk.

   All small variation stayed at or below MAE 0.42 (13–14 distinct outputs per 100–200 runs). **The root cause of the original failure is not identified.** Two hypotheses were tested and gave no failures: a missing GPU completion wait after synthesis (draining the synthesizer's private `_commandQueue` changed nothing), and uninitialized memory read by the temporal filter on a first call (junk-filled Metal memory changed nothing). The failure may have come from something in that session's environment (for example the concurrently injected `espresso_capture` interposer). The plugin therefore keeps a guard against grossly wrong frames (see below) instead of relying on this result.

2. **`opticalFlowsFrom:to:forwardFlow:backwardFlow:` returns -22000 on every successful call** (1,500 of 1,500). The flows are complete and correct, so this code is not an error indicator on this OS.

3. **The synthesizer is stateful.** A reused `FRCFrameSynthesizer` gives MAE ≈ 11.8–11.9 against a fresh one from its second call on, even for the identical pair; a fresh synthesizer per call reproduces the cold result (MAE ≤ 0.15). The estimator is not the source (recreating it each time changes nothing). The private `Synthesis` object reports `temporalFiltering=1`, `framePipeline=1`, `frameSyncRequired=0`, `useFusedKernel=1`. Its ivars include `_blendedDCTexture` and `_filteredDCTexture`, which suggests a temporally filtered low-frequency (DC) pass. This is an inference: the state was not decoded. Setting `temporalFiltering` to NO breaks the output entirely (MAE ≈ 29,400), so it is not an option to switch off. Setting `framePipeline` to NO changed nothing measurable. Consequence: in a stream, a frame's pixels depend on the pairs synthesized before it. The plugin creates a new synthesizer on reset so that unrelated sequences start from the same state.

4. **Every tested size works, with two adaptations** ([sizes.json](sizes.json)). FRC chooses a processing profile ("usage") per size via `+[FRCFrameInterpolator getUsageFromSizeWidth:height:]`:
   - **Non-canonical sizes are padded.** 1001×563 uses the 1280×720 profile (usage 6) and 2560×1440 the 3840×2160 profile (usage 13). The batch call (`synthesizeFrames…timeScales:withError:`) then returns a frame of the profile's size, with the real frame in its top-left corner. The single-destination call writes the requested size. Cropping the batch frame matches the single-destination frame (MAE 0.000 at 1001×563, 0.064 at 2560×1440).
   - **Portrait sizes fail through this API.** 1080×1920 reports usage 4100 (= 4 | 0x1000, apparently a rotation flag; `FRCFrameInterpolator` has `getFrameRotation:`), and both synthesis calls return noise (MAE 4757 against the first source). Transposing the frames to 1920×1080, interpolating, and transposing back gives a correct frame (MAE 504 against a 50/50 blend, in line with landscape sizes). The `frc` crate does this automatically.

| Size | Usage | Flow size | Estimate (ms) | Estimate + synthesis (ms) | Peak footprint (MB) |
| --- | --- | --- | --- | --- | --- |
| 640×360 | 9 | 320×180 | 13.8 | 19.0 | 385 |
| 1280×720 | 6 | 640×360 | 37.9 | 44.6 | 1042 |
| 1001×563 (odd) | 6 | 640×360 | 38.8 | 46.5 | 1032 |
| 1920×1080 | 4 | 960×540 | 23.3 | 33.4 | 914 |
| 1080×1920 (portrait, transposed) | 4 | 960×540 | 23.9 | 33.3 | 914 |
| 2560×1440 | 13 | 1920×1080 | 83.3 | 117.2 | 3157 |
| 3840×2160 | 13 | 1920×1080 | 84.4 | 119.4 | 3312 |
| 4096×2160 | 15 | 2048×1080 | 90.2 | 130.5 | 3474 |
| 7680×4320 | 18 | 3840×2160 | 100.0 | 262.9 | 6587 |

Times are medians of the 2nd–5th repetitions of one pair in one process (`FRC_REPEAT=5`), one phase per pair, excluding RGB conversion. "Peak footprint" is `/usr/bin/time -l`'s peak memory footprint for the whole process; it includes IOSurfaces and is much larger than the resident set (52 MB–1.5 GB). The very first FRC run on a machine took about 6.5 s to initialize ("Using ANE runtime compilation"); later processes started in 0.4–0.8 s. 1280×720 (usage 6) is slower than 1920×1080 (usage 4) although both estimate flow at half size; why is not known. All outputs were checked against a 50/50 blend (MAE 472–585, against 1158–1175 between the sources) and by eye for the odd and portrait sizes.

## Rust parity

`crates/frc` (objc2) drives the same calls as `frc_interpolate.m split-batch`. Its `frc-interp` CLI was run five times per call against the median of 60 runs of the Objective-C harness: MAE 0.000–0.242 for the batch call and 0.000–0.148 for the single-destination call, within the harness's own run-to-run spread (≤ 0.42). Debug builds pass objc2's runtime encoding checks for every message sent.

## Abner plugin (`crates/abner-apple-frc`)

- **Static frames:** on a solid red frame interpolated with itself, FRC changes three pixels in the top-left corner (by up to about 5,000/65,535) and leaves the rest unchanged. This was seen at 130×66, 201×113 and 256×144.
- **Noise:** on Abner's `--check-processor` probe (64×64 pseudo-noise frames), FRC's output is far from the 50/50 blend even in 16×16 block means (0.045–0.057 against 0.0008 between the sources), but it reproduces from run to run. The plugin's guard therefore retries a suspect pair once and fails only when the result does not reproduce.
- **Composition:** linked as `~/src/abner/plugins/apple-frc` (crate and link renamed `abner-apple-frc` on 2026-12-17) and built with `cargo build-with-plugins --release` and `--cli --release`. `--check-processor apple.frc` passes for retime 2x (8 frames at 1/48), leave-one-out, in-between 0.25 and retime 60 (10 frames at 1/60). Running the composed binaries needed `DYLD_LIBRARY_PATH` for another linked plugin's MLX runtime. That is unrelated to this plugin.
- **Export:** a 3 s 1920×1080 24 fps ProRes 422 HQ `testsrc2` clip exported at 2x through `abner-process run --processor apple.frc` (settings `{"mode":"retime","target":"2x"}`) gave 144 frames at 48 fps in 10.5 s wall time, including model start-up, decoding and ProRes encoding. No frame triggered the guard. Every source-aligned output frame differs from the decoded source by MAE 0.80–0.86, the cost of the ProRes re-encode (the plugin passes them through bit for bit). Sampled interpolated frames sit at MAE 519–789 from the 50/50 blend, against 955–1366 between their sources, and look correct on inspection.

## Reproduce

```sh
F=research/local/2026-12-16-espresso-direct/frames
clang -O2 -fobjc-arc -framework Foundation -framework CoreVideo -framework CoreMedia tools/frc_interpolate.m -o /tmp/frc_interpolate
for i in $(seq 1 200); do /tmp/frc_interpolate 640 360 $F/src5.rgb48 $F/src6.rgb48 out/out_$i.rgb48 0.5 split-batch; done
python3 tools/frc_repeat_outliers.py out $F/src5.rgb48 $F/src6.rgb48

clang -O2 -fobjc-arc -framework Foundation -framework CoreVideo -framework Metal tools/frc_split_stress.m -o /tmp/frc_split_stress
/tmp/frc_split_stress 640 360 $F/src5.rgb48 $F/src6.rgb48 ref.rgb48 200 batch none decoy
NEW_SYN=1 /tmp/frc_split_stress 640 360 $F/src5.rgb48 $F/src6.rgb48 ref.rgb48 6 batch none

cargo build --release -p frc
cargo run --release -p frc --example usage -- 1920x1080 1080x1920 1001x563
FRC_REPEAT=5 /usr/bin/time -l target/release/frc-interp 1920 1080 a.rgb48 b.rgb48 out.rgb48 0.5 batch
```

`ref.rgb48` is the per-pixel median of the cold runs. Inputs for other sizes were made with `ffmpeg -i src5.png -vf scale=W:H:flags=bicubic -pix_fmt rgb48le -f rawvideo`.
