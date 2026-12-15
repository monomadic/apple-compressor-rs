# Interpolators research

- [Differences in interpolation approach](evidence/2026-12-15-approaches/REPORT.md) — learned synthesis versus flow splatting, model-resource comparison, and editing versus low-latency public APIs.

- [Running FRC's Espresso graphs directly](evidence/2026-12-16-espresso-direct/REPORT.md) — standalone Espresso loading of all FRC networks (bit-identical to FRC), a FRC-free optical-flow pipeline, GridNet's precompiled-only weights, and comparison with Compressor's midpoint.

- [First runtime comparison](evidence/2026-12-15-midpoint/REPORT.md) — live Compressor and VideoToolbox call paths, repeated 24→48 fps renders, and same-rate controls.

- [Compressor ML and model locations](topics/models/compressor-ml.md) — Compressor 5.0 ML retiming, macOS FRC model assets, bundled RAW models, and resizing distinction.
- [Inspection evidence](evidence/compressor-ml-survey.json) — binary/model hashes and FRC imports.
- [Apple Compressor model inventory](models/apple-compressor/README.md) — FRC and ProRes RAW inventory and source hashes; assets stored in `~/.local/share/models/apple-compressor/`.
