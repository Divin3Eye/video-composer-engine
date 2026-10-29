//! Top-level render pipeline: plan -> validate -> composite -> encode.

use anyhow::{bail, Result};
use std::path::Path;
use vce_schema::effective_duration;

use crate::compose::{CompositeContext, CompositorBackend, CpuCompositor, FrameBuffer};
use crate::encode::encode_placeholder;
use crate::plan::{format_validation_errors, load_plan};

/// Validate `plan_path` and write a placeholder MP4 to `output_path`.
///
/// v0 encodes a solid background clip of the plan's duration and dimensions.
/// Actual layer decoding/compositing is the next increment.
pub fn render_plan(plan_path: impl AsRef<Path>, output_path: impl AsRef<Path>) -> Result<()> {
    let plan = load_plan(&plan_path)?;
    vce_schema::validate_plan(&plan).map_err(format_validation_errors)?;

    let duration = effective_duration(&plan);
    if !duration.is_finite() || duration <= 0.0 {
        bail!("cannot render plan: duration is zero (set output.duration_seconds or extend a layer)");
    }

    let mut compositor = CpuCompositor::new(&plan.output);
    let mut frame = FrameBuffer::new(plan.output.width, plan.output.height);
    let ctx = CompositeContext {
        plan: &plan,
        time: 0.0,
    };
    compositor.composite_frame(&ctx, &mut frame)?;

    encode_placeholder(&plan, output_path)?;
    Ok(())
}
