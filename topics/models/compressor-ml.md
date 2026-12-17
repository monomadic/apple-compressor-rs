---
id: 20261002-compressor-ml
title: Compressor machine learning and model locations
tags: [models, coreml, reverse-engineering]
related: []
---

# Compressor 5.0 (445222): ML and model locations

Inspected read-only on 2026-10-02 at `/Applications/Compressor Creator Studio.app/Contents`.

Apple documents **Best (Machine Learning)** retiming as bidirectional ML optical flow on Apple silicon. Resizing is separately documented as nearest pixel, linear, Gaussian, Lanczos 2/3, bicubic and Anti-aliased (Best); no ML super-resolution option is documented. Source: https://support.apple.com/en-sg/guide/compressor/cpsrf37281f4/mac

The arm64 slice of bundled `Frameworks/Helium.framework/Versions/A/Helium` weak-links `/System/Library/PrivateFrameworks/FRC.framework/Versions/A/FRC` and imports `FRCFrameInterpolator`, `FRCFrameSynthesizer`, and `FRCOpticalFlowEstimator`. Helium and HeliumSenso contain FRC retiming, optical-flow and synthesis diagnostics. This is strong static evidence for an OS-framework interpolation implementation; no runtime job was traced.

Model assets are present outside the app under `/System/Library/PrivateFrameworks/FRC.framework/Versions/A/Resources/`:

- `NetworksOrig/`: Espresso graphs, shapes and weights for `optical_flow_feature_extractor_pyrlite`, `optical_flow_estimation_pyrlite_stage1` through `stage5`, `flow_adaptation_feature_extractor` and `flow_adaptation_decoder`.
- `Networks/`: `synthesis_net_GridNet_pyrlite.espresso.net`, shape data and H13–H18 compiled `.espresso.hwx` variants.

Exact runtime model/variant selection is not verified. Do not equate filename hints with a recovered full architecture.

Eight actual `.mlmodelc` directories (excluding symlink aliases) are inside the app, under `Extensions/AppleProResRAWProcessor.appex/Contents/Frameworks/ProResRAWConversionVDD.framework/Versions/A/PlugIns/AppleRawConversionVDD.prrplugin/Contents/Resources/`. They comprise four shape variants each of `VDDv2_DenoiseFP32` and `VDDliteV1_2Fusion`. Metadata shows raw/sigma_map and his_raw/ref_raw inputs respectively, TorchScript source and convolutional networks. These are RAW processing assets, not evidence of a general video upscaler. They include model.mil, metadata and weights/weight.bin.

Evidence: `../../evidence/compressor-ml-survey.json` records binary/model hashes and FRC imports. No separate interpolation or super-resolution model bundle was identified inside Compressor.

## FRC consumers on this Mac (2026-10-02)

A `dyld_info -linked_dylibs -all_dir /Applications` scan found four directly linked arm64 images: Helium and HeliumSenso in Compressor Creator Studio and Final Cut Pro.app. This is a static dependency inventory, not proof that every app session exercises the feature.

The arm64e shared-cache dependency scan found one direct system consumer, DeepVideoProcessingCore.framework. It imports FRCFrameSynthesizer, FRCOpticalFlowEstimator and FRCOpticalFlowEstimatorConfiguration. VideoEffect.framework links to DeepVideoProcessingCore and imports DVPFrameRateConversionConfiguration/Parameters, DVPOpticalFlowConfiguration/Parameters, FRCProcessor and OpticalFlowProcessor.

VideoToolbox dynamically loads VideoEffect.framework (confirmed by dyld_info -dlopens), and contains VEFrameProcessor and VEFrameRateConversionConfiguration/Parameters class-name strings. Together these establish strong static evidence for the public VideoToolbox frame-processing path reaching FRC through VideoEffect and DeepVideoProcessingCore. This strengthens the earlier comparison: the frameworks share an implementation dependency, although identical model selection, quality settings and pixel output remain untested.

Consumer chain: VideoToolbox → VideoEffect → DeepVideoProcessingCore → FRC. Pro-app chain: Compressor/Final Cut Pro → Helium/HeliumSenso → FRC.

Direct consumer count is not end-user app count: apps can use VideoToolbox indirectly, and dlopen consumers do not appear in ordinary link tables. This scan does not establish Photos, QuickTime, Safari, FaceTime or third-party apps as active FRC users.

Evidence: `../../evidence/frc-app-consumers.txt`, `../../evidence/frc-system-consumer-chain.json`, and `../../evidence/macos-linked-dylibs.txt`.
