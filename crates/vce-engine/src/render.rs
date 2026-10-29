//! Top-level render pipeline: plan -> validate -> composite -> encode.

use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use vce_schema::{effective_duration, AssetKind, LayerType, Plan};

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
        std::env::temp_dir().join(format!("vce_audio_mix_{}.mp4", std::process::id()))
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

    mix_audio(&plan, &audio_layers, &encode_target, &output_path)?;
    Ok(())
}

/// Second ffmpeg pass: mix active audio layers onto the silent rendered video.
fn mix_audio(
    plan: &Plan,
    audio_layers: &[&vce_schema::Layer],
    silent_video: &Path,
    output_path: &Path,
) -> Result<()> {
    let mut inputs: Vec<PathBuf> = Vec::with_capacity(audio_layers.len());
    let mut volumes: Vec<f64> = Vec::with_capacity(audio_layers.len());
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
        let audio_path = if asset.kind == AssetKind::Audio {
            PathBuf::from(&asset.path)
        } else {
            let dest = std::env::temp_dir().join(format!(
                "vce_audio_extract_{}_{}.m4a",
                std::process::id(),
                layer.id
            ));
            let mut args: Vec<String> = Vec::new();
            args.push("-y".to_string());
            args.push("-hide_banner".to_string());
            args.push("-loglevel".to_string());
            args.push("error".to_string());
            args.push("-i".to_string());
            args.push(asset.path.clone());
            args.push("-vn".to_string());
            args.push("-c:a".to_string());
            args.push("aac".to_string());
            args.push("-b:a".to_string());
            args.push("128k".to_string());
            args.push(dest.to_string_lossy().to_string());
            let status = Command::new("ffmpeg")
                .args(&args)
                .status()
                .with_context(|| {
                    format!("failed to launch ffmpeg extracting audio from {}", asset.path)
                })?;
            if !status.success() {
                bail!(
                    "ffmpeg failed extracting audio from {}",
                    asset.path
                );
            }
            dest
        };
        inputs.push(audio_path);
        volumes.push(layer.volume.unwrap_or(1.0));
    }

    let count = inputs.len();
    let mut filter = String::new();
    if count == 1 {
        let gain = format!("{:.3}", volumes[0]);
        filter.push_str(&format!("[1:a]volume={gain}[aout]"));
    } else {
        for (i, volume) in volumes.iter().enumerate() {
            let gain = format!("{:.3}", volume);
            filter.push_str(&format!("[{}:a]volume={gain}:[a{}];", i + 1, i));
        }
        let inputs_label = (0..count)
            .map(|i| format!("[a{i}]"))
            .collect::<Vec<_>>()
            .join("");
        filter.push_str(&format!("{inputs_label}amix=inputs={count}[aout]"));
    }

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
    args.push(filter.clone());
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
