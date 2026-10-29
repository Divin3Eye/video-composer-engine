//! Encoding via the `ffmpeg` CLI.
//!
//! v0 renders a placeholder solid-color clip. Using the CLI keeps the build
//! free of native FFmpeg development headers and pkg-config requirements.

use anyhow::{bail, Context, Result};
use std::path::Path;
use std::process::Command;
use vce_schema::{effective_duration, parse_hex_color, Plan};

/// Encode a solid background-color MP4 matching the plan output settings.
pub fn encode_placeholder(plan: &Plan, output_path: impl AsRef<Path>) -> Result<()> {
    let output_path = output_path.as_ref();
    let duration = effective_duration(plan);
    if !duration.is_finite() || duration <= 0.0 {
        bail!("cannot encode plan: duration is zero (set output.duration_seconds or extend a layer)");
    }

    let color = plan.output.background();
    let rgb = parse_hex_color(color)
        .with_context(|| format!("invalid output background color {color}"))?;

    if let Some(parent) = output_path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).with_context(|| {
                format!("failed to create output directory {}", parent.display())
            })?;
        }
    }

    let size = format!("{}x{}", plan.output.width, plan.output.height);
    let source = format!(
        "color=c=0x{rgb:06x}:s={size}:r={}:d={duration}",
        plan.output.fps
    );

    let output = Command::new("ffmpeg")
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            &source,
            "-t",
            &duration.to_string(),
            "-an",
            "-c:v",
            "libx264",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
        ])
        .arg(output_path)
        .output()
        .with_context(|| "failed to launch ffmpeg (is it on PATH?)")?;

    if !output.status.success() {
        bail!(
            "ffmpeg failed for {}: {}",
            output_path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    Ok(())
}
