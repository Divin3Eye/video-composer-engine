//! Video Composer Engine v0.
//!
//! Pipeline: load plan -> validate -> decode (ffprobe/ffmpeg) -> composite on CPU
//! -> encode with the ffmpeg CLI. The GPU backend is intentionally deferred.

pub mod compose;
pub mod decode;
pub mod encode;
pub mod gpu;
pub mod plan;
pub mod render;

mod effects;
mod font;

pub use compose::{CompositeContext, CompositorBackend, CpuCompositor, FrameBuffer};
pub use decode::{probe_media, DecodedFrame, FrameDecoder, MediaInfo};
pub use encode::VideoEncoder;
pub use plan::load_plan;
pub use render::render_plan;
