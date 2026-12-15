# Compressor and VideoToolbox: first runtime comparison

Inspected 2026-12-15 on macOS 26.5 (25F71), Apple M4 Pro, 48 GiB RAM, Compressor 5.0 (445222). This is a bounded synthetic SDR comparison, not a quality ranking or an iOS result.

## Findings

**The tested paths execute different named optical-flow and synthesis implementations.** Compressor's ML render was sampled inside FRC; the public VideoToolbox revision-1/quality runner was sampled inside DeepVideoProcessingCore's VE implementations. Earlier static linkage to FRC did not establish that VideoToolbox selected FRC for this request.

Observed Compressor stack:

```text
TranscoderService
  HeliumSenso: SOOpticalFlowRetime::RetimeFrameWithFRC
    FRC: FRCOpticalFlowEstimator / OpticalFlow
  Helium: HGRetimeFRC::performSynthesisRendering
    FRC: FRCFrameSynthesizer / Synthesis / SynthesisGridNet
```

Observed public API runner stack:

```text
interpolate-resolve rendering child
  VideoToolbox
    VideoEffect: VEFrameProcessor
      DeepVideoProcessingCore: FRCProcessor
        OpticalFlowProcessor / GenericFlow / VEOpticalFlowEstimator / VEOpticalFlow
        VEFrameSynthesizer / FrameSynthesis
```

`FRCProcessor` is a class name within DeepVideoProcessingCore, not evidence that a sampled call entered FRC.framework. Both captures include Espresso and Apple Neural Engine evaluation work. Different class/module paths do not prove unrelated model ancestry or different weights. Exact runtime assets, configuration arguments, and hardware variants remain unverified.

See [runtime-excerpts.json](runtime-excerpts.json) for selected original lines with their source line numbers and full-capture SHA-256 hashes. Captures are statistical samples, not exhaustive call traces. Full captures remain in the ignored local run directory. The first two VideoToolbox sampling attempts targeted the launcher and are not backend evidence; the successful capture targeted its rendering child.

## Fixture and configuration

- One second of FFmpeg `testsrc2`: 640×360, 24 frames at 24 fps, ProRes 422, limited-range Rec.709. No private source media.
- Both comparison outputs: ProRes 422 HQ, 640×360, 48 fps, 48 video frames, one second. Decoded timestamps and frame durations match exactly.
- Compressor UI: Best (Machine Learning), explicit Rec.709, no crop/padding, no adaptive details or dithering. Its automatic output color setting initially chose Rec.601 at this resolution; it was changed before rendering. Source inspector identified Rec.709.
- [48 fps preset](compressor-48fps-ml.setting) was extracted from the completed UI job record, rather than guessing the serialized retiming fields. The repeat uses that exact preset through the CLI.
- [24 fps control](compressor-24fps-control.setting) differs only in output frame rate.
- Installed VideoToolbox runner reports Random submission, quality 2, revision 1, RGBAHalf and round-toward-zero half conversion. Its preprocessing is tuned to Resolve, not established to match Compressor. Installed executable hashes are recorded independently of the source checkout.
- The first UI job also contains an incidental chapter marker and a doubled `.mov.mov` filename. Comparison selects only the primary video stream; CLI repeat omits the job marker and confirms video repeatability. The source duration was restored and verified as 24 frames before submission.
- Runtime captures use a 20-fold stream-copy loop of the same source so there is enough processing time to sample. Loop-boundary artifacts are not part of the one-second pixel comparison.

## Pixel results

All metrics decode both movies through the same FFmpeg limited-range Rec.709 to RGB48 conversion. They include codec loss and surrounding processing, not just inference. MAE is expressed in 16-bit RGB component units (0–65535). PSNR measures agreement, not quality against ground truth.

| Comparison | Frame group | Mean absolute error | PSNR |
| --- | --- | ---: | ---: |
| Compressor vs VideoToolbox, same-rate control | All 24 frames | 16.692 | 60.03 dB |
| Compressor vs VideoToolbox, 2× | Expected source-aligned positions | 241.835 | 32.30 dB |
| Compressor vs VideoToolbox, 2× | Expected midpoints | 351.226 | 30.57 dB |
| Compressor repeat vs first run | Expected midpoints | 0.407 | 80.66 dB |
| VideoToolbox repeat vs first run | Expected midpoints | 0.000152 | 115.85 dB |

Both repeat comparisons were pixel-exact at source-aligned positions and the two-frame tail. The between-application differences are much greater than repeat variation, including at expected original-frame positions. That prevents attributing all differences to midpoint synthesis or claiming model equivalence.

The first-six-frame diagnostic in [scheduling.json](scheduling.json) finds matching nearest VideoToolbox frame indices and does not support a simple quarter-frame offset. Blend fitting is only a diagnostic; it does not recover actual internal interpolation phases or rule out all timing differences.

Detailed results: [Compressor repeat](compressor-repeat.json), [VideoToolbox repeat](vt-repeat.json), [cross-application comparison](compressor-vs-vt.json), and [same-rate control](identity-control.json).

The local visual pair `midpoint-compressor-left-vt-right.png` shows output frame 11, Compressor left and VideoToolbox right. Both retain the test pattern, with local differences around moving details. This single synthetic frame is not a sufficient visual quality test.

## Reproduction

Requirements: installed Compressor with a working entitlement, FFmpeg/ffprobe, Python 3, and the existing `interpolate-resolve` runner. Use a fresh run directory; do not overwrite the reference outputs. Run native video tools with normal macOS GPU/application access. The first restricted Compressor launch aborted; normal application access succeeded without modifying the app.

From the repository root:

```sh
RUN=research/local/new-midpoint-run
mkdir -p "$RUN"
ffmpeg -v error -f lavfi -i 'testsrc2=size=640x360:rate=24' \
  -vf 'setparams=range=limited:color_primaries=bt709:color_trc=bt709:colorspace=bt709' \
  -frames:v 24 -an -c:v prores_ks -profile:v 2 -pix_fmt yuv422p10le \
  -color_primaries bt709 -color_trc bt709 -colorspace bt709 -n "$RUN/input.mov"

interpolate-resolve interpolate "$RUN/input.mov" --factor 2 --encoder prores \
  --audit-exr --report --no-audio --output "$RUN/vt-2x-run1"
interpolate-resolve interpolate "$RUN/input.mov" --factor 2 --encoder prores \
  --audit-exr --report --no-audio --output "$RUN/vt-2x-run2"
interpolate-resolve interpolate "$RUN/input.mov" --target-fps 24 --encoder prores \
  --audit-exr --report --no-audio --output "$RUN/vt-identity"

'/Applications/Compressor Creator Studio.app/Contents/MacOS/Compressor' \
  -batchname 'FRC midpoint' -jobpath "$PWD/$RUN/input.mov" \
  -settingpath "$PWD/evidence/2026-12-15-midpoint/compressor-48fps-ml.setting" \
  -locationpath "$PWD/$RUN/compressor-2x-run1.mov" -outputformat json
```

Compressor submission is asynchronous: use its returned batch ID with `-monitor -batchid ID -once -outputformat json`, or check completion in the app, before comparing files. Repeat with a new output filename, and submit a control with the 24 fps preset. Do not infer completion merely from output-file existence.

```sh
python3 tools/compare_movies.py "$RUN/compressor-2x-run1.mov" \
  "$RUN/vt-2x-run1/output.mov" --output "$RUN/comparison.json"
python3 tools/compare_movies.py "$RUN/compressor-identity.mov" \
  "$RUN/vt-identity/output.mov" --grouping all --output "$RUN/control.json"
```

For runtime sampling, identify the specific Compressor TranscoderService rendering this job and run `sample PID 20 1 -file capture.txt` immediately before submitting a longer synthetic job. For VideoToolbox, sample the child executing the native renderer, not its CLI parent. Keep raw traces and media under `research/local/`; retain small reports, presets, hashes and code in Git.

## Validation and next questions

The comparator passed self-comparison with zero differences and rejects incompatible frame counts/timelines. No performance ranking is made: audit EXR exports, cold setup, process launch and profiling have different costs. [environment.json](environment.json) retains measured runner diagnostics without treating them as an apples-to-apples speed benchmark.

Next, capture the FRC input/output pixel formats and synthesis time-scale arguments in Compressor; isolate why source-aligned frames differ when retiming is enabled; then compare the specific models/configurations against public API revisions. Add real footage, quarter phases, scene cuts, HD/4K, and physical iOS devices only after the basic processing boundary is understood. No claims about iOS equivalence are established here.

Reference: Apple's [command-line submission documentation](https://support.apple.com/en-lamr/guide/compressor/cpsr9be73312/mac) and [retiming controls](https://support.apple.com/guide/compressor/set-retiming-and-resizing-quality-cpsrf37281f4/mac). Local executable help and observed UI settings were used for this installed version.
