//! Decoding helpers built on the `ffprobe` and `ffmpeg` CLIs.
//!
//! v0 deliberately avoids `ffmpeg-next` linking pain. These helpers provide
//! metadata now and leave frame extraction as the next increment.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Command;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MediaInfo {
    pub path: String,
    pub duration_seconds: Option<f64>,
    pub video: Option<VideoStreamInfo>,
    pub audio: Option<AudioStreamInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct VideoStreamInfo {
    pub codec: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fps: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub codec: Option<String>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
}

/// Probe a media file with `ffprobe`.
pub fn probe_media(path: impl AsRef<Path>) -> Result<MediaInfo> {
    let path = path.as_ref();
    let output = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .with_context(|| "failed to launch ffprobe (is it on PATH?)")?;

    if !output.status.success() {
        bail!(
            "ffprobe failed for {}: {}",
            path.display(),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }

    let value: serde_json::Value =
        serde_json::from_slice(&output.stdout).context("ffprobe returned invalid JSON")?;

    let duration_seconds = value["format"]["duration"]
        .as_str()
        .and_then(|raw| raw.parse::<f64>().ok());

    let mut video = None;
    let mut audio = None;
    if let Some(streams) = value["streams"].as_array() {
        for stream in streams {
            match stream["codec_type"].as_str() {
                Some("video") if video.is_none() => {
                    video = Some(VideoStreamInfo {
                        codec: stream["codec_name"].as_str().map(ToOwned::to_owned),
                        width: stream["width"].as_u64().map(|v| v as u32),
                        height: stream["height"].as_u64().map(|v| v as u32),
                        fps: parse_rational_fps(stream["avg_frame_rate"].as_str()),
                    });
                }
                Some("audio") if audio.is_none() => {
                    audio = Some(AudioStreamInfo {
                        codec: stream["codec_name"].as_str().map(ToOwned::to_owned),
                        sample_rate: stream["sample_rate"]
                            .as_str()
                            .and_then(|raw| raw.parse::<u32>().ok()),
                        channels: stream["channels"].as_u64().map(|v| v as u32),
                    });
                }
                _ => {}
            }
        }
    }

    Ok(MediaInfo {
        path: path.display().to_string(),
        duration_seconds,
        video,
        audio,
    })
}

fn parse_rational_fps(raw: Option<&str>) -> Option<f64> {
    let raw = raw?;
    let (num, den) = raw.split_once('/')?;
    let num = num.parse::<f64>().ok()?;
    let den = den.parse::<f64>().ok()?;
    if den == 0.0 {
        None
    } else {
        Some(num / den)
    }
}
