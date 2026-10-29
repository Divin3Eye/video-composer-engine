//! Top-level render pipeline: plan -> validate -> composite -> encode.

use anyhow::{bail, Result};
use std::path::Path;
use vce_schema::effective_duration;

use crate::compose::{CompositeContext, CompositorBackend, CpuCompositor, FrameBuffer};
use crate::encode::VideoEncoder;
use crate::plan::{format_validation_errors, load_plan};

/// Validate `plan_path` and render the full timeline to `output_path`.
pub fn render_plan(plan_path: impl AsRef<Path>, output_path: impl AsRef<Path>) -> Result<()> {
    let plan = load_plan(&plan_path)?;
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
    let mut encoder = VideoEncoder::new(&plan, output_path)?;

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

    encoder.finish()
}
