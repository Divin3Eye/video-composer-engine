//! Encoding via the `ffmpeg` CLI.
//!
//! Frames are streamed to a persistent ffmpeg process as `rawvideo` RGBA and
//! encoded to H.264/yuv420p MP4. Keeping the pipe in-process avoids writing
//! intermediate image sequences and avoids native FFmpeg linking.

use anyhow::{bail, Context, Result};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use vce_schema::Plan;

use crate::compose::FrameBuffer;

/// An ffmpeg process accepting raw RGBA frames on stdin.
pub struct VideoEncoder {
    child: Child,
    stdin: Option<ChildStdin>,
    width: u32,
    height: u32,
    output_path: PathBuf,
    frame_bytes: usize,
}

impl VideoEncoder {
    pub fn new(plan: &Plan, output_path: impl AsRef<Path>) -> Result<Self> {
        let output_path = output_path.as_ref().to_path_buf();
        if plan.output.width == 0 || plan.output.height == 0 {
            bail!("cannot encode zero-sized output");
        }
        if let Some(parent) = output_path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent).with_context(|| {
                    format!("failed to create output directory {}", parent.display())
                })?;
            }
        }

        let size = format!("{}x{}", plan.output.width, plan.output.height);
        let fps = format!("{}", plan.output.fps);
        let preset = std::env::var("VCE_X264_PRESET").unwrap_or_else(|_| "veryfast".to_string());
        let mut child = Command::new("ffmpeg")
            .args([
                "-y",
                "-hide_banner",
                "-loglevel",
                "error",
                "-f",
                "rawvideo",
                "-pix_fmt",
                "rgba",
                "-s",
                &size,
                "-r",
                &fps,
                "-i",
                "-",
                "-an",
                "-c:v",
                "libx264",
                "-preset",
                &preset,
                "-pix_fmt",
                "yuv420p",
                "-movflags",
                "+faststart",
            ])
            .arg(&output_path)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::inherit())
            .spawn()
            .with_context(|| "failed to launch ffmpeg (is it on PATH?)")?;
        let stdin = child.stdin.take().context("ffmpeg stdin unavailable")?;

        Ok(Self {
            child,
            stdin: Some(stdin),
            width: plan.output.width,
            height: plan.output.height,
            output_path,
            frame_bytes: plan.output.width as usize * plan.output.height as usize * 4,
        })
    }

    pub fn write_frame(&mut self, frame: &FrameBuffer) -> Result<()> {
        if frame.width != self.width || frame.height != self.height {
            bail!(
                "frame size {}x{} does not match encoder {}x{}",
                frame.width,
                frame.height,
                self.width,
                self.height
            );
        }
        if frame.rgba.len() != self.frame_bytes {
            bail!("frame buffer has {} bytes, expected {}", frame.rgba.len(), self.frame_bytes);
        }
        let stdin = self.stdin.as_mut().context("encoder already finished")?;
        stdin
            .write_all(&frame.rgba)
            .context("failed writing frame to ffmpeg")?;
        Ok(())
    }

    pub fn finish(mut self) -> Result<()> {
        if let Some(stdin) = self.stdin.take() {
            drop(stdin);
        }
        let status = self
            .child
            .wait()
            .with_context(|| format!("failed waiting for ffmpeg writing {}", self.output_path.display()))?;
        if !status.success() {
            bail!(
                "ffmpeg failed writing {} (exit {status})",
                self.output_path.display()
            );
        }
        Ok(())
    }
}
