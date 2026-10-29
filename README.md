# Video Composer Engine

Rust v0 foundation for a JSON-driven video compositor. An edit plan describes output settings, assets, and a flat list of layers. The engine validates the plan and renders a placeholder MP4; real layer compositing lands in the next increment.

## Requirements

- Stable Rust (1.85+)
- `ffmpeg` and `ffprobe` on `PATH`

## Build and test

```sh
cargo build
cargo test
```

## Usage

```sh
cargo run -p vce-cli -- render examples/demo_ep3.plan.json -o out/demo_ep3.mp4
cargo run -p vce-cli -- render examples/demo_ep3.plan.json --validate-only
```

The CLI exits nonzero when the plan fails validation.

## Workspace

- `crates/vce-schema` — edit-plan types, validation, embedded JSON Schema export.
- `crates/vce-engine` — plan loading, ffprobe decode helper, CPU compositor, ffmpeg encode, render pipeline.
- `crates/vce-cli` — `vce` binary.
- `schemas/edit_plan.schema.json` — versioned JSON Schema draft 2020-12.
- `docs/architecture.md` — pipeline, module map, and future GPU notes.

## v0 limitations

- Rendering writes a solid background-color clip for the plan duration; layers are validated but not yet rasterized.
- Encoding and probing use the `ffmpeg`/`ffprobe` CLIs to avoid native linking complexity.
- No GPU backend and no 3D. Both are intentionally deferred.
