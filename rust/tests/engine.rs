//! Engine tests: pure helpers plus one real ffmpeg round-trip.

use std::sync::mpsc;
use std::time::Duration;

use squeeze::engine::{self, CancelToken, EncodeConfig, HardwareSupport, ProbeInfo, WorkerEvent};
use squeeze::presets::{CropTemplate, Encoder, OutputFormat, Preset, Resolution};

fn info(width: u32, height: u32) -> ProbeInfo {
    ProbeInfo {
        probed: true,
        duration: 10.0,
        width,
        height,
        ..Default::default()
    }
}

#[test]
fn trim_range_ignores_full_length_and_validates() {
    assert_eq!(engine::trim_range("", "", 100.0), None);
    assert_eq!(engine::trim_range("0", "", 100.0), None);
    assert_eq!(engine::trim_range("10", "20", 100.0), Some((10.0, 20.0)));
    // Clamped to the duration.
    assert_eq!(engine::trim_range("90", "500", 100.0), Some((90.0, 100.0)));
    // Empty range.
    assert_eq!(engine::trim_range("50", "50", 100.0), None);
    // No duration.
    assert_eq!(engine::trim_range("1", "2", 0.0), None);
}

#[test]
fn scaling_never_upscales() {
    use Resolution::*;
    // 4K landscape → 1080p keeps 16:9.
    assert_eq!(
        engine::scaled_dimensions(P1080, 3840, 2160),
        Some((1920, 1080))
    );
    // Already 1080p → untouched.
    assert_eq!(engine::scaled_dimensions(P1080, 1920, 1080), None);
    // Small source → untouched.
    assert_eq!(engine::scaled_dimensions(P1080, 640, 360), None);
    // Portrait limits the width: "1080p" is 1080×1920 here.
    assert_eq!(
        engine::scaled_dimensions(P1080, 2160, 3840),
        Some((1080, 1920))
    );
    // Original means no filter.
    assert_eq!(engine::scaled_filter(Original, 3840, 2160), None);
    // Unknown dimensions still guard against upscaling.
    assert_eq!(
        engine::scaled_filter(P720, 0, 0).as_deref(),
        Some("scale=-2:min(720\\,ih)")
    );
}

#[test]
fn crop_is_centered_and_even() {
    let portrait = info(1080, 1920);
    let (w, h) = engine::crop_dimensions(&portrait, CropTemplate::Wide, 0, 0);
    assert_eq!(w, 1080);
    assert_eq!(h % 2, 0);
    assert_eq!(h, 606);

    assert_eq!(
        engine::crop_filter_string(1080, 1920, 1080, 606).as_deref(),
        Some("crop=1080:606:0:657")
    );
    // No crop when the template is original.
    assert_eq!(
        engine::crop_dimensions(&portrait, CropTemplate::Original, 0, 0),
        (1080, 1920)
    );
    // Custom is clamped to the source.
    assert_eq!(
        engine::crop_dimensions(&portrait, CropTemplate::Custom, 9999, 1000),
        (1080, 1000)
    );
}

#[test]
fn bitrate_cap_never_exceeds_source() {
    assert_eq!(engine::bitrate_cap_mbps(Preset::Balanced, 0.0), 8.0);
    assert_eq!(engine::bitrate_cap_mbps(Preset::Balanced, 5_000_000.0), 5.0);
    assert_eq!(
        engine::bitrate_cap_mbps(Preset::Balanced, 20_000_000.0),
        8.0
    );
    assert_eq!(engine::format_bitrate_mbps(8.0), "8M");
    assert_eq!(engine::format_bitrate_mbps(2.5), "2.5M");
}

#[test]
fn estimate_is_bitrate_times_duration() {
    // Balanced assumes 3 Mbps → 100 s ≈ 37.5 MB.
    assert_eq!(engine::estimated_bytes(Preset::Balanced, 100.0), 37_500_000);
    assert_eq!(engine::estimated_bytes(Preset::Balanced, 0.0), 0);
}

#[test]
fn ffmpeg_is_found_when_installed() {
    if engine::find_tool("ffmpeg").is_none() {
        eprintln!("skipping: ffmpeg is not installed");
        return;
    }
    assert!(engine::find_tool("ffprobe").is_some());
}

/// Generates a tiny clip, probes it and compresses it through the real engine.
#[test]
fn compresses_a_real_video() {
    let Some(ffmpeg) = engine::find_tool("ffmpeg") else {
        eprintln!("skipping: ffmpeg is not installed");
        return;
    };
    let dir = std::env::temp_dir().join(format!("squeeze-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let input = dir.join("input.mp4");
    let output = dir.join("input_compressed.mp4");

    let status = std::process::Command::new(&ffmpeg)
        .args([
            "-y",
            "-hide_banner",
            "-loglevel",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=640x360:rate=30:duration=2",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:v",
            "libx264",
            "-preset",
            "ultrafast",
            "-c:a",
            "aac",
            "-shortest",
        ])
        .arg(&input)
        .status()
        .expect("spawn ffmpeg");
    assert!(status.success());

    let probe = engine::probe_input(&input);
    assert!(probe.probed);
    assert_eq!(probe.width, 640);
    assert_eq!(probe.audio_codec.as_deref(), Some("aac"));

    let config = EncodeConfig {
        preset: Preset::Balanced,
        encoder: Encoder::SoftwareX264,
        resolution: Resolution::Original,
        crop: CropTemplate::Original,
        custom_crop_w: 0,
        custom_crop_h: 0,
        trim: None,
        format: OutputFormat::Mp4,
        audio_only: false,
    };
    let (tx, rx) = mpsc::channel();
    engine::spawn_compression(
        input.clone(),
        output.clone(),
        config,
        HardwareSupport::default(),
        CancelToken::new(),
        tx,
    );

    let mut finished = false;
    while let Ok(event) = rx.recv_timeout(Duration::from_secs(120)) {
        match event {
            WorkerEvent::Finished { size, .. } => {
                assert!(size > 0);
                finished = true;
                break;
            }
            WorkerEvent::Failed { message, .. } => panic!("compression failed: {message}"),
            _ => {}
        }
    }
    assert!(finished, "no Finished event");
    assert!(output.exists());
    assert!(engine::file_size(&output) > 0);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cancel_before_start_never_launches() {
    let cancel = CancelToken::new();
    cancel.cancel();
    assert!(cancel.is_cancelled());

    // A cancelled job must not leave a file behind, even if ffmpeg exists.
    let dir = std::env::temp_dir().join(format!("squeeze-cancel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let output = dir.join("out.mp4");
    let (tx, rx) = mpsc::channel();
    let config = EncodeConfig {
        preset: Preset::Balanced,
        encoder: Encoder::SoftwareX264,
        resolution: Resolution::Original,
        crop: CropTemplate::Original,
        custom_crop_w: 0,
        custom_crop_h: 0,
        trim: None,
        format: OutputFormat::Mp4,
        audio_only: false,
    };
    engine::spawn_compression(
        std::path::PathBuf::from("/nonexistent/input.mp4"),
        output.clone(),
        config,
        HardwareSupport::default(),
        cancel,
        tx,
    );
    let mut cancelled = false;
    while let Ok(event) = rx.recv_timeout(Duration::from_secs(10)) {
        if let WorkerEvent::Cancelled { .. } = event {
            cancelled = true;
            break;
        }
    }
    assert!(cancelled, "expected a Cancelled event");
    assert!(!output.exists());
    let _ = std::fs::remove_dir_all(&dir);
}
