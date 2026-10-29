use std::path::{Path, PathBuf};
use std::process::Command;

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "vce_audio_test_{}_{}",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create temp dir");
    dir
}

fn run_ffmpeg(args: &[&str]) {
    let output = Command::new("ffmpeg")
        .args(args)
        .output()
        .expect("launch ffmpeg");
    assert!(
        output.status.success(),
        "ffmpeg failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn generate_tone_sequence(path: &Path) {
    let path = path.to_string_lossy();
    run_ffmpeg(&[
        "-y",
        "-v",
        "error",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=220:sample_rate=48000:duration=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=440:sample_rate=48000:duration=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=880:sample_rate=48000:duration=1",
        "-f",
        "lavfi",
        "-i",
        "sine=frequency=1320:sample_rate=48000:duration=1",
        "-filter_complex",
        "[0:a][1:a][2:a][3:a]concat=n=4:v=0:a=1[out]",
        "-map",
        "[out]",
        "-c:a",
        "pcm_s16le",
        &path,
    ]);
}

fn decode_audio(path: &Path, start: Option<f64>, duration: Option<f64>) -> Vec<f32> {
    let mut command = Command::new("ffmpeg");
    command.args(["-v", "error"]);
    if let Some(start) = start {
        command.args(["-ss", &format!("{start:.6}")]);
    }
    command.arg("-i").arg(path);
    if let Some(duration) = duration {
        command.args(["-t", &format!("{duration:.6}")]);
    }
    command.args(["-vn", "-ac", "1", "-ar", "48000", "-f", "f32le", "-"]);
    let output = command.output().expect("launch ffmpeg decode");
    assert!(
        output.status.success(),
        "ffmpeg decode failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    output
        .stdout
        .chunks_exact(4)
        .map(|bytes| f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
        .collect()
}

fn pearson(left: &[f32], right: &[f32]) -> f64 {
    let len = left.len().min(right.len());
    if len < 2 {
        return 0.0;
    }
    let mut mean_left = 0.0;
    let mut mean_right = 0.0;
    for index in 0..len {
        mean_left += left[index] as f64;
        mean_right += right[index] as f64;
    }
    mean_left /= len as f64;
    mean_right /= len as f64;

    let mut covariance = 0.0;
    let mut variance_left = 0.0;
    let mut variance_right = 0.0;
    for index in 0..len {
        let left_delta = left[index] as f64 - mean_left;
        let right_delta = right[index] as f64 - mean_right;
        covariance += left_delta * right_delta;
        variance_left += left_delta * left_delta;
        variance_right += right_delta * right_delta;
    }
    if variance_left <= f64::EPSILON || variance_right <= f64::EPSILON {
        return 0.0;
    }
    covariance / (variance_left.sqrt() * variance_right.sqrt())
}

fn best_correlation(left: &[f32], right: &[f32]) -> f64 {
    let direct = pearson(left, right);
    if direct > 0.5 {
        return direct;
    }

    let window = 12_000;
    let max_lag = 2_048;
    let mut best = direct;
    for lag in 1..=max_lag {
        let left_start = lag.min(left.len());
        let len = window.min(left.len() - left_start).min(right.len());
        if len < 1_000 {
            break;
        }
        best = best.max(pearson(
            &left[left_start..left_start + len],
            &right[..len],
        ));

        let right_start = lag.min(right.len());
        let len = window.min(left.len()).min(right.len() - right_start);
        if len < 1_000 {
            break;
        }
        best = best.max(pearson(
            &left[..len],
            &right[right_start..right_start + len],
        ));
    }
    best
}

fn rms(samples: &[f32]) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum = samples
        .iter()
        .map(|sample| (*sample as f64) * (*sample as f64))
        .sum::<f64>();
    (sum / samples.len() as f64).sqrt()
}

fn rms_window(samples: &[f32], start_seconds: f64, end_seconds: f64) -> f64 {
    let start = (start_seconds * 48_000.0) as usize;
    let end = ((end_seconds * 48_000.0) as usize).min(samples.len());
    if start >= end {
        return 0.0;
    }
    rms(&samples[start..end])
}

fn mean_volume_db(samples: &[f32]) -> f64 {
    20.0 * rms(samples).max(1e-12).log10()
}

fn render_plan_with_audio_layer(
    dir: &Path,
    fixture: &Path,
    layer: serde_json::Value,
    duration: f64,
) -> PathBuf {
    let plan_path = dir.join("plan.json");
    let output_path = dir.join("output.mp4");
    let plan = serde_json::json!({
        "schema_version": "0.1.0",
        "output": {
            "width": 160,
            "height": 120,
            "fps": 30.0,
            "duration_seconds": duration,
            "background": "#000000"
        },
        "assets": [
            { "id": "music", "path": fixture.to_string_lossy(), "kind": "audio" }
        ],
        "layers": [layer]
    });
    std::fs::write(
        &plan_path,
        serde_json::to_vec_pretty(&plan).expect("serialize plan"),
    )
    .expect("write plan");
    vce_engine::render_plan(&plan_path, &output_path).expect("render plan");
    output_path
}

fn render_music_plan(dir: &Path, fixture: &Path, keyframes: bool) -> PathBuf {
    let mut layer = serde_json::json!({
        "id": "music",
        "type": "audio",
        "asset_id": "music",
        "in": 0.0,
        "out": 2.0,
        "z_order": 0,
        "source_in": 1.0,
        "source_out": 3.0,
        "volume": 0.8
    });
    if keyframes {
        layer["keyframes"] = serde_json::json!({
            "volume": [
                { "t": 0.0, "v": 0.8 },
                { "t": 1.0, "v": 0.1 },
                { "t": 2.0, "v": 0.8 }
            ]
        });
    }
    render_plan_with_audio_layer(dir, fixture, layer, 2.0)
}

#[test]
fn audio_mix_honors_source_in_and_volume() {
    let dir = temp_dir("source_in");
    let fixture = dir.join("tones.wav");
    generate_tone_sequence(&fixture);

    let output_path = render_music_plan(&dir, &fixture, false);

    let output = decode_audio(&output_path, None, None);
    let expected = decode_audio(&fixture, Some(1.0), Some(2.0));

    let correlation = best_correlation(&output, &expected);
    let output_db = mean_volume_db(&output);
    let expected_db = mean_volume_db(&expected);

    assert!(
        correlation > 0.5,
        "output does not match the trimmed source window (corr={correlation:.3})"
    );
    assert!(
        output_db > -30.0,
        "mixed audio is pathologically quiet ({output_db:.1} dBFS)"
    );
    assert!(
        (output_db - expected_db).abs() < 6.0,
        "mixed level {output_db:.1} dBFS is far from expected {expected_db:.1} dBFS"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audio_mix_accepts_volume_keyframes() {
    let dir = temp_dir("keyframes");
    let fixture = dir.join("tones.wav");
    generate_tone_sequence(&fixture);

    let output_path = render_music_plan(&dir, &fixture, true);

    let output = decode_audio(&output_path, None, None);
    let expected = decode_audio(&fixture, Some(1.0), Some(2.0));
    let mut expected_envelope = expected.clone();
    for (index, sample) in expected_envelope.iter_mut().enumerate() {
        let t = index as f64 / 48_000.0;
        let gain = if t <= 1.0 {
            0.8 + (0.1 - 0.8) * t
        } else {
            0.1 + (0.8 - 0.1) * (t - 1.0)
        };
        *sample *= gain as f32;
    }

    let correlation = best_correlation(&output, &expected_envelope);
    let start_level = rms_window(&output, 0.0, 0.25);
    let middle_level = rms_window(&output, 0.875, 1.125);
    let end_level = rms_window(&output, 1.75, 2.0);
    let output_db = mean_volume_db(&output);

    assert!(
        correlation > 0.5,
        "keyframed output does not match the trimmed source window (corr={correlation:.3})"
    );
    assert!(
        middle_level < start_level * 0.5 && middle_level < end_level * 0.5,
        "volume keyframes did not duck the middle of the layer (start={start_level:.3}, middle={middle_level:.3}, end={end_level:.3})"
    );
    assert!(
        output_db > -30.0,
        "keyframed mix is pathologically quiet ({output_db:.1} dBFS)"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn silent_render_without_audio_layers_still_works() {
    let dir = temp_dir("silent");
    let plan_path = dir.join("plan.json");
    let output_path = dir.join("output.mp4");
    let plan = serde_json::json!({
        "schema_version": "0.1.0",
        "output": {
            "width": 160,
            "height": 120,
            "fps": 30.0,
            "duration_seconds": 0.5,
            "background": "#000000"
        },
        "layers": [
            { "id": "fill", "type": "solid", "in": 0.0, "out": 0.5, "z_order": 0, "color": "#112233" }
        ]
    });
    std::fs::write(&plan_path, serde_json::to_vec_pretty(&plan).expect("serialize plan"))
        .expect("write plan");

    vce_engine::render_plan(&plan_path, &output_path).expect("render silent plan");

    let probe = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "a",
            "-show_entries",
            "stream=index",
            "-of",
            "csv=p=0",
        ])
        .arg(&output_path)
        .output()
        .expect("launch ffprobe");
    assert!(probe.status.success(), "ffprobe failed");
    assert!(
        probe.stdout.is_empty(),
        "silent render unexpectedly contains an audio stream"
    );

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn audio_mix_honors_layer_in_delay() {
    let dir = temp_dir("delay");
    let fixture = dir.join("tones.wav");
    generate_tone_sequence(&fixture);

    let layer = serde_json::json!({
        "id": "music",
        "type": "audio",
        "asset_id": "music",
        "in": 0.5,
        "out": 2.0,
        "z_order": 0,
        "source_in": 1.0,
        "source_out": 2.5,
        "volume": 0.8
    });
    let output_path = render_plan_with_audio_layer(&dir, &fixture, layer, 2.0);

    let output = decode_audio(&output_path, None, None);
    let segment = decode_audio(&fixture, Some(1.0), Some(1.5));
    let mut expected = vec![0.0_f32; 24_000];
    expected.extend(segment);

    let correlation = best_correlation(&output, &expected);
    let before_delay = rms_window(&output, 0.0, 0.4);
    let after_delay = rms_window(&output, 0.6, 1.4);

    assert!(
        correlation > 0.5,
        "delayed layer does not match the expected timeline (corr={correlation:.3})"
    );
    assert!(
        before_delay < after_delay * 0.1,
        "layer audio was not delayed to its timeline in point (before={before_delay:.4}, after={after_delay:.4})"
    );

    let _ = std::fs::remove_dir_all(&dir);
}
