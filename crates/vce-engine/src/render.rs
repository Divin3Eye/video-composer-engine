//! Top-level render pipeline: plan -> validate -> composite -> encode.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use vce_schema::{effective_duration, LayerType, Plan};

static TEMP_FILE_COUNTER: AtomicU64 = AtomicU64::new(0);

use crate::compose::{CompositeContext, CompositorBackend, CpuCompositor, FrameBuffer};
use crate::encode::VideoEncoder;
use crate::plan::{format_validation_errors, load_plan};

/// Validate `plan_path` and render the full timeline to `output_path`.
pub fn render_plan(plan_path: impl AsRef<Path>, output_path: impl AsRef<Path>) -> Result<()> {
    let plan_path = plan_path.as_ref();
    let output_path = output_path.as_ref().to_path_buf();
    let plan = load_plan(plan_path)?;
    vce_schema::validate_plan(&plan).map_err(format_validation_errors)?;

    let duration = effective_duration(&plan);
    if !duration.is_finite() || duration <= 0.0 {
        bail!("cannot render plan: duration is zero (set output.duration_seconds or extend a layer)");
    }
    if !plan.output.fps.is_finite() || plan.output.fps <= 0.0 {
        bail!("cannot render plan: fps must be positive");
    }

    let frame_count = ((duration * plan.output.fps).round() as usize).max(1);
    let mut compositor = CpuCompositor::from_plan(&plan);
    let mut frame = FrameBuffer::new(plan.output.width, plan.output.height);
    let audio_layers: Vec<&vce_schema::Layer> = plan
        .layers
        .iter()
        .filter(|layer| layer.layer_type == LayerType::Audio)
        .collect();

    let encode_target: PathBuf = if audio_layers.is_empty() {
        output_path.clone()
    } else {
        let nonce = TEMP_FILE_COUNTER.fetch_add(1, Ordering::Relaxed);
        std::env::temp_dir().join(format!(
            "vce_audio_mix_{}_{}.mp4",
            std::process::id(),
            nonce
        ))
    };
    let mut encoder = VideoEncoder::new(&plan, &encode_target)?;
    for index in 0..frame_count {
        let time = index as f64 / plan.output.fps;
        if time >= duration && index > 0 {
            break;
        }
        let ctx = CompositeContext {
            plan: &plan,
            time,
        };
        compositor.composite_frame(&ctx, &mut frame)?;
        encoder.write_frame(&frame)?;
    }

    encoder.finish()?;

    if audio_layers.is_empty() {
        return Ok(());
    }

    let mix_result = mix_audio(&plan, &audio_layers, &encode_target, &output_path);
    let _ = std::fs::remove_file(&encode_target);
    mix_result
}

/// Second ffmpeg pass: mix active audio layers onto the silent rendered video.
fn mix_audio(
    plan: &Plan,
    audio_layers: &[&vce_schema::Layer],
    silent_video: &Path,
    output_path: &Path,
) -> Result<()> {
    let mut inputs: Vec<PathBuf> = Vec::with_capacity(audio_layers.len());
    let mut specs: Vec<AudioFilterSpec> = Vec::with_capacity(audio_layers.len());
    for layer in audio_layers {
        let asset_id = layer.asset_id.as_deref().unwrap_or("");
        let asset = plan
            .assets
            .iter()
            .find(|candidate| candidate.id == asset_id)
            .with_context(|| {
                format!(
                    "audio layer {} references unknown asset {}",
                    layer.id, asset_id
                )
            })?;
        inputs.push(PathBuf::from(&asset.path));
        specs.push(audio_filter_spec(layer));
    }

    let filter = build_audio_filter(&specs);

    let mut args: Vec<String> = Vec::new();
    args.push("-y".to_string());
    args.push("-hide_banner".to_string());
    args.push("-loglevel".to_string());
    args.push("error".to_string());
    args.push("-i".to_string());
    args.push(silent_video.to_string_lossy().to_string());
    for input in &inputs {
        args.push("-i".to_string());
        args.push(input.to_string_lossy().to_string());
    }
    args.push("-filter_complex".to_string());
    args.push(filter);
    args.push("-map".to_string());
    args.push("0:v".to_string());
    args.push("-map".to_string());
    args.push("[aout]".to_string());
    args.push("-c:v".to_string());
    args.push("copy".to_string());
    args.push("-c:a".to_string());
    args.push("aac".to_string());
    args.push("-shortest".to_string());
    args.push(output_path.to_string_lossy().to_string());

    let status = Command::new("ffmpeg")
        .args(&args)
        .stdout(Stdio::null())
        .stderr(Stdio::inherit())
        .status()
        .with_context(|| "failed to launch ffmpeg audio mix")?;
    if !status.success() {
        bail!("ffmpeg failed mixing audio into {}", output_path.display());
    }

    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
struct AudioFilterSpec {
    source_in: Option<f64>,
    source_out: Option<f64>,
    speed: f64,
    in_sec: f64,
    out_sec: f64,
    volume: f64,
    volume_keyframes: Vec<(f64, f64)>,
}

fn audio_filter_spec(layer: &vce_schema::Layer) -> AudioFilterSpec {
    let volume_keyframes = layer
        .keyframes
        .as_ref()
        .and_then(|keyframes| keyframes.get("volume"))
        .map(|frames| volume_keyframe_points(frames))
        .unwrap_or_default();
    AudioFilterSpec {
        source_in: layer.source_in,
        source_out: layer.source_out,
        speed: layer.speed.unwrap_or(1.0),
        in_sec: layer.in_sec,
        out_sec: layer.out,
        volume: layer.volume.unwrap_or(1.0),
        volume_keyframes,
    }
}

fn volume_keyframe_points(frames: &[vce_schema::Keyframe]) -> Vec<(f64, f64)> {
    let mut points: Vec<(f64, f64)> = frames
        .iter()
        .filter_map(|frame| {
            if !frame.t.is_finite() || frame.t < 0.0 {
                return None;
            }
            let value = match &frame.v {
                serde_json::Value::Number(number) => number.as_f64()?,
                _ => return None,
            };
            if !value.is_finite() {
                return None;
            }
            Some((frame.t, value.clamp(0.0, 1.0)))
        })
        .collect();
    points.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    points.dedup_by(|left, right| (left.0 - right.0).abs() < 1e-9);
    points
}

fn build_audio_filter(specs: &[AudioFilterSpec]) -> String {
    if specs.is_empty() {
        return "[0:a]anull[aout]".to_string();
    }

    let mut parts: Vec<String> = Vec::with_capacity(specs.len() + 2);
    for (index, spec) in specs.iter().enumerate() {
        let input_index = index + 1;
        let mut filters: Vec<String> = Vec::new();

        if let Some(trim) = source_trim_filter(spec) {
            filters.push(trim);
        }
        filters.push("asetpts=PTS-STARTPTS".to_string());

        let tempo_factors = atempo_factors(spec.speed);
        if !tempo_factors.is_empty() {
            for factor in tempo_factors {
                filters.push(format!("atempo={}", format_number(factor)));
            }
            filters.push("asetpts=PTS-STARTPTS".to_string());
        }

        filters.push(volume_filter(spec));

        let delay_ms = (spec.in_sec * 1000.0).round().max(0.0) as u64;
        if delay_ms > 0 {
            filters.push(format!("adelay=delays={delay_ms}:all=1"));
            filters.push("asetpts=N/SR/TB".to_string());
        }

        filters.push(format!("atrim=end={}", format_number(spec.out_sec)));
        filters.push("asetpts=PTS-STARTPTS".to_string());

        parts.push(format!("[{input_index}:a]{}[a{index}]", filters.join(",")));
    }

    let labels = (0..specs.len())
        .map(|index| format!("[a{index}]"))
        .collect::<String>();
    parts.push(format!(
        "{labels}amix=inputs={}:normalize=0:dropout_transition=0:duration=longest[amixed]",
        specs.len()
    ));
    parts.push("[amixed]apad[aout]".to_string());
    parts.join(";")
}

fn source_trim_filter(spec: &AudioFilterSpec) -> Option<String> {
    match (spec.source_in, spec.source_out) {
        (Some(start), Some(end)) => Some(format!(
            "atrim=start={}:end={}",
            format_number(start),
            format_number(end)
        )),
        (Some(start), None) => Some(format!("atrim=start={}", format_number(start))),
        (None, Some(end)) => Some(format!("atrim=end={}", format_number(end))),
        (None, None) => None,
    }
}

fn atempo_factors(speed: f64) -> Vec<f64> {
    if !speed.is_finite() || (speed - 1.0).abs() < 1e-9 {
        return Vec::new();
    }
    let mut remaining = speed.clamp(0.1, 100.0);
    let mut factors = Vec::new();
    while remaining > 2.0 {
        factors.push(2.0);
        remaining /= 2.0;
    }
    while remaining < 0.5 {
        factors.push(0.5);
        remaining /= 0.5;
    }
    factors.push(remaining);
    factors
}

fn volume_filter(spec: &AudioFilterSpec) -> String {
    match volume_expression(&spec.volume_keyframes) {
        Some(expression) => format!("volume=volume='{expression}':eval=frame"),
        None => format!("volume={}", format_number(spec.volume)),
    }
}

fn volume_expression(points: &[(f64, f64)]) -> Option<String> {
    let mut points = points.to_vec();
    points.sort_by(|left, right| {
        left.0
            .partial_cmp(&right.0)
            .unwrap_or(std::cmp::Ordering::Equal)
    });
    points.dedup_by(|left, right| (left.0 - right.0).abs() < 1e-9);
    let first = *points.first()?;
    let last = *points.last()?;

    if points.len() == 1 {
        return Some(format_number(first.1));
    }

    let mut expression = format_number(last.1);
    for window in points.windows(2).rev() {
        let (start_t, start_v) = window[0];
        let (end_t, end_v) = window[1];
        let duration = end_t - start_t;
        let segment = if duration.abs() < 1e-9 {
            format_number(end_v)
        } else {
            format!(
                "{}+({}-{})*(t-{})/({})",
                format_number(start_v),
                format_number(end_v),
                format_number(start_v),
                format_number(start_t),
                format_number(duration)
            )
        };
        expression = format!(
            "if(lt(t,{}),{}, {})",
            format_number(end_t),
            segment,
            expression
        );
    }

    if first.0 > 0.0 {
        expression = format!(
            "if(lt(t,{}),{}, {})",
            format_number(first.0),
            format_number(first.1),
            expression
        );
    }
    Some(expression)
}

fn format_number(value: f64) -> String {
    let mut text = format!("{value:.6}");
    while text.contains('.') && text.ends_with('0') {
        text.pop();
    }
    if text.ends_with('.') {
        text.pop();
    }
    if text == "-0" {
        text = "0".to_string();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(
        source_in: Option<f64>,
        source_out: Option<f64>,
        speed: f64,
        in_sec: f64,
        out_sec: f64,
        volume: f64,
        volume_keyframes: Vec<(f64, f64)>,
    ) -> AudioFilterSpec {
        AudioFilterSpec {
            source_in,
            source_out,
            speed,
            in_sec,
            out_sec,
            volume,
            volume_keyframes,
        }
    }

    #[test]
    fn filter_builder_honors_source_timeline_and_amix_options() {
        let specs = vec![
            spec(Some(86.029932), Some(94.029932), 1.0, 0.0, 8.0, 0.55, vec![]),
            spec(Some(3.0), Some(5.0), 1.0903, 1.834376, 3.691973, 0.35, vec![]),
        ];

        let filter = build_audio_filter(&specs);

        assert!(filter.contains("atrim=start=86.029932:end=94.029932"));
        assert!(filter.contains("atrim=start=3:end=5"));
        assert!(filter.contains("volume=0.55"));
        assert!(filter.contains("volume=0.35"));
        assert!(!filter.contains("volume=0.55:"));
        assert!(!filter.contains("volume=0.35:"));
        assert!(!filter.contains(":[a0]"));
        assert!(filter.contains("atempo=1.0903"));
        assert!(filter.contains("adelay=delays=1834:all=1"));
        assert!(filter.contains("adelay=delays=1834:all=1,asetpts=N/SR/TB"));
        assert!(filter.contains("atrim=end=3.691973"));
        assert!(filter.contains(
            "amix=inputs=2:normalize=0:dropout_transition=0:duration=longest"
        ));
    }

    #[test]
    fn volume_keyframes_build_a_piecewise_expression() {
        let specs = vec![spec(
            Some(10.0),
            Some(20.0),
            1.0,
            0.0,
            10.0,
            0.55,
            vec![(0.0, 0.55), (3.75, 0.4), (7.0, 0.55)],
        )];

        let filter = build_audio_filter(&specs);

        assert!(filter.contains("volume=volume='"));
        assert!(filter.contains("eval=frame"));
        assert!(filter.contains("if(lt(t,3.75)"));
        assert!(filter.contains("if(lt(t,7)"));
    }

    #[test]
    fn atempo_chain_stays_within_supported_factor_range() {
        let factors = atempo_factors(4.0);
        assert_eq!(factors, vec![2.0, 2.0]);
        let factors = atempo_factors(0.25);
        assert_eq!(factors, vec![0.5, 0.5]);
        assert!(atempo_factors(1.0).is_empty());
    }
}
