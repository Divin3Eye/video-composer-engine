//! Deterministic CPU image effects applied to RGBA8 buffers.
//!
//! Supported effects: `color_grade`, `curves`, `gaussian_blur`, `glow`,
//! `vignette`, and `chromatic_aberration`. `lut` is accepted by validation but
//! is a pass-through in this increment (no `.cube` reader yet).

use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use vce_schema::{Effect, EffectType};

/// Apply every enabled effect in list order.
pub fn apply_effects(rgba: &mut [u8], width: u32, height: u32, effects: &[Effect]) {
    for effect in effects {
        if effect.enabled {
            apply_effect(rgba, width, height, effect);
        }
    }
}

/// Apply one effect.
pub fn apply_effect(rgba: &mut [u8], width: u32, height: u32, effect: &Effect) {
    let w = width as usize;
    let h = height as usize;
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return;
    }
    match effect.effect_type {
        EffectType::ColorGrade => {
            let exposure = param_f64(effect, "exposure").unwrap_or(0.0);
            let contrast = param_f64(effect, "contrast").unwrap_or(1.0);
            let saturation = param_f64(effect, "saturation").unwrap_or(1.0);
            color_grade(rgba, exposure, contrast, saturation);
        }
        EffectType::Curves => {
            if let Some(points) = effect.params.get("points").and_then(parse_curve_points) {
                curves(rgba, &points);
            }
        }
        EffectType::GaussianBlur => {
            let sigma = param_f64(effect, "sigma").unwrap_or(0.0);
            gaussian_blur(rgba, w, h, sigma.max(0.0));
        }
        EffectType::Glow => {
            let intensity = param_f64(effect, "intensity").unwrap_or(0.0);
            let radius = param_f64(effect, "radius").unwrap_or(0.0).max(0.0);
            glow(rgba, w, h, intensity, radius);
        }
        EffectType::Vignette => {
            let amount = param_f64(effect, "amount").unwrap_or(0.0);
            vignette(rgba, w, h, amount);
        }
        EffectType::ChromaticAberration => {
            let amount = param_f64(effect, "amount").unwrap_or(0.0);
            chromatic_aberration(rgba, w, h, amount);
        }
        EffectType::Lut => {}
    }
}

fn param_f64(effect: &Effect, key: &str) -> Option<f64> {
    effect.params.get(key).and_then(Value::as_f64)
}

fn color_grade(rgba: &mut [u8], exposure: f64, contrast: f64, saturation: f64) {
    let gain = 2.0_f64.powf(exposure);
    let contrast = contrast.max(0.0);
    let saturation = saturation.max(0.0);
    // Exposure + contrast are per-channel curves, so they collapse to a LUT.
    let mut tone = [0.0_f64; 256];
    for (i, slot) in tone.iter_mut().enumerate() {
        let value = i as f64 / 255.0 * gain;
        *slot = ((value - 0.5) * contrast + 0.5).clamp(0.0, 1.0);
    }
    for px in rgba.chunks_exact_mut(4) {
        let r = tone[px[0] as usize];
        let g = tone[px[1] as usize];
        let b = tone[px[2] as usize];

        let luma = 0.2126 * r + 0.7152 * g + 0.0722 * b;
        px[0] = to_u8(luma + (r - luma) * saturation);
        px[1] = to_u8(luma + (g - luma) * saturation);
        px[2] = to_u8(luma + (b - luma) * saturation);
    }
}

type CurvePoint = (f64, f64);

fn parse_curve_points(value: &Value) -> Option<Vec<CurvePoint>> {
    let array = value.as_array()?;
    let mut points = Vec::with_capacity(array.len());
    for item in array {
        let (x, y) = if let Some(pair) = item.as_array() {
            (pair.first()?.as_f64()?, pair.get(1)?.as_f64()?)
        } else {
            (
                item.get("x")?.as_f64()?,
                item.get("y")?.as_f64()?,
            )
        };
        points.push((x, y));
    }
    if points.len() < 2 {
        return None;
    }
    points.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    Some(points)
}

fn curves(rgba: &mut [u8], points: &[CurvePoint]) {
    let mut lut = [0_u8; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let x = i as f64 / 255.0;
        let y = sample_curve(points, x);
        *slot = to_u8(y);
    }
    for px in rgba.chunks_exact_mut(4) {
        px[0] = lut[px[0] as usize];
        px[1] = lut[px[1] as usize];
        px[2] = lut[px[2] as usize];
    }
}

fn sample_curve(points: &[CurvePoint], x: f64) -> f64 {
    if x <= points[0].0 {
        return points[0].1;
    }
    for pair in points.windows(2) {
        let (x0, y0) = pair[0];
        let (x1, y1) = pair[1];
        if x <= x1 {
            if (x1 - x0).abs() < f64::EPSILON {
                return y1;
            }
            let t = (x - x0) / (x1 - x0);
            return y0 + (y1 - y0) * t;
        }
    }
    points[points.len() - 1].1
}

fn gaussian_blur(rgba: &mut [u8], w: usize, h: usize, sigma: f64) {
    if sigma <= 0.0 {
        return;
    }
    let radius = ((sigma * 1.5).round() as usize).max(1).min(64);
    let mut temp = vec![0_u8; rgba.len()];
    for _ in 0..3 {
        box_blur(rgba, &mut temp, w, h, radius, true);
        box_blur(&temp, rgba, w, h, radius, false);
    }
}

fn box_blur(
    src: &[u8],
    dst: &mut [u8],
    w: usize,
    h: usize,
    radius: usize,
    horizontal: bool,
) {
    let (lines, len) = if horizontal { (h, w) } else { (w, h) };
    let window = (radius * 2 + 1) as u32;
    for line in 0..lines {
        let at = |i: usize| -> usize {
            if horizontal {
                line * w + i
            } else {
                i * w + line
            }
        };
        let mut sums = [0u32; 4];
        for offset in -(radius as isize)..=(radius as isize) {
            let i = offset.clamp(0, (len - 1) as isize) as usize;
            let idx = at(i) * 4;
            for c in 0..4 {
                sums[c] += src[idx + c] as u32;
            }
        }
        for i in 0..len {
            let idx = at(i) * 4;
            for c in 0..4 {
                dst[idx + c] = (sums[c] / window).min(255) as u8;
            }
            let out_i = (i as isize - radius as isize).clamp(0, (len - 1) as isize) as usize;
            let in_i = (i as isize + radius as isize + 1).clamp(0, (len - 1) as isize) as usize;
            let out_idx = at(out_i) * 4;
            let in_idx = at(in_i) * 4;
            for c in 0..4 {
                sums[c] = sums[c] + src[in_idx + c] as u32 - src[out_idx + c] as u32;
            }
        }
    }
}

fn glow(rgba: &mut [u8], w: usize, h: usize, intensity: f64, radius: f64) {
    if intensity <= 0.0 || radius <= 0.0 {
        return;
    }
    let mut blurred = rgba.to_vec();
    gaussian_blur(&mut blurred, w, h, radius / 1.5);
    for (dst, src) in rgba.chunks_exact_mut(4).zip(blurred.chunks_exact(4)) {
        for c in 0..3 {
            let value = dst[c] as f64 + src[c] as f64 * intensity;
            dst[c] = value.round().clamp(0.0, 255.0) as u8;
        }
    }
}

type VignetteKey = (usize, usize, u64);
static VIGNETTE_CACHE: OnceLock<Mutex<HashMap<VignetteKey, Arc<Vec<u16>>>>> = OnceLock::new();

fn vignette_factors(w: usize, h: usize, amount: f64) -> Arc<Vec<u16>> {
    let key = (w, h, amount.to_bits());
    let cache = VIGNETTE_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(existing) = guard.get(&key) {
            return Arc::clone(existing);
        }
    }
    let cx = (w as f64 - 1.0) * 0.5;
    let cy = (h as f64 - 1.0) * 0.5;
    let norm2 = (cx * cx + cy * cy).max(1.0);
    let mut factors = Vec::with_capacity(w * h);
    for y in 0..h {
        let dy = y as f64 - cy;
        let dy2 = dy * dy;
        for x in 0..w {
            let dx = x as f64 - cx;
            let dist2 = (dx * dx + dy2) / norm2;
            let factor = (1.0 - amount * dist2).clamp(0.0, 1.0);
            factors.push((factor * 65535.0).round() as u16);
        }
    }
    let factors = Arc::new(factors);
    if let Ok(mut guard) = cache.lock() {
        if guard.len() > 8 {
            guard.clear();
        }
        guard.insert(key, Arc::clone(&factors));
    }
    factors
}

fn vignette(rgba: &mut [u8], w: usize, h: usize, amount: f64) {
    if amount <= 0.0 {
        return;
    }
    let factors = vignette_factors(w, h, amount);
    for (px, factor) in rgba.chunks_exact_mut(4).zip(factors.iter()) {
        let f = *factor as u32;
        px[0] = ((px[0] as u32 * f) >> 16) as u8;
        px[1] = ((px[1] as u32 * f) >> 16) as u8;
        px[2] = ((px[2] as u32 * f) >> 16) as u8;
    }
}

fn to_u8(value: f64) -> u8 {
    (value * 255.0).round().clamp(0.0, 255.0) as u8
}

fn chromatic_aberration(rgba: &mut [u8], w: usize, h: usize, amount: f64) {
    if amount <= 0.0 || w == 0 || h == 0 {
        return;
    }
    let mut out = rgba.to_vec();
    let max_x = w as usize - 1;
    for y in 0..h {
        for x in 0..w {
            let src_idx = (y * w + x) * 4;
            let red_x = ((x as f64 + amount).round() as usize).clamp(0, max_x);
            let blue_x = ((x as f64 - amount).round() as usize).clamp(0, max_x);
            let dst_idx = (y * w + x) * 4;
            out[dst_idx] = rgba[(y * w + red_x) * 4];
            out[dst_idx + 1] = rgba[src_idx + 1];
            out[dst_idx + 2] = rgba[(y * w + blue_x) * 4 + 2];
            out[dst_idx + 3] = rgba[src_idx + 3];
        }
    }
    rgba.copy_from_slice(&out);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_grade_exposure_brightens() {
        let mut px = vec![100, 100, 100, 255];
        color_grade(&mut px, 0.5, 1.0, 1.0);
        assert!(px[0] > 100);
    }

    #[test]
    fn vignette_darkens_corner() {
        let mut rgba = vec![255_u8; 4 * 5 * 5];
        vignette(&mut rgba, 5, 5, 1.0);
        let corner = rgba[0];
        let center = rgba[(2 * 5 + 2) * 4];
        assert!(corner < center);
    }

    #[test]
    fn chromatic_aberration_shifts_red_and_blue() {
        let mut rgba = vec![10, 20, 30, 255, 200, 210, 220, 255];
        chromatic_aberration(&mut rgba, 2, 1, 1.0);
        assert_eq!(&rgba[0..4], &[200, 20, 30, 255]);
        assert_eq!(&rgba[4..8], &[200, 210, 30, 255]);
    }

    #[test]
    fn curve_points_interpolate() {
        let points = vec![(0.0, 0.0), (1.0, 1.0)];
        assert!((sample_curve(&points, 0.5) - 0.5).abs() < 1e-9);
    }
}
