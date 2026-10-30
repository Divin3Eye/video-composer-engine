//! CPU compositor.
//!
//! Rendering happens in z-order: background clear, then every active layer
//! (including adjustment layers) from lowest to highest `z_order`. Layers are
//! rasterized into a local RGBA buffer, effects and masks are applied in local
//! space, then the result is transformed and blended onto the destination.
//!
//! Coordinate system: `transform.x` / `transform.y` are canvas-relative offsets
//! from the output center (positive y points down). Parent transforms compose
//! before the child transform, so a null parent moving horizontally drags its
//! children with it.

use anyhow::Result;
use std::collections::HashMap;
use std::sync::Arc;
use vce_schema::{
    parse_hex_color, BlendMode, Easing, Keyframe, Layer, LayerType, Mask, MaskType, Output, Plan,
    TextAlign, Transform,
};

use crate::decode::FrameDecoder;
use crate::effects;
use crate::font::glyph_rows;

/// RGBA8 frame buffer used by all compositor backends.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FrameBuffer {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

impl FrameBuffer {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgba: vec![0; width as usize * height as usize * 4],
        }
    }

    /// Fill the whole frame with an opaque `#RRGGBB` color.
    pub fn clear(&mut self, color: &str) {
        let rgb = parse_hex_color(color).unwrap_or(0);
        let r = ((rgb >> 16) & 0xff) as u8;
        let g = ((rgb >> 8) & 0xff) as u8;
        let b = (rgb & 0xff) as u8;
        for pixel in self.rgba.chunks_exact_mut(4) {
            pixel[0] = r;
            pixel[1] = g;
            pixel[2] = b;
            pixel[3] = 255;
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = (y as usize * self.width as usize + x as usize) * 4;
        [
            self.rgba[idx],
            self.rgba[idx + 1],
            self.rgba[idx + 2],
            self.rgba[idx + 3],
        ]
    }
}

/// Everything a backend needs to render one frame.
pub struct CompositeContext<'a> {
    pub plan: &'a Plan,
    pub time: f64,
}

/// Pluggable compositor interface. A GPU implementation can be added later
/// without changing the render pipeline.
pub trait CompositorBackend {
    fn composite_frame(&mut self, ctx: &CompositeContext<'_>, frame: &mut FrameBuffer) -> Result<()>;
}

/// CPU backend.
pub struct CpuCompositor {
    background: String,
    width: u32,
    height: u32,
    decoder: FrameDecoder,
    static_rasters: HashMap<String, Arc<LayerRaster>>,
}

impl CpuCompositor {
    /// Create a backend without asset decoding (useful for unit tests and
    /// solid/text-only plans).
    pub fn new(output: &Output) -> Self {
        Self {
            background: output.background().to_string(),
            width: output.width,
            height: output.height,
            decoder: FrameDecoder::empty(),
            static_rasters: HashMap::new(),
        }
    }

    /// Create a backend wired to the plan's assets and lazy ffmpeg decoding.
    pub fn from_plan(plan: &Plan) -> Self {
        Self {
            background: plan.output.background().to_string(),
            width: plan.output.width,
            height: plan.output.height,
            decoder: FrameDecoder::new(&plan.assets),
            static_rasters: HashMap::new(),
        }
    }
}

impl CompositorBackend for CpuCompositor {
    fn composite_frame(&mut self, ctx: &CompositeContext<'_>, frame: &mut FrameBuffer) -> Result<()> {
        frame.clear(&self.background);

        let mut active: Vec<&Layer> = ctx
            .plan
            .layers
            .iter()
            .filter(|layer| is_active(layer, ctx.time))
            .collect();
        active.sort_by_key(|layer| layer.z_order);

        for layer in active {
            match layer.layer_type {
                LayerType::Null => {}
                LayerType::Adjustment => {
                    if let Some(effects_list) = &layer.effects {
                        let opacity = resolve_transform(ctx.plan, layer, ctx.time).opacity;
                        if opacity > 0.0 {
                            if opacity >= 1.0 {
                                effects::apply_effects(
                                    &mut frame.rgba,
                                    frame.width,
                                    frame.height,
                                    effects_list,
                                );
                            } else {
                                let original = frame.rgba.clone();
                                effects::apply_effects(
                                    &mut frame.rgba,
                                    frame.width,
                                    frame.height,
                                    effects_list,
                                );
                                blend_full_frame(&original, &mut frame.rgba, opacity);
                            }
                        }
                    }
                }
                LayerType::Audio => {}
                _ => {
                    let resolved = resolve_transform(ctx.plan, layer, ctx.time);
                    let speed = resolve_speed(ctx.plan, layer, ctx.time);
                    let Some(base) = self.rasterize(layer, ctx.time, speed)? else {
                        continue;
                    };
                    let world = world_matrix(
                        ctx.plan,
                        layer,
                        &resolved,
                        base.width,
                        base.height,
                        ctx.time,
                    );
                    let needs_edit = layer.effects.as_ref().map(|e| !e.is_empty()).unwrap_or(false)
                        || layer.mask.is_some();
                    if needs_edit {
                        let mut raster = (*base).clone();
                        if let Some(effects_list) = &layer.effects {
                            effects::apply_effects(
                                &mut raster.rgba,
                                raster.width,
                                raster.height,
                                effects_list,
                            );
                        }
                        if let Some(mask) = &layer.mask {
                            apply_mask(&mut raster, mask);
                        }
                        blend_raster(frame, &raster, &world, resolved.opacity, layer.blend_mode);
                    } else {
                        blend_raster(frame, &base, &world, resolved.opacity, layer.blend_mode);
                    }
                }
            }
        }
        Ok(())
    }
}

impl CpuCompositor {
    fn rasterize(
        &mut self,
        layer: &Layer,
        time: f64,
        speed: f64,
    ) -> Result<Option<Arc<LayerRaster>>> {
        let size_is_keyframed = matches!(layer.layer_type, LayerType::Solid | LayerType::Shape)
            && layer
                .keyframes
                .as_ref()
                .map(|frames| frames.contains_key("width") || frames.contains_key("height"))
                .unwrap_or(false);
        let cacheable = matches!(
            layer.layer_type,
            LayerType::Solid | LayerType::Shape | LayerType::Text
        ) && !size_is_keyframed;
        if cacheable {
            if let Some(cached) = self.static_rasters.get(&layer.id) {
                return Ok(Some(Arc::clone(cached)));
            }
        }
        let raster = match layer.layer_type {
            LayerType::Video | LayerType::Image => {
                let asset_id = layer
                    .asset_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("layer {} has no asset_id", layer.id))?;
                let source_time = layer.source_in.unwrap_or(0.0) + (time - layer.in_sec) * speed;
                let source_time = match layer.source_out {
                    Some(out) if source_time >= out => (out - 1e-6).max(0.0),
                    _ => source_time,
                };
                let decoded = self.decoder.frame_at(asset_id, source_time)?;
                LayerRaster {
                    width: decoded.width,
                    height: decoded.height,
                    rgba: decoded.rgba.clone(),
                }
            }
            LayerType::Solid => {
                let base_width = layer
                    .width
                    .filter(|v| *v > 0.0)
                    .unwrap_or(self.width as f64);
                let base_height = layer
                    .height
                    .filter(|v| *v > 0.0)
                    .unwrap_or(self.height as f64);
                let width = resolve_dimension(layer, "width", base_width, time)
                    .max(1.0)
                    .round() as u32;
                let height = resolve_dimension(layer, "height", base_height, time)
                    .max(1.0)
                    .round() as u32;
                let [r, g, b] = color_rgb(layer.color.as_deref().unwrap_or("#000000"));
                let mut rgba = vec![0_u8; width as usize * height as usize * 4];
                for px in rgba.chunks_exact_mut(4) {
                    px.copy_from_slice(&[r, g, b, 255]);
                }
                LayerRaster {
                    width,
                    height,
                    rgba,
                }
            }
            LayerType::Shape => {
                let width = resolve_dimension(layer, "width", layer.width.unwrap_or(1.0), time);
                let height = resolve_dimension(layer, "height", layer.height.unwrap_or(1.0), time);
                render_shape(layer, width, height)
            }
            LayerType::Text => render_text(layer),
            LayerType::Adjustment | LayerType::Null | LayerType::Audio => return Ok(None),
        };
        let raster = Arc::new(raster);
        if cacheable {
            self.static_rasters
                .insert(layer.id.clone(), Arc::clone(&raster));
        }
        Ok(Some(raster))
    }
}

fn is_active(layer: &Layer, time: f64) -> bool {
    time + 1e-9 >= layer.in_sec && time < layer.out
}

// ---------------------------------------------------------------------------
// Transforms and keyframes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy)]
struct Mat {
    a: f64,
    b: f64,
    c: f64,
    d: f64,
    e: f64,
    f: f64,
}

impl Mat {
    fn identity() -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: 0.0,
            f: 0.0,
        }
    }

    fn translate(x: f64, y: f64) -> Self {
        Self {
            a: 1.0,
            b: 0.0,
            c: 0.0,
            d: 1.0,
            e: x,
            f: y,
        }
    }

    fn scale(x: f64, y: f64) -> Self {
        Self {
            a: x,
            b: 0.0,
            c: 0.0,
            d: y,
            e: 0.0,
            f: 0.0,
        }
    }

    fn rotate_deg(deg: f64) -> Self {
        let (sin, cos) = deg.to_radians().sin_cos();
        Self {
            a: cos,
            b: sin,
            c: -sin,
            d: cos,
            e: 0.0,
            f: 0.0,
        }
    }

    /// `self * rhs`: apply `rhs` first, then `self`.
    fn mul(self, rhs: Self) -> Self {
        Self {
            a: self.a * rhs.a + self.c * rhs.b,
            b: self.b * rhs.a + self.d * rhs.b,
            c: self.a * rhs.c + self.c * rhs.d,
            d: self.b * rhs.c + self.d * rhs.d,
            e: self.a * rhs.e + self.c * rhs.f + self.e,
            f: self.b * rhs.e + self.d * rhs.f + self.f,
        }
    }

    fn apply(self, x: f64, y: f64) -> (f64, f64) {
        (self.a * x + self.c * y + self.e, self.b * x + self.d * y + self.f)
    }

    fn inverse(self) -> Option<Self> {
        let det = self.a * self.d - self.b * self.c;
        if det.abs() < 1e-12 {
            return None;
        }
        Some(Self {
            a: self.d / det,
            b: -self.b / det,
            c: -self.c / det,
            d: self.a / det,
            e: (self.c * self.f - self.d * self.e) / det,
            f: (self.b * self.e - self.a * self.f) / det,
        })
    }
}

#[derive(Debug, Clone, Copy)]
struct ResolvedTransform {
    x: f64,
    y: f64,
    scale_x: f64,
    scale_y: f64,
    rotation_deg: f64,
    anchor_x: f64,
    anchor_y: f64,
    opacity: f64,
}

impl ResolvedTransform {
    fn from_base(transform: &Transform, opacity: f64) -> Self {
        Self {
            x: transform.x,
            y: transform.y,
            scale_x: transform.scale_x,
            scale_y: transform.scale_y,
            rotation_deg: transform.rotation_deg,
            anchor_x: transform.anchor_x,
            anchor_y: transform.anchor_y,
            opacity,
        }
    }
}

fn resolve_speed(_plan: &Plan, layer: &Layer, time: f64) -> f64 {
    let mut speed = layer.speed.unwrap_or(1.0);
    let local_time = (time - layer.in_sec).max(0.0);
    if let Some(keyframes) = &layer.keyframes {
        if let Some(value) = sample_property(keyframes, "speed", local_time) {
            speed = value;
        }
    }
    speed
}

fn resolve_transform(_plan: &Plan, layer: &Layer, time: f64) -> ResolvedTransform {
    let mut resolved = ResolvedTransform::from_base(&layer.transform, layer.opacity);
    let local_time = (time - layer.in_sec).max(0.0);
    if let Some(keyframes) = &layer.keyframes {
        if let Some(value) = sample_property(keyframes, "transform.x", local_time) {
            resolved.x = value;
        }
        if let Some(value) = sample_property(keyframes, "transform.y", local_time) {
            resolved.y = value;
        }
        if let Some(value) = sample_property(keyframes, "transform.scale_x", local_time) {
            resolved.scale_x = value;
        }
        if let Some(value) = sample_property(keyframes, "transform.scale_y", local_time) {
            resolved.scale_y = value;
        }
        if let Some(value) = sample_property(keyframes, "transform.rotation_deg", local_time) {
            resolved.rotation_deg = value;
        }
        if let Some(value) = sample_property(keyframes, "transform.anchor_x", local_time) {
            resolved.anchor_x = value;
        }
        if let Some(value) = sample_property(keyframes, "transform.anchor_y", local_time) {
            resolved.anchor_y = value;
        }
        if let Some(value) = sample_property(keyframes, "opacity", local_time) {
            resolved.opacity = value.clamp(0.0, 1.0);
        }
    }
    resolved
}

fn resolve_dimension(layer: &Layer, property: &str, base: f64, time: f64) -> f64 {
    let local_time = (time - layer.in_sec).max(0.0);
    if let Some(keyframes) = &layer.keyframes {
        if let Some(value) = sample_property(keyframes, property, local_time) {
            return value;
        }
    }
    base
}

fn sample_property(
    keyframes: &std::collections::HashMap<String, Vec<Keyframe>>,
    property: &str,
    local_time: f64,
) -> Option<f64> {
    let frames = keyframes.get(property)?;
    if frames.is_empty() {
        return None;
    }
    let mut frames: Vec<&Keyframe> = frames.iter().collect();
    frames.sort_by(|a, b| a.t.partial_cmp(&b.t).unwrap_or(std::cmp::Ordering::Equal));

    let value = |frame: &Keyframe| frame.v.as_f64().or_else(|| frame.v.as_i64().map(|v| v as f64));

    if local_time <= frames[0].t {
        return value(frames[0]);
    }
    let last = frames[frames.len() - 1];
    if local_time >= last.t {
        return value(last);
    }
    for pair in frames.windows(2) {
        let start = pair[0];
        let end = pair[1];
        if local_time <= end.t {
            let v0 = value(start)?;
            let v1 = value(end)?;
            let span = end.t - start.t;
            if span.abs() < f64::EPSILON {
                return Some(v1);
            }
            let t = ((local_time - start.t) / span).clamp(0.0, 1.0);
            let eased = ease(start.easing.unwrap_or(Easing::Linear), t);
            return Some(v0 + (v1 - v0) * eased);
        }
    }
    value(last)
}

fn ease(easing: Easing, t: f64) -> f64 {
    let t = t.clamp(0.0, 1.0);
    match easing {
        Easing::Linear => t,
        Easing::EaseIn => t * t * t,
        Easing::EaseOut => 1.0 - (1.0 - t).powi(3),
        Easing::EaseInOut => {
            if t < 0.5 {
                4.0 * t * t * t
            } else {
                1.0 - (-2.0 * t + 2.0).powi(3) / 2.0
            }
        }
    }
}

fn parent_matrix(plan: &Plan, layer: &Layer, time: f64) -> Mat {
    let mut matrix = Mat::identity();
    let mut current = layer.parent_id.clone();
    let mut guard = 0;
    while let Some(parent_id) = current {
        guard += 1;
        if guard > 64 {
            break;
        }
        let Some(parent) = plan.layers.iter().find(|candidate| candidate.id == parent_id) else {
            break;
        };
        let parent_transform = resolve_transform(plan, parent, time);
        let local = Mat::translate(parent_transform.x, parent_transform.y)
            .mul(Mat::rotate_deg(parent_transform.rotation_deg))
            .mul(Mat::scale(parent_transform.scale_x, parent_transform.scale_y));
        matrix = local.mul(matrix);
        current = parent.parent_id.clone();
    }
    matrix
}

fn world_matrix(
    plan: &Plan,
    layer: &Layer,
    resolved: &ResolvedTransform,
    width: u32,
    height: u32,
    time: f64,
) -> Mat {
    let anchor_x = resolved.anchor_x * width as f64;
    let anchor_y = resolved.anchor_y * height as f64;
    let local = Mat::translate(resolved.x, resolved.y)
        .mul(Mat::rotate_deg(resolved.rotation_deg))
        .mul(Mat::scale(resolved.scale_x, resolved.scale_y))
        .mul(Mat::translate(-anchor_x, -anchor_y));
    let parent = parent_matrix(plan, layer, time);
    let canvas_center = Mat::translate(plan.output.width as f64 * 0.5, plan.output.height as f64 * 0.5);
    canvas_center.mul(parent).mul(local)
}

// ---------------------------------------------------------------------------
// Rasterization
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct LayerRaster {
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

fn color_rgb(color: &str) -> [u8; 3] {
    let rgb = parse_hex_color(color).unwrap_or(0);
    [
        ((rgb >> 16) & 0xff) as u8,
        ((rgb >> 8) & 0xff) as u8,
        (rgb & 0xff) as u8,
    ]
}

fn render_text(layer: &Layer) -> LayerRaster {
    let content = layer.content.as_deref().unwrap_or("");
    let font_size = layer.font_size.unwrap_or(48.0).max(1.0);
    let scale = ((font_size / 7.0).round() as i32).max(1);
    let glyph_height = 7 * scale;
    let spacing = layer.letter_spacing.unwrap_or(0.0).round() as i32;
    let lines: Vec<&str> = content.split('\n').collect();
    let line_step = if lines.len() > 1 {
        (font_size * layer.line_height.unwrap_or(1.2)).round() as i32
    } else {
        glyph_height
    }
    .max(glyph_height);

    let line_width = |line: &str| -> i32 {
        let count = line.chars().count() as i32;
        if count == 0 {
            0
        } else {
            count * 6 * scale - scale + (count - 1) * spacing
        }
    };

    let text_width = lines
        .iter()
        .map(|line| line_width(line))
        .max()
        .unwrap_or(0)
        .max(1);
    let text_height = glyph_height + (lines.len() as i32 - 1) * line_step;
    let padding = match &layer.background {
        Some(_) => layer.background_padding.unwrap_or(0.0).max(0.0).round() as i32,
        None => 0,
    };
    let width = (text_width + padding * 2).max(1) as u32;
    let height = (text_height + padding * 2).max(1) as u32;
    let mut rgba = vec![0_u8; width as usize * height as usize * 4];

    if let Some(background) = &layer.background {
        let [br, bg, bb] = color_rgb(background);
        for px in rgba.chunks_exact_mut(4) {
            px.copy_from_slice(&[br, bg, bb, 255]);
        }
    }

    let [r, g, b] = color_rgb(layer.color.as_deref().unwrap_or("#FFFFFF"));
    let align = layer.align.unwrap_or(TextAlign::Center);
    let advance = 6 * scale + spacing;

    for (line_index, line) in lines.iter().enumerate() {
        let width_px = line_width(line);
        let offset = match align {
            TextAlign::Left => 0,
            TextAlign::Center => (text_width - width_px) / 2,
            TextAlign::Right => text_width - width_px,
        };
        let origin_x = padding + offset;
        let origin_y = padding + line_index as i32 * line_step;

        for (index, ch) in line.chars().enumerate() {
            let glyph = glyph_rows(ch);
            let glyph_x = origin_x + index as i32 * advance;
            for (row, bits) in glyph.iter().enumerate() {
                for col in 0..5 {
                    if bits & (1 << (4 - col)) == 0 {
                        continue;
                    }
                    for dy in 0..scale {
                        for dx in 0..scale {
                            let x = glyph_x + col * scale + dx;
                            let y = origin_y + row as i32 * scale + dy;
                            if x < 0 || y < 0 || x >= width as i32 || y >= height as i32 {
                                continue;
                            }
                            let idx = ((y as u32 * width + x as u32) * 4) as usize;
                            rgba[idx] = r;
                            rgba[idx + 1] = g;
                            rgba[idx + 2] = b;
                            rgba[idx + 3] = 255;
                        }
                    }
                }
            }
        }
    }

    LayerRaster {
        width,
        height,
        rgba,
    }
}

fn render_shape(layer: &Layer, width: f64, height: f64) -> LayerRaster {
    let width = width.max(1.0).round() as u32;
    let height = height.max(1.0).round() as u32;
    let mut rgba = vec![0_u8; width as usize * height as usize * 4];
    let [fr, fg, fb] = color_rgb(layer.fill.as_deref().unwrap_or("#FFFFFF"));
    let stroke = layer
        .stroke
        .as_deref()
        .map(|value| (color_rgb(value), layer.stroke_width.unwrap_or(0.0).max(0.0)));
    let ellipse = matches!(layer.shape, Some(vce_schema::ShapeKind::Ellipse));

    for y in 0..height {
        for x in 0..width {
            let coverage = if ellipse {
                ellipse_coverage(
                    x as f64 + 0.5,
                    y as f64 + 0.5,
                    width as f64 * 0.5,
                    height as f64 * 0.5,
                    width as f64 * 0.5,
                    height as f64 * 0.5,
                )
            } else {
                1.0
            };
            if coverage <= 0.0 {
                continue;
            }
            let mut color = [fr, fg, fb];
            if let Some(([sr, sg, sb], stroke_width)) = stroke {
                if stroke_width > 0.0 {
                    let inner = if ellipse {
                        ellipse_coverage(
                            x as f64 + 0.5,
                            y as f64 + 0.5,
                            width as f64 * 0.5,
                            height as f64 * 0.5,
                            (width as f64 * 0.5 - stroke_width).max(0.0),
                            (height as f64 * 0.5 - stroke_width).max(0.0),
                        )
                    } else {
                        let inside = x as f64 >= stroke_width
                            && y as f64 >= stroke_width
                            && x as f64 <= width as f64 - stroke_width
                            && y as f64 <= height as f64 - stroke_width;
                        if inside {
                            1.0
                        } else {
                            0.0
                        }
                    };
                    if inner <= 0.0 {
                        color = [sr, sg, sb];
                    }
                }
            }
            let alpha = (coverage * 255.0).round().clamp(0.0, 255.0) as u8;
            let idx = (y as usize * width as usize + x as usize) * 4;
            rgba[idx] = color[0];
            rgba[idx + 1] = color[1];
            rgba[idx + 2] = color[2];
            rgba[idx + 3] = alpha;
        }
    }

    LayerRaster {
        width,
        height,
        rgba,
    }
}

fn ellipse_coverage(x: f64, y: f64, cx: f64, cy: f64, rx: f64, ry: f64) -> f64 {
    if rx <= 0.0 || ry <= 0.0 {
        return 0.0;
    }
    let mut hits = 0;
    let offsets = [-0.25, 0.25];
    for oy in offsets {
        for ox in offsets {
            let dx = (x + ox - cx) / rx;
            let dy = (y + oy - cy) / ry;
            if dx * dx + dy * dy <= 1.0 {
                hits += 1;
            }
        }
    }
    hits as f64 / 4.0
}

// ---------------------------------------------------------------------------
// Masks & blending
// ---------------------------------------------------------------------------

fn apply_mask(raster: &mut LayerRaster, mask: &Mask) {
    if matches!(mask.mask_type, MaskType::None) {
        return;
    }
    let width = raster.width as f64;
    let height = raster.height as f64;
    let mx = mask.x.unwrap_or(0.0);
    let my = mask.y.unwrap_or(0.0);
    let mw = mask.width.unwrap_or(width).max(0.0);
    let mh = mask.height.unwrap_or(height).max(0.0);
    let feather = mask.feather.unwrap_or(0.0).max(0.0);
    let ellipse = matches!(mask.mask_type, MaskType::Ellipse);
    let cx = mx + mw * 0.5;
    let cy = my + mh * 0.5;
    let rx = mw * 0.5;
    let ry = mh * 0.5;

    for y in 0..raster.height {
        for x in 0..raster.width {
            let px = x as f64 + 0.5;
            let py = y as f64 + 0.5;
            let factor = if ellipse {
                if rx <= 0.0 || ry <= 0.0 {
                    0.0
                } else {
                    let dx = (px - cx) / rx;
                    let dy = (py - cy) / ry;
                    let q = (dx * dx + dy * dy).sqrt();
                    let distance = (1.0 - q) * rx.min(ry);
                    edge_factor(distance, feather)
                }
            } else {
                let distance = (px - mx)
                    .min(mx + mw - px)
                    .min(py - my)
                    .min(my + mh - py);
                edge_factor(distance, feather)
            };
            if factor <= 0.0 {
                let idx = (y as usize * raster.width as usize + x as usize) * 4;
                raster.rgba[idx + 3] = 0;
            } else if factor < 1.0 {
                let idx = (y as usize * raster.width as usize + x as usize) * 4;
                raster.rgba[idx + 3] = (raster.rgba[idx + 3] as f64 * factor).round() as u8;
            }
        }
    }
}

fn edge_factor(distance: f64, feather: f64) -> f64 {
    if distance < 0.0 {
        return 0.0;
    }
    if feather <= 0.0 {
        return 1.0;
    }
    (distance / feather).clamp(0.0, 1.0)
}

fn blend_full_frame(original: &[u8], graded: &mut [u8], opacity: f64) {
    for (dst, src) in graded.chunks_exact_mut(4).zip(original.chunks_exact(4)) {
        for c in 0..3 {
            dst[c] = (src[c] as f64 + (dst[c] as f64 - src[c] as f64) * opacity)
                .round()
                .clamp(0.0, 255.0) as u8;
        }
    }
}

fn blend_raster(
    dst: &mut FrameBuffer,
    src: &LayerRaster,
    world: &Mat,
    opacity: f64,
    mode: BlendMode,
) {
    if src.width == 0 || src.height == 0 || opacity <= 0.0 {
        return;
    }
    if placement_is_identity(world, src, dst) {
        blit_full_frame_identity(dst, src, opacity, mode);
        return;
    }
    if let Some((dx, dy)) = placement_translation(world) {
        blit_translated(dst, src, dx, dy, opacity, mode);
        return;
    }
    let Some(inverse) = world.inverse() else {
        return;
    };
    let corners = [
        world.apply(0.0, 0.0),
        world.apply(src.width as f64, 0.0),
        world.apply(0.0, src.height as f64),
        world.apply(src.width as f64, src.height as f64),
    ];
    let min_x = corners.iter().map(|p| p.0).fold(f64::INFINITY, f64::min);
    let max_x = corners.iter().map(|p| p.0).fold(f64::NEG_INFINITY, f64::max);
    let min_y = corners.iter().map(|p| p.1).fold(f64::INFINITY, f64::min);
    let max_y = corners.iter().map(|p| p.1).fold(f64::NEG_INFINITY, f64::max);
    let x0 = min_x.floor().max(0.0) as u32;
    let y0 = min_y.floor().max(0.0) as u32;
    let x1 = max_x.ceil().min(dst.width as f64).max(0.0) as u32;
    let y1 = max_y.ceil().min(dst.height as f64).max(0.0) as u32;
    if x1 <= x0 || y1 <= y0 {
        return;
    }

    let src_w = src.width as f64;
    let src_h = src.height as f64;
    for y in y0..y1 {
        for x in x0..x1 {
            let (lx, ly) = inverse.apply(x as f64 + 0.5, y as f64 + 0.5);
            if lx < 0.0 || ly < 0.0 || lx > src_w || ly > src_h {
                continue;
            }
            let [sr, sg, sb, sa] = sample_bilinear(src, lx, ly);
            let alpha = (sa as f64 / 255.0) * opacity;
            if alpha <= 0.0 {
                continue;
            }
            let idx = (y as usize * dst.width as usize + x as usize) * 4;
            let dr = dst.rgba[idx] as f64 / 255.0;
            let dg = dst.rgba[idx + 1] as f64 / 255.0;
            let db = dst.rgba[idx + 2] as f64 / 255.0;
            let sr = sr as f64 / 255.0;
            let sg = sg as f64 / 255.0;
            let sb = sb as f64 / 255.0;
            let br = blend_channel(mode, dr, sr);
            let bg = blend_channel(mode, dg, sg);
            let bb = blend_channel(mode, db, sb);
            dst.rgba[idx] = to_u8(dr + (br - dr) * alpha);
            dst.rgba[idx + 1] = to_u8(dg + (bg - dg) * alpha);
            dst.rgba[idx + 2] = to_u8(db + (bb - db) * alpha);
            dst.rgba[idx + 3] = 255;
        }
    }
}

fn placement_translation(world: &Mat) -> Option<(i64, i64)> {
    const EPS: f64 = 1e-6;
    if world.b.abs() < EPS
        && world.c.abs() < EPS
        && (world.a - 1.0).abs() < EPS
        && (world.d - 1.0).abs() < EPS
        && (world.e - world.e.round()).abs() < EPS
        && (world.f - world.f.round()).abs() < EPS
    {
        Some((world.e.round() as i64, world.f.round() as i64))
    } else {
        None
    }
}

fn blit_translated(
    dst: &mut FrameBuffer,
    src: &LayerRaster,
    dx: i64,
    dy: i64,
    opacity: f64,
    mode: BlendMode,
) {
    let dst_w = dst.width as i64;
    let dst_h = dst.height as i64;
    let src_w = src.width as i64;
    let src_h = src.height as i64;
    let x0 = dx.max(0);
    let y0 = dy.max(0);
    let x1 = (dx + src_w).min(dst_w);
    let y1 = (dy + src_h).min(dst_h);
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    for y in y0..y1 {
        let sy = (y - dy) as usize;
        for x in x0..x1 {
            let sx = (x - dx) as usize;
            let src_idx = (sy * src.width as usize + sx) * 4;
            let dst_idx = (y as usize * dst.width as usize + x as usize) * 4;
            let alpha = (src.rgba[src_idx + 3] as f64 / 255.0) * opacity;
            if alpha <= 0.0 {
                continue;
            }
            let dr = dst.rgba[dst_idx] as f64 / 255.0;
            let dg = dst.rgba[dst_idx + 1] as f64 / 255.0;
            let db = dst.rgba[dst_idx + 2] as f64 / 255.0;
            let sr = src.rgba[src_idx] as f64 / 255.0;
            let sg = src.rgba[src_idx + 1] as f64 / 255.0;
            let sb = src.rgba[src_idx + 2] as f64 / 255.0;
            let br = blend_channel(mode, dr, sr);
            let bg = blend_channel(mode, dg, sg);
            let bb = blend_channel(mode, db, sb);
            dst.rgba[dst_idx] = to_u8(dr + (br - dr) * alpha);
            dst.rgba[dst_idx + 1] = to_u8(dg + (bg - dg) * alpha);
            dst.rgba[dst_idx + 2] = to_u8(db + (bb - db) * alpha);
            dst.rgba[dst_idx + 3] = 255;
        }
    }
}

fn placement_is_identity(world: &Mat, src: &LayerRaster, dst: &FrameBuffer) -> bool {
    const EPS: f64 = 1e-6;
    src.width == dst.width
        && src.height == dst.height
        && (world.a - 1.0).abs() < EPS
        && world.b.abs() < EPS
        && world.c.abs() < EPS
        && (world.d - 1.0).abs() < EPS
        && world.e.abs() < EPS
        && world.f.abs() < EPS
}

fn blit_full_frame_identity(
    dst: &mut FrameBuffer,
    src: &LayerRaster,
    opacity: f64,
    mode: BlendMode,
) {
    if mode == BlendMode::Normal
        && opacity >= 1.0
        && src.rgba.chunks_exact(4).all(|px| px[3] == 255)
    {
        dst.rgba.copy_from_slice(&src.rgba);
        return;
    }
    for (dst_px, src_px) in dst
        .rgba
        .chunks_exact_mut(4)
        .zip(src.rgba.chunks_exact(4))
    {
        let alpha = (src_px[3] as f64 / 255.0) * opacity;
        if alpha <= 0.0 {
            continue;
        }
        let dr = dst_px[0] as f64 / 255.0;
        let dg = dst_px[1] as f64 / 255.0;
        let db = dst_px[2] as f64 / 255.0;
        let sr = src_px[0] as f64 / 255.0;
        let sg = src_px[1] as f64 / 255.0;
        let sb = src_px[2] as f64 / 255.0;
        let br = blend_channel(mode, dr, sr);
        let bg = blend_channel(mode, dg, sg);
        let bb = blend_channel(mode, db, sb);
        dst_px[0] = to_u8(dr + (br - dr) * alpha);
        dst_px[1] = to_u8(dg + (bg - dg) * alpha);
        dst_px[2] = to_u8(db + (bb - db) * alpha);
        dst_px[3] = 255;
    }
}

fn sample_bilinear(raster: &LayerRaster, lx: f64, ly: f64) -> [u8; 4] {
    let w = raster.width as usize;
    let h = raster.height as usize;
    let u = (lx - 0.5).clamp(0.0, w as f64 - 1.0);
    let v = (ly - 0.5).clamp(0.0, h as f64 - 1.0);
    let x0 = u.floor() as usize;
    let y0 = v.floor() as usize;
    let x1 = (x0 + 1).min(w - 1);
    let y1 = (y0 + 1).min(h - 1);
    let fx = u - x0 as f64;
    let fy = v - y0 as f64;
    let idx00 = (y0 * w + x0) * 4;
    let idx10 = (y0 * w + x1) * 4;
    let idx01 = (y1 * w + x0) * 4;
    let idx11 = (y1 * w + x1) * 4;
    let mut out = [0_u8; 4];
    for c in 0..4 {
        let top = raster.rgba[idx00 + c] as f64 * (1.0 - fx)
            + raster.rgba[idx10 + c] as f64 * fx;
        let bottom = raster.rgba[idx01 + c] as f64 * (1.0 - fx)
            + raster.rgba[idx11 + c] as f64 * fx;
        out[c] = (top * (1.0 - fy) + bottom * fy).round().clamp(0.0, 255.0) as u8;
    }
    out
}

fn blend_channel(mode: BlendMode, dst: f64, src: f64) -> f64 {
    match mode {
        BlendMode::Normal => src,
        BlendMode::Multiply => dst * src,
        BlendMode::Screen => 1.0 - (1.0 - dst) * (1.0 - src),
        BlendMode::Add => (dst + src).min(1.0),
        BlendMode::Overlay => {
            if dst <= 0.5 {
                2.0 * dst * src
            } else {
                1.0 - 2.0 * (1.0 - dst) * (1.0 - src)
            }
        }
        BlendMode::SoftLight => {
            if src <= 0.5 {
                dst - (1.0 - 2.0 * src) * dst * (1.0 - dst)
            } else {
                let g = if dst <= 0.25 {
                    ((16.0 * dst - 12.0) * dst + 4.0) * dst
                } else {
                    dst.sqrt()
                };
                dst + (2.0 * src - 1.0) * (g - dst)
            }
        }
    }
    .clamp(0.0, 1.0)
}

fn to_u8(value: f64) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;
    use vce_schema::{Layer, Output};

    fn output(width: u32, height: u32) -> Output {
        Output {
            width,
            height,
            fps: 30.0,
            duration_seconds: Some(1.0),
            pixel_format: None,
            background: Some("#000000".to_string()),
        }
    }

    fn base_layer(id: &str, layer_type: LayerType, z: i32) -> Layer {
        Layer {
            id: id.to_string(),
            layer_type,
            name: None,
            in_sec: 0.0,
            out: 1.0,
            z_order: z,
            parent_id: None,
            opacity: 1.0,
            blend_mode: BlendMode::Normal,
            transform: Transform::default(),
            keyframes: None,
            mask: None,
            effects: None,
            asset_id: None,
            source_in: None,
            source_out: None,
            speed: None,
            volume: None,
            content: None,
            font_size: None,
            font_family: None,
            color: None,
            align: None,
            shape: None,
            width: None,
            height: None,
            fill: None,
            stroke: None,
            stroke_width: None,
            letter_spacing: None,
            line_height: None,
            background: None,
            background_padding: None,
        }
    }

    fn plan_with(layers: Vec<Layer>, width: u32, height: u32) -> Plan {
        Plan {
            schema_version: vce_schema::SCHEMA_VERSION.to_string(),
            output: output(width, height),
            assets: vec![],
            layers,
            vei: None,
        }
    }

    #[test]
    fn clear_writes_opaque_rgba() {
        let mut frame = FrameBuffer::new(2, 2);
        frame.clear("#112233");
        assert_eq!(frame.rgba.len(), 16);
        assert_eq!(&frame.rgba[0..4], &[0x11, 0x22, 0x33, 0xff]);
        assert_eq!(&frame.rgba[12..16], &[0x11, 0x22, 0x33, 0xff]);
    }

    #[test]
    fn solid_layer_fills_expected_pixel() {
        let mut layer = base_layer("solid", LayerType::Solid, 0);
        layer.color = Some("#FF8800".to_string());
        let plan = plan_with(vec![layer], 4, 3);
        let mut compositor = CpuCompositor::new(&plan.output);
        let mut frame = FrameBuffer::new(4, 3);
        compositor
            .composite_frame(
                &CompositeContext {
                    plan: &plan,
                    time: 0.5,
                },
                &mut frame,
            )
            .unwrap();
        assert_eq!(frame.pixel(0, 0), [0xFF, 0x88, 0x00, 0xFF]);
        assert_eq!(frame.pixel(3, 2), [0xFF, 0x88, 0x00, 0xFF]);
    }

    #[test]
    fn normal_blend_uses_opacity() {
        let mut layer = base_layer("solid", LayerType::Solid, 0);
        layer.color = Some("#FF0000".to_string());
        layer.opacity = 0.5;
        let plan = plan_with(vec![layer], 2, 2);
        let mut compositor = CpuCompositor::new(&plan.output);
        let mut frame = FrameBuffer::new(2, 2);
        compositor
            .composite_frame(
                &CompositeContext {
                    plan: &plan,
                    time: 0.5,
                },
                &mut frame,
            )
            .unwrap();
        let pixel = frame.pixel(1, 1);
        assert!((pixel[0] as i32 - 128).abs() <= 1);
        assert_eq!(pixel[1], 0);
        assert_eq!(pixel[2], 0);
    }

    #[test]
    fn keyframe_lerp_at_midpoint() {
        let mut frames = HashMap::new();
        frames.insert(
            "transform.x".to_string(),
            vec![
                Keyframe {
                    t: 0.0,
                    v: json!(0.0),
                    easing: Some(Easing::Linear),
                },
                Keyframe {
                    t: 2.0,
                    v: json!(100.0),
                    easing: None,
                },
            ],
        );
        let value = sample_property(&frames, "transform.x", 1.0).unwrap();
        assert!((value - 50.0).abs() < 1e-9);
    }

    #[test]
    fn punch_scale_keyframes_interpolate() {
        let mut frames = HashMap::new();
        for property in ["transform.scale_x", "transform.scale_y"] {
            frames.insert(
                property.to_string(),
                vec![
                    Keyframe {
                        t: 0.0,
                        v: json!(1.0),
                        easing: Some(Easing::Linear),
                    },
                    Keyframe {
                        t: 0.5,
                        v: json!(1.4),
                        easing: None,
                    },
                ],
            );
        }
        let scale_x = sample_property(&frames, "transform.scale_x", 0.25).unwrap();
        let scale_y = sample_property(&frames, "transform.scale_y", 0.25).unwrap();
        assert!((scale_x - 1.2).abs() < 1e-9);
        assert!((scale_y - 1.2).abs() < 1e-9);
    }

    #[test]
    fn easing_midpoints_are_stable() {
        assert!((ease(Easing::Linear, 0.5) - 0.5).abs() < 1e-9);
        assert!(ease(Easing::EaseIn, 0.5) < 0.5);
        assert!(ease(Easing::EaseOut, 0.5) > 0.5);
        assert!((ease(Easing::EaseInOut, 0.5) - 0.5).abs() < 1e-9);
    }

    #[test]
    fn parent_transform_affects_child_position() {
        let mut parent = base_layer("rig", LayerType::Null, 0);
        parent.transform.x = 20.0;
        let mut child = base_layer("dot", LayerType::Solid, 1);
        child.parent_id = Some("rig".to_string());
        child.width = Some(10.0);
        child.height = Some(10.0);
        child.color = Some("#FFFFFF".to_string());
        let plan = plan_with(vec![parent, child], 100, 100);
        let mut compositor = CpuCompositor::new(&plan.output);
        let mut frame = FrameBuffer::new(100, 100);
        compositor
            .composite_frame(
                &CompositeContext {
                    plan: &plan,
                    time: 0.5,
                },
                &mut frame,
            )
            .unwrap();
        // Child is centered at (50, 50) then shifted +20 in x by its parent.
        assert_eq!(frame.pixel(70, 50), [0xFF, 0xFF, 0xFF, 0xFF]);
        assert_eq!(frame.pixel(50, 50), [0, 0, 0, 0xFF]);
    }

    #[test]
    fn shape_size_keyframes_are_sampled_per_frame() {
        let mut layer = base_layer("bar", LayerType::Shape, 0);
        layer.shape = Some(vce_schema::ShapeKind::Rect);
        layer.width = Some(10.0);
        layer.height = Some(10.0);
        layer.fill = Some("#FFFFFF".to_string());
        let mut frames = HashMap::new();
        frames.insert(
            "width".to_string(),
            vec![
                Keyframe {
                    t: 0.0,
                    v: json!(10.0),
                    easing: Some(Easing::Linear),
                },
                Keyframe {
                    t: 1.0,
                    v: json!(110.0),
                    easing: None,
                },
            ],
        );
        layer.keyframes = Some(frames);
        let plan = plan_with(vec![layer.clone()], 200, 100);
        let mut compositor = CpuCompositor::new(&plan.output);

        let start = compositor.rasterize(&layer, 0.0, 1.0).unwrap().unwrap();
        let middle = compositor.rasterize(&layer, 0.5, 1.0).unwrap().unwrap();
        assert_eq!(start.width, 10);
        assert_eq!(middle.width, 60);
        assert_eq!(middle.height, 10);
    }

    #[test]
    fn text_background_pill_wraps_glyphs() {
        let mut layer = base_layer("caption", LayerType::Text, 0);
        layer.content = Some("A".to_string());
        layer.font_size = Some(7.0);
        layer.color = Some("#FFFFFF".to_string());
        layer.background = Some("#FF0000".to_string());
        layer.background_padding = Some(2.0);

        let raster = render_text(&layer);
        assert_eq!(raster.width, 9);
        assert_eq!(raster.height, 11);
        assert_eq!(&raster.rgba[0..4], &[0xFF, 0x00, 0x00, 0xFF]);

        // Glyph `A` top row is 01110, so the pixel at padding + column 1 is lit.
        let idx = (2 * raster.width as usize + 3) * 4;
        assert_eq!(&raster.rgba[idx..idx + 4], &[0xFF, 0xFF, 0xFF, 0xFF]);
    }

    #[test]
    fn text_letter_spacing_and_multiline_metrics() {
        let mut layer = base_layer("caption", LayerType::Text, 0);
        layer.font_size = Some(7.0);
        layer.color = Some("#FFFFFF".to_string());
        layer.content = Some("AB".to_string());
        layer.letter_spacing = Some(2.0);

        let raster = render_text(&layer);
        assert_eq!(raster.width, 13);
        assert_eq!(raster.height, 7);

        layer.content = Some("A\nB".to_string());
        layer.letter_spacing = Some(0.0);
        layer.line_height = Some(2.0);

        let raster = render_text(&layer);
        assert_eq!(raster.width, 5);
        assert_eq!(raster.height, 21);
    }
}
