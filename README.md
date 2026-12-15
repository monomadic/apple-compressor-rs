# apple-compressor-rs

Research into Apple Compressor's machine-learning frame interpolation and the macOS frameworks and model assets behind it.

This repository currently contains research notes, inspection evidence, and a model inventory. There is no Rust crate, command-line tool, or standalone inference implementation yet; there is nothing to build or run here.

## What the research establishes

The [October 2, 2026 inspection](topics/models/compressor-ml.md) examined Compressor 5.0 (445222) and the installed macOS frameworks:

- Compressor's Helium frameworks import frame interpolation, optical-flow, and synthesis classes from the private FRC framework.
- Static dependency evidence also connects VideoToolbox to FRC through VideoEffect and DeepVideoProcessingCore.
- The system FRC resources contain optical-flow, adaptation, and frame-synthesis assets.
- Compressor includes eight compiled Core ML bundles for ProRes RAW denoising and fusion. These are separate from frame interpolation.

These findings describe the inspected installation. They do not prove runtime model selection, identical Compressor and VideoToolbox output, a recovered full model architecture, or general-purpose ML upscaling. No Compressor runtime job was traced in this research.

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

The next research steps are runtime tracing of a controlled interpolation job, identification of the selected model variants, and matched comparisons with VideoToolbox output. Standalone inference and a Rust interface remain future implementation work. Record new findings with the inspected software versions, commands, and evidence, and distinguish observations from hypotheses.
