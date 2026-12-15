# Differences in interpolation approach

Investigation date: 2026-12-15. Local evidence applies to Compressor 5.0 (445222), macOS 26.5 (25F71), and the M4 Pro. Runtime observations reuse the successful controlled traces from the [first comparison](../2026-12-15-midpoint/REPORT.md); resource and public configuration inspection is new. This report compares Compressor **Best (Machine Learning)**, VideoToolbox's editing-oriented frame-rate converter, and its separate low-latency interpolator. It does not rank quality or generalize one captured configuration to every OS/device.

## Main distinction

Compressor and the tested VideoToolbox editing converter both estimate motion in both directions and use it to warp image information. The clearest observed difference is **how they construct the new frame after motion estimation**:

- Compressor's FRC path executes a learned GridNet synthesis stage on warped features, followed by filtering and blending with warped image information.
- The tested VideoToolbox revision-1/Quality path executes flow adaptation, forward/backward consistency checks, and flow-splatting/pyramid synthesis in DeepVideoProcessingCore. No GridNet call was observed in that trace.

This is a difference in captured processing strategy, not simply two API names for a proven identical implementation. Conversely, it is not evidence that VideoToolbox uses no neural networks: both paths execute learned flow processing and Espresso/Neural Engine work.

```mermaid
flowchart TD
  A[Two source video frames] --> B[Compressor Best ML]
  A --> C[VideoToolbox editing converter: tested Quality revision 1]
  B --> D[Bidirectional learned flow and feature warping]
  D --> E[GridNet synthesis, filtering and blending]
  C --> F[Image registration, learned flow and flow adaptation]
  F --> G[Consistency maps and flow splatting across a pyramid]
  E --> H[Intermediate output frame]
  G --> H
```

The diagram summarizes sampled stages, not a recovered exact graph, guaranteed universal execution order, or complete list of operations.

## What those steps mean

**Optical flow** estimates where image content moves between the two frames. Both recorded paths contain multi-stage feature extraction and motion estimation. The VideoToolbox trace additionally exposes image registration/homography work, SIFT feature extraction, and a flow-adaptation stage. These names and calls support a global-alignment-plus-local-refinement interpretation; the numerical decisions and enabling conditions have not been recovered. Their absence from the Compressor sample does not prove Compressor can never perform equivalent work.

**Warping and splatting** move source pixels or features toward their estimated intermediate locations. Multiple samples can land at one output location, while other locations receive none. The VideoToolbox trace shows consistency maps and pyramid operations around this process. The likely purpose is to handle disagreeing motion and combine contributions across scales; exact weighting, hole filling and occlusion rules remain unresolved.

**Learned synthesis** adds a neural stage for combining the warped information. Compressor explicitly executes `SynthesisGridNet`, `filterGridNetOutput`, and a blending call whose arguments include warped textures, error maps, a synthesized texture and its weight. That supports a hybrid learned-synthesis-and-warping design. It does not establish that Compressor always reconstructs occlusions better or invents missing detail accurately.

[runtime-stages.json](runtime-stages.json) retains the relevant original lines, nearby stack context, capture hashes, and bounded non-observations.

## Related motion models, different storage and synthesis resources

The [resource inspection](resource-notes.md) decoded all 32 inspected `.espresso.net`/`.espresso.shape` files from their LZFSE wrappers. These graph files are compressed and readable, not encrypted. That finding does not settle encryption or packing inside every weight or hardware-compiled section.

The flow feature extractor and estimation stages 2–5 have matching layer dictionaries after excluding weight-storage and debug fields; six corresponding shape files are byte-identical. No matched weight file is byte-identical. This supports related structural designs, not identical numeric weights or proof of common training history.

FRC's flow convolution graphs reference half-precision weights. Most convolutions in DeepVideoProcessingCore's related `rev2` flow graphs use lookup-table quantization and range fields; the exact bit width and runtime arithmetic remain unverified. Stage-2 weight storage is 931,968 bytes versus 472,576 bytes despite matching normalized layer structure. The adaptation decoder also differs: six versus eight convolutions. These are packaged resources, not traced per-request filenames.

FRC additionally contains the synthesis graph: 41 convolutions and two deconvolutions, with activations, elementwise operations and concatenations. No corresponding synthesis graph was found in the inspected DeepVideoProcessingCore resource directories. That resource difference corroborates the sampled GridNet-versus-splatting distinction without proving absence of learned synthesis in every public mode. See [resource-comparison.json](resource-comparison.json) for hashes, operations and comparisons; no model data was added to Git.

## Public APIs are separate products with different goals

| Aspect | Compressor Best ML | VideoToolbox frame-rate conversion | VideoToolbox low-latency interpolation |
| --- | --- | --- | --- |
| Interface | Complete transcode/retime job | Caller supplies frame buffers and requested phases | Caller supplies previous/current buffers and selected temporal phases |
| Intended use | Video retiming/export | High-quality editing and slow motion | Real-time enhancement, such as video calls |
| Observed or documented approach | FRC learned flow plus GridNet synthesis | Tested path: learned flow, adaptation and splatting | Separate VideoProcessing ML path; internal architecture unresolved |
| Controls | Retiming quality plus surrounding export settings | Normal/Quality, algorithm revision, optional precomputed flow, sequential/random submission | Temporal subdivision level; optional combined 2× spatial scaling and midpoint interpolation |
| Public buffer contract on this Mac at 640×360 | Not captured at the private FRC boundary | `RGhA`: half-float RGBA | `420v`: limited-range NV12 |

Apple explicitly distinguishes editing effects from low-latency real-time effects in its [VideoToolbox overview](https://developer.apple.com/videos/play/wwdc2025/300/). Therefore, “Compressor is quality-oriented, macOS interpolation is fast” is too broad: macOS supplies both categories.

The [frame-rate converter](https://developer.apple.com/documentation/videotoolbox/vtframerateconversionconfiguration) exposes revision and quality selection. The local probe reports only revision 1, default 1, and accepts both Normal and Quality at 640×360. Configuration acceptance does not demonstrate rendering, and public revision 1 is not the same numbering system as a `rev2` resource filename. The earlier rendering experiment used Quality and Random submission, so it does not characterize every option.

The SDK documents sequential submission as allowing better reuse; Random clears internal caches. This makes the caller's scheduling relevant to performance independently of algorithm choice. Precomputed bidirectional flow can be supplied rather than calculated during each request.

The [low-latency configuration](https://developer.apple.com/documentation/videotoolbox/vtlowlatencyframeinterpolationconfiguration) exposes a temporal grid: level 1 offers the midpoint; level 2 offers quarter, half and three-quarter positions. Higher levels can increase latency. Combined spatial/temporal mode is documented as 2× upscaling with a midpoint output. These are API restrictions, not measured speedups. Local configuration queries accepted these modes; the reported `numberOfInterpolatedFrames` getter returned zero for both requested temporal levels, so that getter alone is not treated as proof of the effective grid.

The buffer contracts are interface requirements, not proof of internal compute precision or HDR handling. [public-configs.json](public-configs.json) includes source/destination attributes and acceptance results.

A separate synthetic low-latency midpoint experiment completed 2,000 successful requests in a bounded sampling loop. Its active work is in **VideoProcessing**, on `com.apple.VideoProcessing.VideoInterpolationQueue`, through Espresso into Neural Engine evaluation. This is a third observed execution path. Most VideoProcessing symbols are unresolved: this capture does not establish whether the network internally estimates flow, its architecture, or model identity. The repeated pair is a functional/runtime probe, not a video quality or latency benchmark. See [inference results](low-latency-inference.json) and [runtime evidence](low-latency-runtime.json). Quarter phases and combined upscaling were queried as configurations, not rendered.

## Other macOS facilities

MetalFX also has frame interpolation, but it targets rendered applications/games: the app provides rendered frames, motion vectors and depth. That is a materially different input contract from estimating motion from ordinary video frames, and it was not part of the Compressor render comparison. See [Apple's MetalFX explanation](https://developer.apple.com/videos/play/wwdc2025/211/).

Compressor's nearest-frame, frame-blending and older optical-flow modes are separate choices. Findings about Best ML should not be applied to those modes. The bundled ProRes RAW denoising/fusion models are also unrelated to this comparison.

## Limits and next discriminating experiment

The earlier matched movies differ beyond repeat-run noise, including at source-aligned positions, but those differences still include color conversion, preprocessing and lossy encoding. No measured speed or visual-quality winner is established. A direct capture of Compressor's FRC buffer formats and synthesis phases is needed before assigning the pixel difference to one specific stage.

The strongest next comparison is to capture or reproduce equivalent FRC/VE inputs, separate the motion fields from the final synthesis, and test motion estimation and synthesis independently. That would distinguish differences in flow accuracy from differences in handling conflicts, holes and occlusions. iOS and MetalFX require separate experiments.

## Reproduce the public configuration query

```sh
mkdir -p research/local/2026-12-15-approaches
clang -fobjc-arc -framework Foundation -framework VideoToolbox \
  -framework CoreVideo -framework CoreMedia tools/probe_vt_configs.m \
  -o research/local/2026-12-15-approaches/probe_vt_configs
research/local/2026-12-15-approaches/probe_vt_configs
```

The synthetic request probe can be built with the same framework flags, replacing the source with `tools/probe_vt_low_latency.m` and the output filename with `probe_vt_low_latency`. It runs for at most 2,000 requests or roughly six seconds of completed-request loop time, plus model setup. For graph inspection without copying model assets:

```sh
python3 tools/inspect_espresso_resources.py --output /tmp/apple-resources.json
```

Run with normal macOS framework access. The probe emits JSON and does not modify the installed app/frameworks. This research uses local file inspection and Apple's `sample` utility; it is not a decompiled full implementation.
