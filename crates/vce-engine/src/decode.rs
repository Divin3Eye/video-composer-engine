//! Decoding helpers built on the `ffprobe` and `ffmpeg` CLIs.
//!
//! Frames are extracted as raw RGBA through a pipe. Video frames are decoded in
//! small chunks (12 frames) and inserted into a bounded LRU keyed by
//! `(asset_id, source_frame_index)`. This keeps process startup overhead low
//! while avoiding large decoded-frame working sets.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::io::Read;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Arc;
use vce_schema::{Asset, AssetKind};

const DECODE_CHUNK: u32 = 12;
const DEFAULT_CACHE_FRAMES: usize = 16;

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

/// One decoded frame in native source resolution, RGBA8.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

struct AssetInfo {
    path: String,
    kind: AssetKind,
    media: MediaInfo,
}

/// Small LRU cache of decoded frames plus lazy asset probing.
pub struct FrameDecoder {
    assets: HashMap<String, AssetInfo>,
    cache: HashMap<(String, u32), Arc<DecodedFrame>>,
    order: VecDeque<(String, u32)>,
    capacity: usize,
    last_frame: HashMap<String, (u32, Arc<DecodedFrame>)>,
}

impl FrameDecoder {
    pub fn new(assets: &[Asset]) -> Self {
        let mut map = HashMap::new();
        for asset in assets {
            map.insert(
                asset.id.clone(),
                AssetInfo {
                    path: asset.path.clone(),
                    kind: asset.kind,
                    media: MediaInfo {
                        path: asset.path.clone(),
                        duration_seconds: None,
                        video: None,
                        audio: None,
                    },
                },
            );
        }
        Self {
            assets: map,
            cache: HashMap::new(),
            order: VecDeque::new(),
            capacity: DEFAULT_CACHE_FRAMES,
            last_frame: HashMap::new(),
        }
    }

    pub fn empty() -> Self {
        Self {
            assets: HashMap::new(),
            cache: HashMap::new(),
            order: VecDeque::new(),
            capacity: DEFAULT_CACHE_FRAMES,
            last_frame: HashMap::new(),
        }
    }

    pub fn with_capacity(mut self, capacity: usize) -> Self {
        self.capacity = capacity.max(1);
        self
    }

    pub fn cached_frames(&self) -> usize {
        self.cache.len()
    }

    /// Decode the frame for `asset_id` at source time `time_seconds`.
    pub fn frame_at(&mut self, asset_id: &str, time_seconds: f64) -> Result<Arc<DecodedFrame>> {
        self.ensure_probed(asset_id)?;
        let info = self
            .assets
            .get(asset_id)
            .with_context(|| format!("unknown asset {asset_id}"))?;
        let kind = info.kind;
        match kind {
            AssetKind::Image => self.frame_by_index(asset_id, 0),
            AssetKind::Video => {
                let fps = info
                    .media
                    .video
                    .as_ref()
                    .and_then(|v| v.fps)
                    .filter(|f| f.is_finite() && *f > 0.0)
                    .unwrap_or(30.0);
                let duration = info.media.duration_seconds.unwrap_or(f64::INFINITY);
                let mut t = time_seconds.max(0.0);
                if duration.is_finite() && duration > 0.0 {
                    t = t.min((duration - 1.0 / fps).max(0.0));
                }
                let index = (t * fps).floor() as u32;
                self.frame_by_index(asset_id, index)
            }
            AssetKind::Audio | AssetKind::Lut => {
                bail!("asset {asset_id} is not a visual asset")
            }
        }
    }

    fn ensure_probed(&mut self, asset_id: &str) -> Result<()> {
        let needs_probe = match self.assets.get(asset_id) {
            None => bail!("unknown asset {asset_id}"),
            Some(info) => info.media.video.is_none() && info.kind != AssetKind::Audio,
        };
        if !needs_probe {
            return Ok(());
        }
        let path = self.assets[asset_id].path.clone();
        let media = probe_media(&path)?;
        if let Some(info) = self.assets.get_mut(asset_id) {
            info.media = media;
        }
        Ok(())
    }

    fn frame_by_index(&mut self, asset_id: &str, index: u32) -> Result<Arc<DecodedFrame>> {
        if let Some(frame) = self.get_cached(asset_id, index) {
            return Ok(frame);
        }
        if let Some((last_index, frame)) = self.last_frame.get(asset_id) {
            if *last_index == index {
                return Ok(Arc::clone(frame));
            }
        }
        let (path, kind, width, height, fps) = {
            let info = self
                .assets
                .get(asset_id)
                .with_context(|| format!("unknown asset {asset_id}"))?;
            let video = info
                .media
                .video
                .as_ref()
                .with_context(|| format!("asset {asset_id} has no video stream"))?;
            let width = video.width.context("decoded asset has no width")?;
            let height = video.height.context("decoded asset has no height")?;
            let fps = video
                .fps
                .filter(|f| f.is_finite() && *f > 0.0)
                .unwrap_or(30.0);
            (info.path.clone(), info.kind, width, height, fps)
        };

        match kind {
            AssetKind::Image => {
                let frame = extract_single_frame(&path, width, height)?;
                let frame = Arc::new(frame);
                self.insert(asset_id, 0, Arc::clone(&frame));
                self.last_frame.insert(asset_id.to_string(), (0, Arc::clone(&frame)));
                Ok(frame)
            }
            AssetKind::Video => {
                let chunk_start = (index / DECODE_CHUNK) * DECODE_CHUNK;
                let start_time = chunk_start as f64 / fps;
                let frames = extract_chunk(&path, start_time, DECODE_CHUNK, width, height)?;
                if frames.is_empty() {
                    bail!(
                        "ffmpeg decoded no frames for {} at {start_time:.3}s",
                        path
                    );
                }
                for (offset, frame) in frames.into_iter().enumerate() {
                    self.insert(asset_id, chunk_start + offset as u32, Arc::new(frame));
                }
                if let Some(frame) = self.get_cached(asset_id, index) {
                    self.last_frame
                        .insert(asset_id.to_string(), (index, Arc::clone(&frame)));
                    return Ok(frame);
                }
                self.get_cached(asset_id, index).with_context(|| {
                    format!(
                        "frame index {index} was not produced for {asset_id} near {start_time:.3}s"
                    )
                })
            }
            AssetKind::Audio | AssetKind::Lut => {
                bail!("asset {asset_id} is not a visual asset")
            }
        }
    }

    fn get_cached(&mut self, asset_id: &str, index: u32) -> Option<Arc<DecodedFrame>> {
        let key = (asset_id.to_string(), index);
        let frame = self.cache.get(&key).cloned()?;
        self.order.retain(|item| item != &key);
        self.order.push_back(key);
        Some(frame)
    }

    fn insert(&mut self, asset_id: &str, index: u32, frame: Arc<DecodedFrame>) {
        let key = (asset_id.to_string(), index);
        self.cache.insert(key.clone(), frame);
        self.order.retain(|item| item != &key);
        self.order.push_back(key);
        while self.cache.len() > self.capacity {
            if let Some(old) = self.order.pop_front() {
                self.cache.remove(&old);
            } else {
                break;
            }
        }
    }
}

fn extract_single_frame(path: &str, width: u32, height: u32) -> Result<DecodedFrame> {
    let frames = extract_chunk(path, 0.0, 1, width, height)?;
    frames
        .into_iter()
        .next()
        .with_context(|| format!("ffmpeg decoded no frame for image {path}"))
}

fn extract_chunk(
    path: &str,
    start_time: f64,
    count: u32,
    width: u32,
    height: u32,
) -> Result<Vec<DecodedFrame>> {
    let frame_size = width as usize * height as usize * 4;
    if frame_size == 0 {
        bail!("cannot decode a zero-sized frame");
    }
    let mut child = Command::new("ffmpeg")
        .args(["-v", "error"])
        .args(["-ss", &format!("{start_time:.6}")])
        .args(["-i", path])
        .args(["-frames:v", &count.to_string()])
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| "failed to launch ffmpeg (is it on PATH?)")?;

    let mut stdout = child.stdout.take().context("ffmpeg stdout unavailable")?;
    let mut stderr = child.stderr.take();
    let mut frames = Vec::with_capacity(count as usize);
    let mut buffer = vec![0_u8; frame_size];
    loop {
        if frames.len() >= count as usize {
            break;
        }
        match stdout.read_exact(&mut buffer) {
            Ok(()) => frames.push(DecodedFrame {
                width,
                height,
                rgba: buffer.clone(),
            }),
            Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(error) => {
                let _ = child.kill();
                return Err(error).with_context(|| format!("failed to read ffmpeg frame from {path}"));
            }
        }
    }
    drop(stdout);
    let status = child.wait().context("failed waiting for ffmpeg")?;
    if !status.success() {
        let mut message = String::new();
        if let Some(err) = stderr.as_mut() {
            let _ = err.read_to_string(&mut message);
        }
        bail!(
            "ffmpeg failed decoding {} near {:.3}s: {}",
            path,
            start_time,
            message.trim()
        );
    }
    Ok(frames)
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
