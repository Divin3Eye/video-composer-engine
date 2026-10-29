# Style targets (general-purpose editor)

VCE is a **balanced, all-in-one compositing engine**. It is not tuned around any single YouTuber or niche. The edit-plan schema and CPU compositor aim to cover many common short-form and long-form styles via the same primitives (layers, parenting, keyframes, blend modes, masks, adjustment effects, optional audio).

3D character/world work is **deferred**. Prefer 2D / 2.5D (parallax, cards, shadows) where depth is needed.

## Capability primitives (engine)

These are style-agnostic building blocks. Presets compose them; they do not redefine the engine.

| Primitive | Status (v0) | Notes |
|-----------|-------------|-------|
| Video / image / solid / shape / text / null / adjustment layers | **v0** | Demo uses all except image |
| Parenting + transform keyframes + easing | **v0** | Null → text demo |
| Blend modes (normal/multiply/screen/add/…) | **partial** | normal/screen/add used |
| Color grade, vignette, blur, glow | **partial** | grade + vignette in demo |
| Masks (rect/ellipse) | **schema** | raster path thin |
| Text animators (per-word/char pop/slide) | **roadmap** | layer-level text first |
| Motion blur on transforms | **roadmap** | |
| Speed ramps / time remap on video | **roadmap** | `source_in`/`source_out` only today |
| Drop shadow | **roadmap** | effect type |
| Track mattes | **roadmap** | |
| Film grain / LUT / light leak | **roadmap** | grain+LUT as effects |
| Audio / SFX layers synced to keyframes | **roadmap** | assets kind=audio exists |
| Letterbox / pillarbox | **roadmap** | output + overlays |
| Whip / punch-in as plan patterns | **preset** | not special-cased in engine |

## Example presets (not design centers)

Presets are JSON plan templates under `docs/presets/` (and later `examples/presets/`). Each is optional inspiration for AI plan writers.

1. **vlog** — punch-ins, captions, soft grade, jump cuts  
2. **documentary** — lower-thirds, letterbox, restrained grade, dissolves  
3. **podcast_clip** — waveform/solid backdrop, big captions, name plates  
4. **gaming** — HUD-safe overlays, kill-text pops, saturation boost  
5. **minimal_corporate** — clean sans, soft shadows, slow fades, brand color accent  
6. **kinetic_social** *(includes “creator essay” / Gadzhi-adjacent looks)* — word-by-word type, accent keyword color, screen shapes, whoosh-timed SFX; **one preset among peers**, not the product north star  

## Demo policy

The default `examples/demo_ep3.plan.json` stays **neutral/mixed**: source footage + mild grade window + parented title + blended shape. It intentionally does **not** chase a single influencer look. Style-specific showcases live under presets when added.

## Roadmap (schema / engine extensions)

When extending schema, keep names generic (`text_animator`, `motion_blur`, `time_remap`, `drop_shadow`, `track_matte`, `grain`, `lut`, `audio_layer`). Do not add influencer-named effect types.
