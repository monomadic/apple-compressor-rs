# Apple Compressor model assets

Copied from installed Compressor 5.0 (445222) and this Mac’s system FRC framework.

- `frc/NetworksOrig/`: optical-flow and adaptation Espresso graphs, shapes and weights.
- `frc/Networks/`: synthesis graph, shapes and hardware-compiled variants.
- `frc/`: supporting configuration, version metadata and Metal library.
- `prores-raw/`: eight compiled Core ML RAW denoising/fusion bundles from Compressor.
- `manifest.json`: original paths, sizes and SHA-256 hashes; all copies verified.

FRC assets come from macOS, not the Compressor app bundle. RAW models are separate from interpolation. These assets alone do not establish standalone inference or exact runtime variant selection. Source filesystem flags were not preserved.

## Local storage

The model assets live outside this repository at `~/.local/share/models/apple-compressor/`. The paths above and the `path` entries in `manifest.json` are relative to that directory. Only this documentation and the provenance manifest are kept in Git.
