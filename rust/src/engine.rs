//! ffmpeg/ffprobe engine: probing, argument building, progress and cancel.
//!
//! The argument list is a direct port of the Swift `buildArguments` so both
//! builds produce comparable output. Platform differences are handled by
//! picking a hardware encoder that actually exists in this ffmpeg build and
//! falling back to libx264.

use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use crate::presets::{CropTemplate, Encoder, OutputFormat, Preset, Resolution};

#[derive(Clone, Debug, Default)]
pub struct ProbeInfo {
    pub probed: bool,
    pub duration: f64,
    /// Overall source bitrate in bits/sec.
    pub bitrate: f64,
    pub video_codec: Option<String>,
    pub audio_codec: Option<String>,
    pub width: u32,
    pub height: u32,
    pub fps: f64,
    pub audio_sample_rate: u32,
    pub audio_channels: u32,
    pub is_hdr: bool,
}

/// Hardware encoders this machine's ffmpeg actually exposes.
#[derive(Clone, Debug, Default)]
pub struct HardwareSupport {
    pub h264: Option<String>,
    pub hevc: Option<String>,
}

impl HardwareSupport {
    pub fn codec_for(&self, encoder: Encoder) -> Option<&str> {
        match encoder {
            Encoder::HardwareH264 => self.h264.as_deref(),
            Encoder::HardwareHEVC => self.hevc.as_deref(),
            Encoder::SoftwareX264 => None,
        }
    }
}

#[derive(Clone, Debug)]
pub struct EncodeConfig {
    pub preset: Preset,
    pub encoder: Encoder,
    pub resolution: Resolution,
    pub crop: CropTemplate,
    pub custom_crop_w: u32,
    pub custom_crop_h: u32,
    /// Output-side trim in seconds.
    pub trim: Option<(f64, f64)>,
    pub format: OutputFormat,
    pub audio_only: bool,
}

pub enum WorkerEvent {
    Probed(ProbeInfo),
    Status(String),
    Progress {
        fraction: f64,
        eta_secs: Option<f64>,
        speed_x: Option<f64>,
        fps: Option<u32>,
    },
    Finished {
        output: PathBuf,
        size: u64,
        elapsed: f64,
    },
    Failed {
        message: String,
        elapsed: f64,
    },
    Cancelled {
        elapsed: f64,
    },
}

/// Shared cancel state. Cancel may land before ffmpeg starts (while ffprobe is
/// still running) or after; both paths are safe, and an unlaunched process is
/// never "terminated".
pub struct CancelToken {
    cancelled: AtomicBool,
    pid: Mutex<Option<u32>>,
}

impl CancelToken {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            cancelled: AtomicBool::new(false),
            pid: Mutex::new(None),
        })
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::SeqCst);
        let pid = *self.pid.lock().unwrap();
        if let Some(pid) = pid {
            terminate_process(pid);
        }
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    /// Returns false when the run was cancelled before the pid was recorded.
    fn register(&self, pid: u32) -> bool {
        let mut slot = self.pid.lock().unwrap();
        if self.cancelled.load(Ordering::SeqCst) {
            return false;
        }
        *slot = Some(pid);
        true
    }

    fn clear(&self) {
        *self.pid.lock().unwrap() = None;
    }
}

fn terminate_process(pid: u32) {
    #[cfg(unix)]
    {
        let _ = Command::new("kill")
            .args(["-TERM", &pid.to_string()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &pid.to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Locate an ffmpeg-family binary: bundled next to the app, then PATH, then
/// the usual install locations.
pub fn find_tool(name: &str) -> Option<PathBuf> {
    let file_name = if cfg!(windows) {
        format!("{name}.exe")
    } else {
        name.to_string()
    };

    // 1. Bundled beside the executable (best for distribution).
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            let candidate = dir.join(&file_name);
            if candidate.is_file() {
                return Some(candidate);
            }
        }
    }

    // 2. Directories from PATH.
    if let Some(path_var) = std::env::var_os("PATH") {
        let extensions: Vec<String> = if cfg!(windows) {
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".EXE;.CMD;.BAT".into())
                .split(';')
                .map(|s| s.to_lowercase())
                .collect()
        } else {
            vec![String::new()]
        };
        for dir in std::env::split_paths(&path_var) {
            for ext in &extensions {
                let mut candidate = dir.join(name);
                if !ext.is_empty() {
                    candidate.set_extension(ext.trim_start_matches('.'));
                }
                if candidate.is_file() {
                    return Some(candidate);
                }
            }
        }
    }

    // 3. Common install locations that GUI apps often miss.
    let fallbacks: &[&str] = if cfg!(target_os = "macos") {
        &[
            "/opt/homebrew/bin",
            "/usr/local/bin",
            "/opt/local/bin",
            "/usr/bin",
        ]
    } else if cfg!(target_os = "windows") {
        &[]
    } else {
        &["/usr/bin", "/usr/local/bin", "/snap/bin"]
    };
    for dir in fallbacks {
        let candidate = Path::new(dir).join(&file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Ask ffmpeg which encoders it has, restricted to ones that work unattended
/// on this platform (VAAPI needs a device + upload filter, so it is skipped).
pub fn detect_hardware(ffmpeg: &Path) -> HardwareSupport {
    let mut support = HardwareSupport::default();
    let Ok(out) = Command::new(ffmpeg)
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output()
    else {
        return support;
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let available: Vec<&str> = text
        .lines()
        .filter_map(|line| line.split_whitespace().nth(1))
        .collect();

    let pick = |candidates: &[&str]| -> Option<String> {
        candidates
            .iter()
            .find(|name| available.iter().any(|a| a.eq_ignore_ascii_case(name)))
            .map(|s| s.to_string())
    };

    let h264_candidates: &[&str] = if cfg!(target_os = "macos") {
        &["h264_videotoolbox"]
    } else if cfg!(target_os = "windows") {
        &["h264_nvenc", "h264_qsv", "h264_amf", "h264_mf"]
    } else {
        &["h264_nvenc", "h264_qsv"]
    };
    let hevc_candidates: &[&str] = if cfg!(target_os = "macos") {
        &["hevc_videotoolbox"]
    } else if cfg!(target_os = "windows") {
        &["hevc_nvenc", "hevc_qsv", "hevc_amf"]
    } else {
        &["hevc_nvenc", "hevc_qsv"]
    };

    support.h264 = pick(h264_candidates);
    support.hevc = pick(hevc_candidates);
    support
}

/// One ffprobe pass: duration, codecs, dimensions, HDR flag.
/// A zeroed result means "unknown" — callers fall back to safe defaults.
pub fn probe_input(path: &Path) -> ProbeInfo {
    let mut info = ProbeInfo::default();
    let Some(ffprobe) = find_tool("ffprobe") else {
        return info;
    };
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-of",
            "json",
            "-show_entries",
            "format=duration,bit_rate:stream=codec_type,codec_name,width,height,avg_frame_rate,sample_rate,channels,color_transfer,disposition",
        ])
        .arg(path)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    let Ok(out) = output else { return info };
    // ffprobe exits non-zero on unreadable files yet still prints "{}".
    if !out.status.success() {
        return info;
    }
    let Ok(json) = serde_json::from_slice::<serde_json::Value>(&out.stdout) else {
        return info;
    };

    info.probed = true;
    if let Some(format) = json.get("format") {
        info.duration = json_number(format.get("duration"));
        info.bitrate = json_number(format.get("bit_rate"));
    }
    if let Some(streams) = json.get("streams").and_then(|s| s.as_array()) {
        for stream in streams {
            let kind = stream.get("codec_type").and_then(|v| v.as_str());
            let attached_pic = stream
                .get("disposition")
                .and_then(|d| d.get("attached_pic"))
                .and_then(|v| v.as_u64())
                == Some(1);
            match kind {
                Some("video") if !attached_pic && info.video_codec.is_none() => {
                    info.video_codec = stream
                        .get("codec_name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    info.width = stream.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    info.height = stream.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                    info.fps =
                        parse_frame_rate(stream.get("avg_frame_rate").and_then(|v| v.as_str()));
                    // PQ and both HLG spellings ffprobe emits.
                    info.is_hdr = matches!(
                        stream.get("color_transfer").and_then(|v| v.as_str()),
                        Some("smpte2084") | Some("arib-67") | Some("arib-std-b67")
                    );
                }
                Some("audio") if info.audio_codec.is_none() => {
                    info.audio_codec = stream
                        .get("codec_name")
                        .and_then(|v| v.as_str())
                        .map(str::to_string);
                    info.audio_sample_rate = json_number(stream.get("sample_rate")) as u32;
                    info.audio_channels =
                        stream.get("channels").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
                }
                _ => {}
            }
        }
    }
    info
}

fn json_number(value: Option<&serde_json::Value>) -> f64 {
    match value {
        Some(serde_json::Value::String(s)) => s.parse().unwrap_or(0.0),
        Some(serde_json::Value::Number(n)) => n.as_f64().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Parses ffprobe's "num/den" frame rate (e.g. "30/1", "30000/1001").
fn parse_frame_rate(value: Option<&str>) -> f64 {
    let Some(value) = value.filter(|v| !v.is_empty()) else {
        return 0.0;
    };
    let parts: Vec<f64> = value
        .split('/')
        .filter_map(|p| p.parse::<f64>().ok())
        .collect();
    match parts.as_slice() {
        [num, den] if *den != 0.0 => num / den,
        [only] => *only,
        _ => 0.0,
    }
}

enum CodecFamily {
    VideoToolbox,
    X264,
    Nvenc,
    Qsv,
    Amf,
    Other,
}

fn family_of(codec: &str) -> CodecFamily {
    if codec.contains("videotoolbox") {
        CodecFamily::VideoToolbox
    } else if codec == "libx264" {
        CodecFamily::X264
    } else if codec.contains("nvenc") {
        CodecFamily::Nvenc
    } else if codec.contains("qsv") {
        CodecFamily::Qsv
    } else if codec.contains("amf") {
        CodecFamily::Amf
    } else {
        CodecFamily::Other
    }
}

/// Chooses the codec for a run, falling back to libx264 when this machine's
/// ffmpeg has no matching hardware encoder.
pub fn select_codec(encoder: Encoder, hw: &HardwareSupport) -> (String, bool) {
    match hw.codec_for(encoder) {
        Some(codec) => (codec.to_string(), true),
        None => ("libx264".to_string(), false),
    }
}

/// Builds the optimized ffmpeg argument list (a port of `buildArguments`).
pub fn build_arguments(
    input: &Path,
    output: &Path,
    cfg: &EncodeConfig,
    info: &ProbeInfo,
    hw: &HardwareSupport,
) -> Vec<String> {
    let mut args: Vec<String> = [
        "-hide_banner",
        "-nostats",
        "-loglevel",
        "error",
        "-progress",
        "pipe:1",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();

    // Decode offload only where VideoToolbox exists and the codec is supported.
    if cfg!(target_os = "macos")
        && info.probed
        && matches!(info.video_codec.as_deref(), Some("h264") | Some("hevc"))
    {
        args.push("-hwaccel".into());
        args.push("videotoolbox".into());
    }

    args.push("-i".into());
    args.push(input.to_string_lossy().into());

    if cfg.audio_only {
        if let Some((start, end)) = cfg.trim {
            args.push("-ss".into());
            args.push(seconds_arg(start));
            args.push("-to".into());
            args.push(seconds_arg(end));
        }
        args.push("-vn".into());
        if info.audio_codec.as_deref() == Some("aac") {
            args.push("-c:a".into());
            args.push("copy".into());
        } else {
            push_audio_args(&mut args);
        }
        args.push("-threads".into());
        args.push("0".into());
        args.push("-movflags".into());
        args.push("+faststart".into());
        args.push("-y".into());
        args.push(output.to_string_lossy().into());
        return args;
    }

    let (codec, _hardware) = select_codec(cfg.encoder, hw);
    args.push("-c:v".into());
    args.push(codec.clone());

    // Bitrate ceiling: quality drives the encode, -maxrate caps runaway size.
    // Never spend more bits than the source did.
    let cap = bitrate_cap_mbps(cfg.preset, info.bitrate);
    let cap_arg = format_bitrate_mbps(cap);
    let buf_arg = format_bitrate_mbps(cap * 2.0);

    let crf = cfg.preset.crf();
    match family_of(&codec) {
        CodecFamily::VideoToolbox => {
            args.extend(strings(&[
                "-q:v",
                &cfg.preset.videotoolbox_quality().to_string(),
            ]));
            args.extend(strings(&["-maxrate", &cap_arg, "-bufsize", &buf_arg]));
            args.extend(strings(&["-allow_sw", "1"]));
            args.extend(strings(&["-prio_speed", "1"]));
            args.extend(strings(&["-realtime", "0"]));
        }
        CodecFamily::X264 => {
            args.extend(strings(&["-crf", &crf.to_string()]));
            args.extend(strings(&["-preset", cfg.preset.x264_preset()]));
            args.extend(strings(&["-maxrate", &cap_arg, "-bufsize", &buf_arg]));
        }
        CodecFamily::Nvenc => {
            args.extend(strings(&["-rc", "vbr", "-cq", &crf.to_string()]));
            args.extend(strings(&["-maxrate", &cap_arg, "-bufsize", &buf_arg]));
        }
        CodecFamily::Qsv => {
            args.extend(strings(&["-global_quality", &crf.to_string()]));
            args.extend(strings(&["-maxrate", &cap_arg, "-bufsize", &buf_arg]));
        }
        CodecFamily::Amf => {
            args.extend(strings(&[
                "-rc",
                "cqp",
                "-qp_i",
                &crf.to_string(),
                "-qp_p",
                &crf.to_string(),
            ]));
            args.extend(strings(&["-maxrate", &cap_arg, "-bufsize", &buf_arg]));
        }
        CodecFamily::Other => {
            args.extend(strings(&["-crf", &crf.to_string()]));
            args.extend(strings(&["-maxrate", &cap_arg, "-bufsize", &buf_arg]));
        }
    }

    let mut filters: Vec<String> = Vec::new();
    if info.is_hdr {
        // PQ/HLG → SDR: linearize, compress highlights, then retag BT.709.
        filters.push(
            "format=gbrpf32le,tonemap=hable,setparams=color_trc=bt709:color_primaries=bt709:colorspace=bt709:range=tv,format=yuv420p"
                .into(),
        );
    }

    let (cw, ch) = crop_dimensions(info, cfg.crop, cfg.custom_crop_w, cfg.custom_crop_h);
    if let Some(crop) = crop_filter_string(info.width, info.height, cw, ch) {
        filters.push(crop);
    }
    if let Some(scale) = scaled_filter(cfg.resolution, cw, ch) {
        filters.push(scale);
    }
    if !filters.is_empty() {
        args.push("-vf".into());
        args.push(filters.join(","));
    }
    args.push("-pix_fmt".into());
    args.push("yuv420p".into());

    // Audio: AAC passes through bit-identically, anything else is re-encoded once.
    if info.probed {
        if let Some(codec) = info.audio_codec.as_deref() {
            if codec == "aac" {
                args.push("-c:a".into());
                args.push("copy".into());
            } else {
                push_audio_args(&mut args);
            }
        }
        // Probed with no audio stream → no audio arguments at all.
    } else {
        push_audio_args(&mut args);
    }

    // Accurate (output-side) trim: frame-exact, unlike input seeking.
    if let Some((start, end)) = cfg.trim {
        args.push("-ss".into());
        args.push(seconds_arg(start));
        args.push("-to".into());
        args.push(seconds_arg(end));
    }

    args.push("-threads".into());
    args.push("0".into());
    if cfg.format.use_faststart() {
        args.push("-movflags".into());
        args.push("+faststart".into());
    }
    args.push("-y".into());
    args.push(output.to_string_lossy().into());
    args
}

fn push_audio_args(args: &mut Vec<String>) {
    args.extend(
        ["-c:a", "aac", "-b:a", "128k", "-ac", "2"]
            .iter()
            .map(|s| s.to_string()),
    );
}

fn strings(items: &[&str]) -> Vec<String> {
    items.iter().map(|s| s.to_string()).collect()
}

fn seconds_arg(value: f64) -> String {
    format!("{value:.3}")
}

/// Downscale filter that NEVER upscales. Landscape limits height, portrait
/// limits width, so "1080p" means 1920×1080 landscape and 1080×1920 portrait.
pub fn scaled_filter(resolution: Resolution, width: u32, height: u32) -> Option<String> {
    let target = resolution.target_height()?;
    if width == 0 || height == 0 {
        return Some(format!("scale=-2:min({target}\\,ih)"));
    }
    let dims = scaled_dimensions(resolution, width, height)?;
    if dims.1 == target {
        Some(format!("scale=-2:{}", dims.1))
    } else {
        Some(format!("scale={}:-2", dims.0))
    }
}

/// Output dimensions after the resolution policy (`None` = keep input).
pub fn scaled_dimensions(resolution: Resolution, width: u32, height: u32) -> Option<(u32, u32)> {
    let target = resolution.target_height()?;
    if width == 0 || height == 0 {
        return None;
    }
    if width >= height {
        if height <= target {
            return None;
        }
        let w = (width as u64 * target as u64 / height as u64) as u32;
        Some((w - w % 2, target))
    } else {
        if width <= target {
            return None;
        }
        let h = (height as u64 * target as u64 / width as u64) as u32;
        Some((target, h - h % 2))
    }
}

/// Centered crop dimensions for a template (even, clamped to source).
/// Returns the source dimensions when no cropping applies.
pub fn crop_dimensions(
    info: &ProbeInfo,
    template: CropTemplate,
    custom_w: u32,
    custom_h: u32,
) -> (u32, u32) {
    let (sw, sh) = (info.width, info.height);
    if sw == 0 || sh == 0 {
        return (sw, sh);
    }
    let (mut tw, mut th) = if template == CropTemplate::Custom {
        let tw = custom_w.min(sw);
        let th = custom_h.min(sh);
        if tw == 0 || th == 0 {
            return (sw, sh);
        }
        (tw, th)
    } else if let Some(aspect) = template.aspect() {
        if sw as f64 / sh as f64 > aspect {
            ((sh as f64 * aspect) as u32, sh)
        } else {
            (sw, (sw as f64 / aspect) as u32)
        }
    } else {
        return (sw, sh);
    };
    tw -= tw % 2;
    th -= th % 2;
    if tw == 0 || th == 0 {
        return (sw, sh);
    }
    (tw, th)
}

/// Centered crop filter, or `None` when the crop equals the source.
pub fn crop_filter_string(sw: u32, sh: u32, cw: u32, ch: u32) -> Option<String> {
    if sw == 0 || sh == 0 || cw == 0 || ch == 0 || (cw == sw && ch == sh) {
        return None;
    }
    Some(format!(
        "crop={cw}:{ch}:{}:{}",
        (sw - cw) / 2,
        (sh - ch) / 2
    ))
}

/// Final output dimensions after crop then scale (for estimates).
pub fn final_dimensions(crop_w: u32, crop_h: u32, resolution: Resolution) -> (u32, u32) {
    scaled_dimensions(resolution, crop_w, crop_h).unwrap_or((crop_w, crop_h))
}

/// Validated trim range in seconds, or `None` for the full length.
pub fn trim_range(start_text: &str, end_text: &str, duration: f64) -> Option<(f64, f64)> {
    if duration <= 0.0 {
        return None;
    }
    let start: f64 = start_text.trim().parse().unwrap_or(0.0);
    let end_text = end_text.trim();
    let end: f64 = if end_text.is_empty() {
        duration
    } else {
        end_text.parse().unwrap_or(duration)
    };
    let start = start.clamp(0.0, duration);
    let end = end.clamp(0.0, duration);
    if end - start <= 0.1 {
        return None;
    }
    if start <= 0.05 && end >= duration - 0.05 {
        return None; // effectively full length
    }
    Some((start, end))
}

pub fn effective_duration(info: &ProbeInfo, start_text: &str, end_text: &str) -> f64 {
    match trim_range(start_text, end_text, info.duration) {
        Some((start, end)) => end - start,
        None => info.duration,
    }
}

/// Heuristic output estimate: assumed bitrate × duration. Display-only.
pub fn estimated_bytes(preset: Preset, duration: f64) -> u64 {
    if duration <= 0.0 {
        return 0;
    }
    (preset.assumed_bitrate_mbps() * 1_000_000.0 / 8.0 * duration) as u64
}

/// Bitrate ceiling (Mbps) for `-maxrate`. Capped at the source bitrate so an
/// already-compressed input cannot balloon.
pub fn bitrate_cap_mbps(preset: Preset, source_bitrate_bps: f64) -> f64 {
    let cap = preset.bitrate_cap_mbps();
    if source_bitrate_bps <= 0.0 {
        return cap;
    }
    cap.min(source_bitrate_bps / 1_000_000.0)
}

/// "8M", "2.5M" — ffmpeg bitrate literals.
pub fn format_bitrate_mbps(mbps: f64) -> String {
    let text = format!("{mbps:.1}");
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text}M")
}

/// Same file? Uses canonical paths when both exist, else a case-insensitive
/// comparison on the platforms whose filesystems are case-insensitive.
pub fn is_same_file(a: &Path, b: &Path) -> bool {
    if let (Ok(ca), Ok(cb)) = (a.canonicalize(), b.canonicalize()) {
        return ca == cb;
    }
    let sa = a.to_string_lossy();
    let sb = b.to_string_lossy();
    if cfg!(any(target_os = "macos", target_os = "windows")) {
        sa.eq_ignore_ascii_case(&sb)
    } else {
        sa == sb
    }
}

pub fn file_size(path: &Path) -> u64 {
    std::fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

/// Starts a compression on its own thread. Events arrive on `tx`; `CancelToken`
/// can stop the run at any stage.
pub fn spawn_compression(
    input: PathBuf,
    output: PathBuf,
    cfg: EncodeConfig,
    hw: HardwareSupport,
    cancel: Arc<CancelToken>,
    tx: Sender<WorkerEvent>,
) {
    std::thread::spawn(move || {
        let started = Instant::now();
        let elapsed = |start: Instant| start.elapsed().as_secs_f64();

        let Some(ffmpeg) = find_tool("ffmpeg") else {
            let _ = tx.send(WorkerEvent::Failed {
                message:
                    "ffmpeg not found. Install it (macOS: brew install ffmpeg · \
                          Debian/Ubuntu: sudo apt install ffmpeg · Windows: winget install ffmpeg)."
                        .into(),
                elapsed: elapsed(started),
            });
            return;
        };

        let _ = tx.send(WorkerEvent::Status("Probing file…".into()));
        let info = probe_input(&input);
        let _ = tx.send(WorkerEvent::Probed(info.clone()));

        if cancel.is_cancelled() {
            let _ = tx.send(WorkerEvent::Cancelled {
                elapsed: elapsed(started),
            });
            return;
        }

        let args = build_arguments(&input, &output, &cfg, &info, &hw);
        let mut command = Command::new(&ffmpeg);
        command
            .args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = match command.spawn() {
            Ok(child) => child,
            Err(err) => {
                let _ = tx.send(WorkerEvent::Failed {
                    message: format!("Could not start ffmpeg: {err}"),
                    elapsed: elapsed(started),
                });
                return;
            }
        };
        let pid = child.id();
        if !cancel.register(pid) {
            terminate_process(pid);
            let _ = child.wait();
            remove_partial(&output, &input);
            let _ = tx.send(WorkerEvent::Cancelled {
                elapsed: elapsed(started),
            });
            return;
        }

        let _ = tx.send(WorkerEvent::Status("Encoding…".into()));

        // Drain stderr on its own thread: waiting first would deadlock once
        // ffmpeg fills the 64 KB pipe buffer and blocks on write.
        let stderr_handle = child.stderr.take().map(|stderr| {
            std::thread::spawn(move || {
                let mut text = String::new();
                let mut reader = stderr;
                let _ = reader.read_to_string(&mut text);
                text
            })
        });

        let total_duration = cfg
            .trim
            .map(|(start, end)| end - start)
            .unwrap_or(info.duration);

        let mut render_fps = 0u32;
        if let Some(stdout) = child.stdout.take() {
            let mut reader = BufReader::new(stdout);
            let mut line = String::new();
            let mut last_update = Instant::now() - Duration::from_secs(1);
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {}
                }
                let text = line.trim_end();
                if let Some(value) = text
                    .strip_prefix("out_time_us=")
                    .or_else(|| text.strip_prefix("out_time_ms="))
                {
                    let Ok(micros) = value.trim().parse::<f64>() else {
                        continue;
                    };
                    if micros <= 0.0 || total_duration <= 0.0 {
                        continue;
                    }
                    let fraction = (micros / 1_000_000.0 / total_duration).clamp(0.0, 0.999);
                    if last_update.elapsed() < Duration::from_millis(120) && fraction < 0.999 {
                        continue;
                    }
                    last_update = Instant::now();
                    let secs = started.elapsed().as_secs_f64();
                    let (eta, speed) = if fraction > 0.02 && secs > 1.0 {
                        (
                            Some(secs * (1.0 - fraction) / fraction),
                            Some(fraction * total_duration / secs),
                        )
                    } else {
                        (None, None)
                    };
                    let _ = tx.send(WorkerEvent::Progress {
                        fraction,
                        eta_secs: eta,
                        speed_x: speed,
                        fps: None,
                    });
                } else if let Some(value) = text.strip_prefix("frame=") {
                    if let Ok(frame) = value.trim().parse::<u64>() {
                        if frame > 0 {
                            let secs = started.elapsed().as_secs_f64();
                            if secs > 0.5 {
                                render_fps = (frame as f64 / secs) as u32;
                            }
                        }
                    }
                } else if text == "progress=end" {
                    let _ = tx.send(WorkerEvent::Progress {
                        fraction: 1.0,
                        eta_secs: None,
                        speed_x: None,
                        fps: Some(render_fps),
                    });
                }
            }
        }

        let status = child.wait();
        let stderr_text = stderr_handle
            .and_then(|handle| handle.join().ok())
            .unwrap_or_default();
        cancel.clear();

        if cancel.is_cancelled() {
            remove_partial(&output, &input);
            let _ = tx.send(WorkerEvent::Cancelled {
                elapsed: elapsed(started),
            });
            return;
        }

        match status {
            Ok(status) if status.success() => {
                let _ = tx.send(WorkerEvent::Finished {
                    size: file_size(&output),
                    output: output.clone(),
                    elapsed: elapsed(started),
                });
            }
            Ok(status) => {
                remove_partial(&output, &input);
                let message = if stderr_text.trim().is_empty() {
                    format!("Compression failed (exit {}).", status.code().unwrap_or(-1))
                } else {
                    // Trim to the last 2000 chars — full ffmpeg logs are huge.
                    tail(&stderr_text, 2000)
                };
                let _ = tx.send(WorkerEvent::Failed {
                    message,
                    elapsed: elapsed(started),
                });
            }
            Err(err) => {
                remove_partial(&output, &input);
                let _ = tx.send(WorkerEvent::Failed {
                    message: format!("ffmpeg did not finish: {err}"),
                    elapsed: elapsed(started),
                });
            }
        }
    });
}

/// Failed or cancelled runs must never leave a truncated file behind.
fn remove_partial(output: &Path, input: &Path) {
    if !is_same_file(output, input) {
        let _ = std::fs::remove_file(output);
    }
}

fn tail(text: &str, max_chars: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text.to_string()
    } else {
        chars[chars.len() - max_chars..].iter().collect()
    }
}

/// Reveals the finished file in the platform file manager.
pub fn reveal(path: &Path) {
    #[cfg(target_os = "macos")]
    {
        let _ = Command::new("open").arg("-R").arg(path).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = Command::new("explorer")
            .arg(format!("/select,{}", path.display()))
            .spawn();
    }
    #[cfg(target_os = "linux")]
    {
        if let Some(dir) = path.parent() {
            let _ = Command::new("xdg-open").arg(dir).spawn();
        }
    }
}

/// Opens a file in the platform's default player (thumbnail "Play" button).
pub fn open_file(path: &Path) {
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(path).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("cmd")
        .args(["/C", "start", "", &path.to_string_lossy()])
        .spawn();
    #[cfg(target_os = "linux")]
    let _ = Command::new("xdg-open").arg(path).spawn();
}

/// Opens the folder containing the given file.
pub fn open_folder(path: &Path) {
    let target = path.parent().unwrap_or(path);
    #[cfg(target_os = "macos")]
    let _ = Command::new("open").arg(target).spawn();
    #[cfg(target_os = "windows")]
    let _ = Command::new("explorer").arg(target).spawn();
    #[cfg(target_os = "linux")]
    let _ = Command::new("xdg-open").arg(target).spawn();
}
