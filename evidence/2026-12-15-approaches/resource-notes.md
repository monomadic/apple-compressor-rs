# Installed interpolation resources and sampled processing stages

Inspection: 2026-12-15, macOS 26.5 (25F71). Sources: the installed FRC and DeepVideoProcessingCore framework resource directories, plus the successful December 15 Compressor and VideoToolbox runtime samples. [resource-comparison.json](resource-comparison.json) records source hashes, decoded graph summaries, structural comparisons, and selected sample lines.

## What is directly established

The `.espresso.net` and `.espresso.shape` files inspected are **compressed, readable graph data**, not encrypted graphs. Their `pbze` wrapper contains an LZFSE stream at offset 28 (`bvx2` or `bvxn` block magic). Apple's `libcompression` decodes all 32 inspected graph/shape files to JSON-like text; decompressed byte lengths match the wrapper. Some DVP graphs contain trailing commas, removed solely for parsing. This does not establish the encoding or encryption status of every `.hwx` or weight section.

FRC contains eight flow/adaptation graph bundles and a separate synthesis graph. DVP contains seven flow/adaptation bundles named `rev2`; its inspected `Networks` directory is empty. File presence is not proof of per-request selection, and resource `rev2` is not the same numbering as public VideoToolbox API `Revision1` or `Revision2`.

| Component | FRC resource | DVP resource | Structural observation |
| --- | --- | --- | --- |
| Optical-flow feature extraction | 10 convolutions + 10 activations | Same operation counts | Same layer structure after excluding weight references and debug fields |
| Optical-flow estimation stages 2–5 | Each has 6 convolutions + 5 activations; stages 3–5 also concatenate | Same | Same normalized layer structure and byte-identical shape files |
| Flow stage 1 | Present | No corresponding file in inspected directory | Does not alone prove runtime omits that scale |
| Flow-adaptation feature extraction | 4 convolutions + 4 activations | Same | Same normalized structure and byte-identical shape file; weights differ |
| Flow-adaptation decoder | 6 convolutions + 5 activations + concatenation | 8 convolutions + 7 activations + concatenation | Different graph depth |
| Frame synthesis | GridNet-named graph with 41 convolutions, 2 deconvolutions, 33 activations, 11 elementwise operations and 2 concatenations; H13–H18 compiled assets | No corresponding graph in inspected DVP resource directories | Runtime sample is needed to describe the selected synthesis method |

The shape files for the feature extractor, stages 2–5, and adaptation feature extractor are byte-identical across the two directories. **No matched weight file is byte-identical.** These are strong signs of related model structure with changed parameters/storage, not evidence of unrelated architectures or identical outputs.

FRC graph convolution fields use `blob_weights_f16`. The DVP optical-flow feature extractor, stages 2–5 and adaptation decoder instead contain `quantization_lut_weights_blob` and `quantization_ranges_blob` on most convolutions, with some ordinary `blob_weights` references. The adaptation feature extractor retains `blob_weights_f16`. This directly establishes quantized weight references in the packaged DVP graphs, without establishing bit width, palette scheme, runtime arithmetic precision, or which packaged file a particular request loaded.

The `.weights` files total 6,734,464 bytes in FRC versus 3,073,792 in DVP. This is a directory inventory, **not** a complete model-memory or performance comparison: the stage inventory differs, and FRC's separately compiled synthesis is excluded. As a more comparable example, stage 2 weight storage is 931,968 versus 472,576 bytes with matching normalized layer structure.

## What the sampled processing actually shows

Compressor's successful trace contains:

- Bidirectional flow estimation and image normalization in FRC.
- A feature pyramid warped using forward and backward flow.
- `SynthesisGridNet` inference, GridNet output filtering, and blending with warped images/error maps.

The public VideoToolbox runner's successful trace contains:

- DVP `GenericFlow`, image registration/homography preprocessing, VE optical-flow estimation, and flow adaptation.
- Forward/backward flow-consistency maps and a residue pyramid.
- `synthesizeImageWithFlowSplattingFromFirstImage:...`, warp-pyramid encoding, and pyramid-layer blending.

This supports describing the tested Compressor mode as **learned synthesis over warped features with additional blending**, and the tested public API path as **learned motion estimation followed by flow splatting and pyramid blending**. The latter is not simply “non-ML”: its flow estimation includes learned graphs and the trace includes Espresso/Neural Engine work.

No `SynthesisGridNet` symbol appears in the public runner sample. That is a bounded negative result from statistical sampling and resource inspection, not proof that every public mode, device, or revision lacks learned synthesis. Similarly, seeing homography preprocessing in the public sample does not prove Compressor never performs comparable alignment outside the captured calls. Neither trace captures exact model filenames, tensor arguments, or synthesis phase values.

## Reproduce

```sh
python3 tools/inspect_espresso_resources.py --output /tmp/apple-resources.json
```

The tool reads installed resources, decodes graphs in memory, and writes only inventories and structural summaries. It optionally reads successful traces from `research/local/2026-12-15-midpoint`; use `--samples PATH` for another capture directory. It refuses to overwrite an existing report. A second run reproduced every original file hash, graph summary, and paired structural comparison. No model binary or full decompressed graph was added to Git.
