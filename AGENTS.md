# Working in apple-compressor-rs

## Scope and starting points

- Read `README.md`, `INDEX.md`, and the relevant topic notes before changing the project.
- This is currently a research repository, not an implemented Rust library. Do not invent build commands, supported APIs, benchmarks, or runtime capabilities.
- Keep the focus on Apple Compressor, FRC, related macOS processing frameworks, and the inventoried RAW models. The Wan/MLX experiment lives separately at `~/src/wan22-mlx`.

## Model assets

- Keep model binaries and copied model bundles outside Git, under `~/.local/share/models/apple-compressor/`.
- Under `models/apple-compressor/`, track only `README.md` and `manifest.json`. Preserve the ignore rules that enforce this layout.
- Keep original source paths, byte sizes, and SHA-256 hashes in the manifest. Its asset paths are relative to the external model directory.
- Verify hashes after copying or relocating assets. Do not alter installed application or system framework files during inspection.
- Do not add virtual environments, caches, generated media, or `.DS_Store` files to Git.

## Research standards

- Separate directly observed facts, static evidence, inferences, and unresolved questions.
- Record inspection dates, application/build and OS versions when available, architecture, commands, and evidence paths for new findings.
- Static imports do not establish execution, exact model selection, or pixel equivalence. Model filenames do not establish a recovered architecture.
- Keep RAW denoising/fusion, frame interpolation, and resizing claims distinct.
- Preserve original evidence. Put new inspections in clearly named files and link them from the topic notes and index.
- Do not present an old installation survey as a current verification.

## Validation and Git

- For documentation changes, check relative links, JSON syntax where applicable, and consistency with the recorded evidence. No build or test suite exists yet.
- Run the README's hash check when changing the model inventory or relocating assets.
- Inspect Git status before editing. Preserve unrelated working-tree and staged changes; stage explicit paths, never `git add -A`.
- Commit files changed for the task with a descriptive message and push to origin if possible, as instructed by the user. Do not silently substitute another remote when origin is absent or override an approval rejection.
- Rewrite history or delete Git snapshot references only when explicitly authorized. Do not claim that removing a file from the current tree also purged its historical objects.
