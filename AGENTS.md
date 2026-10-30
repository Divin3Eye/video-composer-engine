# Agent Guide — Video Composer Engine

## Scope

- This repository is a Rust workspace. Work only inside it.
- 3D is **deferred indefinitely**. Do not add 3D nodes, cameras, meshes, or wgpu/3D renderers.
- The GPU compositor is a future backend; keep the `CompositorBackend` trait stable and leave `crates/vce-engine/src/gpu.rs` as a stub until explicitly asked.

## Layout

- `crates/vce-schema` — edit-plan types, validation, embedded JSON Schema.
- `crates/vce-engine` — plan loading, decode/probe, CPU compositor, encode, render pipeline.
- `crates/vce-cli` — the `vce` binary.
- `schemas/edit_plan.schema.json` — canonical draft 2020-12 schema (versioned).
- `examples/` — sample plans used for smoke tests and demos.
- `docs/architecture.md` — pipeline and module map.

## Conventions

- Stable Rust, edition 2021, workspace dependencies in the root `Cargo.toml`.
- Prefer the `ffmpeg` and `ffprobe` CLIs over native FFmpeg bindings in v0.
- Keep plan times in seconds. `in` is inclusive, `out` is exclusive.
- Layers are a flat `layers[]` list; render order is `z_order` (higher on top).
- Defaults: `opacity = 1`, `blend_mode = "normal"`, transform identity with centered anchor (`0.5`, `0.5`).
- Run `cargo fmt` and `cargo test` before declaring work done. Do not commit or push unless explicitly asked.
- Use OpenCode/cargo tooling from the workspace root.

## Extending layer types

1. Add the variant to `LayerType` in `vce-schema`.
2. Add any type-specific fields to `Layer` (or a new `#[serde(flatten)]` struct if the field set grows large).
3. Add validation in `validate_layer` with a stable `code` and a JSON-pointer-like `path`.
4. Update `schemas/edit_plan.schema.json` (`$defs.layer`) to match exactly.
5. Add valid/invalid schema tests.
6. Implement rendering in `vce-engine` behind `CompositorBackend`; do not leak backend details into the schema crate.

## Extending effects

1. Add the variant to `EffectType`.
2. Declare required `params` keys in `EffectType::required_params`.
3. Document each key's meaning and units in this file and in `docs/architecture.md`.
4. Update the schema enum and add validation tests for missing/extra keys.
5. Implement the effect in the CPU compositor in z-order; keep it deterministic.

Current required effect params:

- `color_grade`: `exposure`, `contrast`, `saturation`
- `curves`: `points`
- `lut`: `asset_id` (must reference an asset of kind `lut`)
- `gaussian_blur`: `sigma`
- `glow`: `intensity`, `radius`
- `vignette`: `amount`
- `chromatic_aberration`: `amount` (pixels of R/B channel split horizontally; G stays)

## Keyframes: zoom punch and camera shake

`zoom_punch` and `camera_shake` do not need dedicated effect types. Use transform
keyframes, which compose already samples per layer (including keyframes on parent
nulls, at the same timeline time):

- Zoom punch: keyframe `transform.scale_x` and `transform.scale_y` together
  (for example `1.0` at `t=0`, `1.4` at `t=0.15`, `1.0` at `t=0.35`, all
  `ease_out`). Scale is centered on `transform.anchor_x/anchor_y` (`0.5`, `0.5`).
- Camera shake: keyframe `transform.x` and `transform.y` with small, rapidly
  alternating values in canvas pixels (for example `-6`, `5`, `-4`, `3` over a
  few frames) and `easing: "linear"`.
- Keyframe times are seconds relative to the layer's `in`; values clamp to the
  first/last keyframe outside the keyed range.
- For a whole-scene punch or shake, parent the layers to a `null` layer and
  keyframe the null's transform.

## Motion graphics: captions, callouts, progress bars

- Progress bars/wipes: prefer transform scale keyframes (`transform.scale_x` /
  `transform.scale_y`), which work on any layer and keep the raster cached. Shapes
  and solids also accept `width` / `height` keyframes; those resample the raster
  per frame, so set `transform.anchor_x = 0` (and a matching `transform.x`) when a
  bar should grow from its left edge.
- Captions: text layers may set `background` (`#RRGGBB`) and `background_padding`
  (pixels) for an auto-fit pill/box behind the glyphs. `letter_spacing` is in
  pixels; `line_height` is a multiplier of `font_size` (default `1.2`) and applies
  to `\n`-separated lines. For richer cards, compose a `shape` under `text` and
  give both the same `parent_id` so they slide/fade together.
- Callout cards: use a `null` rig with keyframes and parent the card shape + text
  to it; render order still comes from `z_order`.
- SFX: short `audio` layers with `source_in` / `source_out`, `volume`, and `volume`
  keyframes are supported by the audio mix pass; keep layer times on the same
  seconds timeline as visuals.

## VEI facts

- VEI metadata is optional and opaque to the engine.
- **Never invent VEI facts.** Only pass through `measurement_refs` values supplied by the plan.
- Do not resolve, guess, or synthesize `measurement_id`, `video_id`, or timestamps.

## Validation rules to preserve

- Unique asset and layer ids.
- `in < out`, both finite; `in >= 0`.
- `parent_id` must exist and must not form a cycle.
- Asset references must resolve and match the expected kind.
- `z_order` is an integer.
- `opacity` is within `0..=1`.
- Enums are closed; unknown values fail parsing.

## Styles

Read `docs/style-targets.md`. The engine is general-purpose; do not specialize core code or demos around a single creator style. Add looks as presets.
