//! CPU compositor. v0 clears the frame to the plan background; layer rendering
//! and effects arrive in later increments.

use anyhow::Result;
use vce_schema::{parse_hex_color, Output, Plan};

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

/// CPU backend. Currently clears to the background color only.
pub struct CpuCompositor {
    background: String,
}

impl CpuCompositor {
    pub fn new(output: &Output) -> Self {
        Self {
            background: output.background().to_string(),
        }
    }
}

impl CompositorBackend for CpuCompositor {
    fn composite_frame(&mut self, _ctx: &CompositeContext<'_>, frame: &mut FrameBuffer) -> Result<()> {
        frame.clear(&self.background);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clear_writes_opaque_rgba() {
        let mut frame = FrameBuffer::new(2, 2);
        frame.clear("#112233");
        assert_eq!(frame.rgba.len(), 16);
        assert_eq!(&frame.rgba[0..4], &[0x11, 0x22, 0x33, 0xff]);
        assert_eq!(&frame.rgba[12..16], &[0x11, 0x22, 0x33, 0xff]);
    }
}
