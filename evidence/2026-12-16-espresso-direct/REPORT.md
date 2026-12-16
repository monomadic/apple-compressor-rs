# Running FRC's Espresso graphs directly

Inspected 2026-12-16 (local time) on macOS 26.5 (25F71), Apple M4 Pro (Mac16,7), FRC.framework build 242, Espresso.framework 3525.1.1. Compressor 5.0 (445222) was not run again: its December 15 output is the comparison reference. Versions, tool hashes and build commands are in [environment.json](environment.json).

The goal was to load FRC's optical-flow and GridNet synthesis graphs without Compressor or FRC.framework, run them on a test frame pair, and compare the result with Compressor's midpoint frame. This is a step toward a standalone, Rust-callable interpolator.

## Summary

- **All seven FRC graphs load and run through the private Espresso C API** from the copied assets in `~/.local/share/models/apple-compressor/frc`, without FRC.framework in the process. For the 13 network executions FRC performed on one frame pair, the standalone runs gave **bit-identical outputs** on the Neural Engine ([replay-ane.json](replay-ane.json)).
- **GridNet runs only from the precompiled Neural Engine blob.** It ships no `.espresso.weights`. On this M4 Pro only the `H16` `.hwx` works. Without it, or on the CPU or GPU engine, the plan does not build ([engine-probe.json](engine-probe.json)).
- **The flow networks are portable.** A NumPy interpreter that reads the plain float16 `.espresso.weights` files reproduces every flow network output within float16 rounding (largest difference ≤0.32% of the output range; [numpy-vs-ane.json](numpy-vs-ane.json)).
- **Optical flow now runs end to end without FRC.framework.** The operations between the flow networks were decoded and re-implemented. The result matches FRC's flow with a mean endpoint error of 0.003 px and a maximum of 0.055 px (half-resolution pixels; largest flow about 4.7 px). This holds with the networks on the Neural Engine or in NumPy ([flow-standalone.json](flow-standalone.json)).
- **GridNet's inputs are not reproduced yet.** In the standalone pipeline, synthesis still needs the six warped pyramid tensors captured from FRC. GridNet's output is roughly the normalized midpoint frame. The filtering, blending and denormalization that turn it into the final frame were not decoded.
- **Compressor comparison.** FRC's own synthesis, called outside Compressor through the same classes Compressor uses, differs from Compressor's midpoint by MAE 295 (16-bit units, after a ProRes round trip). Compressor's *source-aligned* frame already differs from the decoded source frame by MAE 236–252. So the remaining midpoint gap is about the size of Compressor's own pipeline change and cannot be blamed on the models ([compressor-comparison.json](compressor-comparison.json)).

## Method

1. **Trace FRC's Espresso use.** [`tools/frc_interpolate.m`](../../tools/frc_interpolate.m) drives FRC.framework directly through private Objective-C classes found with the runtime. With the `split-batch` mode it uses `FRCOpticalFlowEstimator` and then `FRCFrameSynthesizer`, the classes in Compressor's December 15 stack. [`tools/espresso_capture.c`](../../tools/espresso_capture.c) is injected with `DYLD_INSERT_LIBRARIES`. It interposes `espresso_*` calls and dumps every pixel buffer bound to each executed network. Interposition did reach FRC's calls into Espresso: the instrumented output matched the uninstrumented run within the usual run-to-run variation described below.
2. **Replay standalone.** [`tools/espresso_run.m`](../../tools/espresso_run.m) loads one `.espresso.net` with the observed call sequence and binds IOSurface-backed `CVPixelBuffer`s. [`tools/replay_espresso_capture.py`](../../tools/replay_espresso_capture.py) feeds it each captured input and compares the outputs.
3. **CPU cross-check.** [`tools/espresso_numpy.py`](../../tools/espresso_numpy.py) parses the graph JSON and weights and runs the same layers in NumPy.
4. **Decode the glue.** The tensors FRC built between networks were compared with candidate operations ([glue-decoding.json](glue-decoding.json)). The results are in [`tools/frc_glue.py`](../../tools/frc_glue.py) and are used by [`tools/frc_flow_standalone.py`](../../tools/frc_flow_standalone.py).
5. **Compare with Compressor.** Inputs were source frames 5 and 6 of the December 15 synthetic `testsrc2` clip (640×360, decoded by FFmpeg to RGB48 and converted to half-float RGBA). The reference was Compressor output frame 11 of `compressor-2x-run1`.

## Observed Espresso interface

These signatures were inferred from register traces and disassembly. No published header exists, and argument meanings beyond what is listed are unverified.

```text
ctx  = espresso_create_context(10007, -1)            // 10007 used for every FRC network
plan = espresso_create_plan(ctx, 0)
espresso_plan_add_network(plan, "<name>.espresso.net", 0x10010, &net)   // net = {void *plan; int index}
espresso_network_select_configuration(net, "landscape640x360")
espresso_plan_build(plan)
espresso_network_bind_direct_cvpixelbuffer(net, "<blob>", pixelBuffer)
espresso_plan_execute_sync(plan)                       // FRC uses espresso_plan_submit(plan, queue, block)
```

FRC bound GridNet through `espresso_network_bind_cvpixelbuffer` with extra arguments. The standalone runner used the direct binding for all networks and still matched bit for bit. Tensors are `OneComponent16Half` buffers with the C channel planes stacked vertically (height = C × plane height). Flows are `TwoComponent16Half` (interleaved x, y). The full per-execution binding list is in [frc-espresso-calls.json](frc-espresso-calls.json).

`espresso_create_context` with engines 0 and 5 succeeds, but direct `CVPixelBuffer` binding then fails (rc −6). A CPU or GPU route would need the plain-buffer binding API, which was not explored. GridNet's `add_network` fails on those engines (rc −2), consistent with its missing weights file.

## Pipeline at 640×360 (usage 9)

Directly observed from the captured tensors:

| Step | What runs | Tensors |
| --- | --- | --- |
| Normalize | Glue | Each frame separately: (x − mean) / population std, one scalar pair per frame. Planar RGB, 3×360×640 |
| Features | `optical_flow_feature_extractor_pyrlite`, once per frame | 16/32/64/96/128 channels at 320×180 … 20×12 |
| Level 5 | `…stage5` | Inputs: features (128), correlation (81), flow (2, left unbound by FRC; zeros reproduce it) |
| Levels 4, 3 | `…stage4`, `…stage3` | Features, correlation, upsampled flow as three inputs |
| Levels 2, 1 | `…stage2`, `…stage1` | The same three, packed into one planar input (C+81+2 channels) |
| Flow output | — | Stage 1 output is FRC's flow exactly: 320×180, in half-resolution pixels |
| Synthesis | `synthesis_net_GridNet_pyrlite` | Six 3-channel inputs at 640×360, 320×180 and 160×90; 3-channel 640×360 output |

Forward flow takes frame 0 features as the first input; backward swaps them. The glue was decoded as follows (max differences relative to FRC's tensors are in [glue-decoding.json](glue-decoding.json)):

- Correlation: a 9×9 search window (radius 4) giving 81 channels, ordered dy-major. The value is the dot product over feature channels divided by the channel count, with zero padding.
- Flow upsampling: 2× bilinear with half-pixel centres and edge clamping, values doubled. Odd target sizes (12→23 rows) are handled.
- Warp: the second frame's features are sampled at x + flow by bilinear interpolation. Each tap outside the image counts as zero.

GridNet's six inputs are not normalized source images. They range about ±1.4 and contain many exact zeros (61% in input 1). This fits warped or splatted residual pyramids with holes, which matches the earlier sampled `createFeaturePyramid`, `forwardWarpForLevel` and consistency-map calls, but the exact construction was not recovered. A least-squares fit gives final ≈ 0.458 × GridNet output + 0.494, close to the frames' std and mean, with a mean residual of 0.008. So GridNet appears to output a normalized midpoint image that FRC then filters and blends. That is an inference.

## Execution results

Standalone Neural Engine execution times for one call after build ([replay-ane.json](replay-ane.json)): feature extractor about 0.5 ms, flow stages 0.3–3.2 ms, GridNet about 2.6 ms. These are single synchronous calls, not a benchmark, and exclude glue, pixel-buffer copies and model build.

Bit-identity covers this configuration (`landscape640x360`), this machine and this input pair. Other configurations, chips (other `.hwx` variants) and OS builds were not tested.

## Comparison with Compressor's midpoint

All values are against Compressor output frame 11, decoded by FFmpeg to RGB48. MAE is in 16-bit units ([compressor-comparison.json](compressor-comparison.json)):

| Candidate | MAE | PSNR |
| --- | ---: | ---: |
| Compressor run 2, same frame (repeat control) | 0.002 | 104.1 dB |
| FRC split API outside Compressor, after ProRes round trip | 294.6 | 32.6 dB |
| FRC `FRCFrameInterpolator` (different default synthesis settings), round trip | 512.7 | 31.5 dB |
| GridNet output, denormalized only, round trip | 513.7 | 31.5 dB |
| 50/50 blend of the two source frames, round trip | 710.4 | 25.6 dB |
| *Control:* Compressor source-aligned frame 10 vs decoded source frame 5 | 236.3–251.8 | 32.4 dB |

The split API, which uses the classes in Compressor's stack, is the closest candidate and clearly beats a plain blend. Visually, the midpoint structure matches Compressor's. Exact parity is not established: Compressor changes even source-aligned frames by a similar amount. The differences are spread across the frame, with no integer-pixel shift. A least-squares colour matrix did not explain them. Compressor's input conversion and colour handling before FRC are still unknown. The December 15 report already raised this, and it remains the main obstacle to pixel parity.

## Repeatability

FRC synthesis outside Compressor is not bit-deterministic ([repeatability.json](repeatability.json)). Over 20 runs each:

- `split-batch` gave 8 distinct outputs, mostly within MAE 0.4 (at most 64/65535, about two float16 steps). One run produced a badly wrong frame (MAE 3340; colours and moving objects broken).
- `FRCFrameInterpolator` gave 8 distinct outputs, all within MAE 1.3.

Compressor's own repeat run also differed slightly at midpoints but not at source frames (December 15: MAE 0.41). That fits order-dependent GPU splatting. This is an inference. The one gross failure is unexplained and may be a synchronization error in this harness. (Follow-up, same day: the failure did not recur in 1,500 runs, including this exact binary; see [FRC split API](../2026-12-16-frc-split-api/REPORT.md). Its cause remains unidentified.) The first `split` version, without `waitForCompletion`, also produced nondeterministic flows; the recorded runs use the corrected configuration. The standalone Espresso network replays themselves were deterministic.

## What this means for a standalone interpolator

- **Flow:** fully standalone. The graphs plus `frc_glue.py` reproduce FRC's flow, and the NumPy path shows the weights can be run by any framework (Core ML, MLX, a Rust tensor library). The structure is a PWC-Net-style pyramid with leaky-ReLU convolutions and no exotic layers.
- **Synthesis:** GridNet's weights exist only inside Apple's compiled Neural Engine blobs (`H13`–`H18`). Shipping it outside macOS would mean extracting weights from `.hwx`, which was not attempted, or retraining. On macOS it can be driven from Rust over FFI with the six calls above. Its input construction and post-processing still need decoding, and the captured tensors are the oracle for that work.
- Calling FRC.framework's Objective-C classes from Rust is the shortest working route on macOS today, but it is private API with the nondeterminism described above.

## Unresolved

- How GridNet's six inputs are built: splatting, consistency weighting, residual pyramid. Also `filterGridNetOutput` and the final blend.
- Compressor's colour and format conversion before FRC, and the cause of its source-aligned frame changes.
- Behaviour at other resolutions or configurations, other chips (`.hwx` variants), and the e5rt `PWCNet_540p_lv2Flow_9x9corrANE` path named in FRC's strings.
- Whether GridNet weights can be recovered from `.hwx`.

## Reproduce

Run with normal macOS access, without the sandbox. Building requires Xcode command-line tools. NumPy goes in a local virtual environment, not in Git.

```sh
RUN=research/local/new-espresso-run; mkdir -p "$RUN/bin" "$RUN/frames" "$RUN/capture"
clang -fobjc-arc -O2 -F/System/Library/PrivateFrameworks -framework Espresso -framework Foundation -framework CoreVideo tools/espresso_run.m -o "$RUN/bin/espresso_run"
clang -fobjc-arc -O2 -framework Foundation -framework CoreVideo -framework CoreMedia tools/frc_interpolate.m -o "$RUN/bin/frc_interpolate"
clang -dynamiclib -O2 -F/System/Library/PrivateFrameworks -framework Espresso -framework CoreVideo -framework CoreFoundation tools/espresso_capture.c -o "$RUN/bin/libespresso_capture.dylib"
for i in 5 6; do ffmpeg -v error -i research/local/2026-12-15-midpoint/input.mov -vf "select=eq(n\,$i)" -frames:v 1 -f rawvideo -pix_fmt rgb48le "$RUN/frames/src$i.rgb48"; done
ESPRESSO_CAPTURE_DIR="$RUN/capture" DYLD_INSERT_LIBRARIES="$RUN/bin/libespresso_capture.dylib" FRC_FLOW_OUT="$RUN/capture/frc_flows.f16" \
  "$RUN/bin/frc_interpolate" 640 360 "$RUN/frames/src5.rgb48" "$RUN/frames/src6.rgb48" "$RUN/capture/frc_output.rgb48" 0.5 split-batch
python3 tools/replay_espresso_capture.py "$RUN/capture" "$RUN/bin/espresso_run" ~/.local/share/models/apple-compressor/frc "$RUN/replay" --json "$RUN/replay_ane.json"
python3 -m venv "$RUN/venv" && "$RUN/venv/bin/pip" install numpy
"$RUN/venv/bin/python" tools/frc_flow_standalone.py "$RUN/frames/src5.rgb48" "$RUN/frames/src6.rgb48" 640 360 "$RUN/flow.f16" \
  --models ~/.local/share/models/apple-compressor/frc --runner "$RUN/bin/espresso_run"   # or --backend numpy
```

Because of the occasional gross synthesis failure, check that `frc_output.rgb48` is not an outlier before using a capture. `tools/summarize_espresso_direct.py` regenerates this directory's JSON from a run directory laid out as described in its docstring. The capture, frames and binaries of this run are kept in the ignored `research/local/2026-12-16-espresso-direct/`. No model data, tensors or media were added to Git.
