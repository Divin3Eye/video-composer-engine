# Architecture

## Pipeline

```
edit_plan.json
      |
      v
 [ load/parse ]  vce-engine::plan
      |
      v
 [ validate ]    vce-schema::validate_plan
      |
      v
 [ decode ]      vce-engine::decode (ffprobe/ffmpeg CLI)
      |
      v
 [ composite ]   vce-engine::compose (CPU now, GPU later)
      |
      v
 [ encode ]      vce-engine::encode (ffmpeg CLI)
      |
      v
    out.mp4
```

`vce-engine::render::render_plan` is the top-level entry point. It loads the plan, validates it, computes the effective duration (`output.duration_seconds` or the furthest layer `out`), runs the compositor, and invokes the encoder.

## Edit plan model

- The root object is versioned with `schema_version` (`0.1.0`).
- `layers[]` is flat. Render order comes from `z_order` (higher renders on top).
- Times are seconds; `in` is inclusive and `out` is exclusive.
- `parent_id` creates a transform hierarchy. Parent transforms multiply into children (`parent -> child`).
- `keyframes` map property paths (for example `transform.x`) to time/value/easing samples.
- Shapes and solids accept `width` / `height` keyframes (resampled per frame); transform scale keyframes remain the cheaper path for progress bars and wipes.
- Text supports `background` / `background_padding` for caption pills, `letter_spacing` in pixels, and `line_height` as a `font_size` multiplier for `\n`-separated lines.
- `vei` is optional pass-through metadata. The engine never invents VEI facts.

## Module map

| Crate | Module | Responsibility |
| --- | --- | --- |
| `vce-schema` | `lib.rs` | Serde types, enums, `validate_plan`, embedded JSON Schema |
| `vce-engine` | `plan` | Read/parse plans and format validation errors |
| `vce-engine` | `decode` | `ffprobe` metadata probing; frame extraction later |
| `vce-engine` | `compose` | `FrameBuffer`, `CompositorBackend`, `CpuCompositor` |
| `vce-engine` | `encode` | `ffmpeg` solid-color placeholder encode |
| `vce-engine` | `render` | End-to-end render pipeline |
| `vce-engine` | `gpu` | Placeholder for the future GPU backend |
| `vce-cli` | `main.rs` | `vce render <plan> -o <out> [--validate-only]` |

## Why the ffmpeg CLI

v0 uses `ffmpeg`/`ffprobe` subprocesses instead of `ffmpeg-next` to keep builds portable: no native headers, pkg-config paths, or link-time FFmpeg coupling. The process boundary is isolated in `decode` and `encode`, so a native backend can replace it later.

## CPU compositor

`CpuCompositor` implements `CompositorBackend`:

```rust
pub trait CompositorBackend {
    fn composite_frame(&mut self, ctx: &CompositeContext<'_>, frame: &mut FrameBuffer) -> Result<()>;
}
```

v0 clears each `FrameBuffer` to the plan background color. The next increment adds asset decode, transforms, keyframe evaluation, masks, blend modes, and effects in z-order. Adjustment layers will apply effects to the composite below them.

## Future GPU backend

`gpu.rs` is a stub (`// GPU backend later.`). A GPU implementation will implement the same `CompositorBackend` trait, keeping plan parsing, validation, and encoding unchanged. GPU work is not started, and 3D is deferred indefinitely.

## Styles and presets

See [style-targets.md](style-targets.md). The compositor is general-purpose; cinematic, vlog, gaming, podcast, and kinetic-social looks are plan/preset concerns, not separate engine modes. 3D remains deferred.
