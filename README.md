# apple-compressor-rs

Research into Apple Compressor's machine-learning frame interpolation and the macOS frameworks and model assets behind it.

This repository contains research notes, inspection evidence, comparison tools, a model inventory, and [`crates/frc`](crates/frc), a Rust crate that drives macOS's own FRC.framework interpolator (optical flow + synthesis) through objc2. The crate bundles no Apple code or models; it loads the framework that ships with macOS. `cargo build --release -p frc` builds it and its `frc-interp` parity CLI. It is verified on macOS 26.5 (25F71) only.

The repository now includes a Python [movie comparison tool](tools/compare_movies.py). It analyzes existing renders using FFmpeg/ffprobe; it does not implement interpolation. See the [first runtime experiment](evidence/2026-12-15-midpoint/REPORT.md) for reproduction commands and results.

## What the research establishes

The [October 2, 2026 inspection](topics/models/compressor-ml.md) examined Compressor 5.0 (445222) and the installed macOS frameworks:

- Compressor's Helium frameworks import frame interpolation, optical-flow, and synthesis classes from the private FRC framework.
- Static dependency evidence also connects VideoToolbox to FRC through VideoEffect and DeepVideoProcessingCore.
- The system FRC resources contain optical-flow, adaptation, and frame-synthesis assets.
- Compressor includes eight compiled Core ML bundles for ProRes RAW denoising and fusion. These are separate from frame interpolation.

These findings describe the inspected installation. They do not prove runtime model selection, identical Compressor and VideoToolbox output, a recovered full model architecture, or general-purpose ML upscaling. No Compressor runtime job was traced in that October survey.

The subsequent [December 15 runtime experiment](evidence/2026-12-15-midpoint/REPORT.md) observed Compressor using FRC optical flow and synthesis, while the tested VideoToolbox revision-1 path used VE implementations inside DeepVideoProcessingCore. Outputs differed beyond repeat variation. Exact model selection and the cause of the pixel differences remain unresolved; the October static dependency survey alone does not establish a shared active implementation.

The [approach comparison](evidence/2026-12-15-approaches/REPORT.md) further identifies Compressor's learned GridNet synthesis versus the tested editing converter's flow-splatting synthesis, related motion-model structures with different weight storage, and a separate VideoProcessing path for low-latency interpolation. It includes resource-inspection tools and public API probes; it does not establish a quality or speed winner.

The [direct Espresso experiment](evidence/2026-12-16-espresso-direct/REPORT.md) loads the copied FRC graphs without FRC.framework through the private Espresso API and reproduces FRC's network outputs bit for bit on the Neural Engine. It also rebuilds FRC's optical flow without the framework. GridNet runs only from its precompiled Neural Engine blob, and the construction of its inputs and its post-processing remain undecoded; pixel parity with Compressor is not established.

## Repository map

| Path | Purpose |
| --- | --- |
| [INDEX.md](INDEX.md) | Research entry points |
| [topics/models/compressor-ml.md](topics/models/compressor-ml.md) | Findings, provenance, and unresolved questions |
| [evidence/](evidence/) | Binary inspection results, dependency scans, and hashes |
| [models/apple-compressor/README.md](models/apple-compressor/README.md) | Model families and local storage layout |
| [models/apple-compressor/manifest.json](models/apple-compressor/manifest.json) | Source paths, relative asset paths, sizes, and SHA-256 hashes |
| [AGENTS.md](AGENTS.md) | Guidance for contributors and coding agents |

## Local model storage

Model assets are stored outside the repository:

```text
~/.local/share/models/apple-compressor/
├── frc/
│   ├── Networks/
│   └── NetworksOrig/
└── prores-raw/
```

The manifest's `path` entries are relative to that directory; `source` records the original installed location. Git retains only the inventory and documentation, not the model assets. A clone does not include models, and the repository currently has no download or extraction command.

To verify an existing local copy, run this from the repository root with Python 3:

```sh
python3 - <<'PY'
import hashlib
import json
from pathlib import Path

root = Path.home() / '.local/share/models/apple-compressor'
manifest = json.loads(Path('models/apple-compressor/manifest.json').read_text())
failures = []
for entry in manifest['files']:
    path = root / entry['path']
    if not path.is_file():
        failures.append(f"Missing: {entry['path']}")
        continue
    data = path.read_bytes()
    if len(data) != entry['bytes'] or hashlib.sha256(data).hexdigest() != entry['sha256']:
        failures.append(f"Mismatch: {entry['path']}")
if failures:
    raise SystemExit('\n'.join(failures))
print(f"Verified {len(manifest['files'])} files")
PY
```

The unrelated Wan/MLX video-generation experiment has moved to `~/src/wan22-mlx` and is outside this project's scope.

## Continuing the work

The next research steps are capturing Compressor's frame-buffer formats and synthesis phases, explaining the source-aligned pixel differences, and identifying the selected model variants. Initial runtime traces and movie comparisons are recorded in the December report. A Rust interface to FRC.framework now exists (`crates/frc`, see the [split API report](evidence/2026-12-16-frc-split-api/REPORT.md)); framework-free inference remains research work. Record new findings with the inspected software versions, commands, and evidence, and distinguish observations from hypotheses.
