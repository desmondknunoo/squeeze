#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Squeeze — fast, local video compression with ffmpeg.
//!
//! Cross-platform port of the SwiftUI app: same presets, same ffmpeg argument
//! list, same cancel guarantees. Nothing leaves the machine.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Align, Color32, Layout, RichText, Stroke};

use squeeze::engine::{self, CancelToken, EncodeConfig, HardwareSupport, ProbeInfo, WorkerEvent};
use squeeze::format;
use squeeze::presets::{CropTemplate, Encoder, OutputFormat, Preset, Resolution};
use squeeze::settings::{Accent, Appearance, Settings};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Ready,
    Running,
    Done,
    Failed,
}

struct SqueezeApp {
    settings: Settings,
    phase: Phase,

    input: Option<PathBuf>,
    input_size: u64,
    probe: ProbeInfo,
    output_stem: String,

    preset: Preset,
    encoder: Encoder,
    resolution: Resolution,
    crop: CropTemplate,
    custom_crop_w: String,
    custom_crop_h: String,
    trim_start: String,
    trim_end: String,
    format: OutputFormat,
    audio_only: bool,

    progress: f64,
    status: String,
    eta_text: String,
    speed_text: String,
    encode_fps: u32,
    elapsed_text: String,
    error: Option<String>,

    output: Option<PathBuf>,
    output_size: u64,
    started: Option<Instant>,

    cancel: Option<Arc<CancelToken>>,
    receiver: Option<Receiver<WorkerEvent>>,
    pending_replace: bool,

    hw: HardwareSupport,
    ffmpeg_missing: bool,
    show_settings: bool,
    dirty: bool,
}

impl SqueezeApp {
    fn new(settings: Settings) -> Self {
        let ffmpeg = engine::find_tool("ffmpeg");
        let ffmpeg_missing = settings.check_ffmpeg_on_launch && ffmpeg.is_none();
        let hw = ffmpeg
            .as_deref()
            .map(engine::detect_hardware)
            .unwrap_or_default();

        let preset = parse_preset(&settings.last_preset);
        let encoder = parse_encoder(&settings.last_encoder);
        let resolution = parse_resolution(&settings.last_resolution);

        Self {
            settings,
            phase: Phase::Idle,
            input: None,
            input_size: 0,
            probe: ProbeInfo::default(),
            output_stem: String::new(),
            preset,
            encoder,
            resolution,
            crop: CropTemplate::Original,
            custom_crop_w: String::new(),
            custom_crop_h: String::new(),
            trim_start: String::new(),
            trim_end: String::new(),
            format: OutputFormat::Mp4,
            audio_only: false,
            progress: 0.0,
            status: String::new(),
            eta_text: String::new(),
            speed_text: String::new(),
            encode_fps: 0,
            elapsed_text: String::new(),
            error: None,
            output: None,
            output_size: 0,
            started: None,
            cancel: None,
            receiver: None,
            pending_replace: false,
            hw,
            ffmpeg_missing,
            show_settings: false,
            dirty: false,
        }
    }

    // ---------------------------------------------------------------- files

    fn pick_file(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter(
                "Video",
                &[
                    "mp4", "mov", "m4v", "avi", "mkv", "webm", "m2ts", "mts", "mpg", "mpeg", "wmv",
                    "flv", "ts", "3gp",
                ],
            )
            .pick_file()
        {
            self.select_file(path);
        }
    }

    fn select_file(&mut self, path: PathBuf) {
        self.cancel_run();
        self.phase = Phase::Ready;
        self.input_size = engine::file_size(&path);
        self.probe = engine::probe_input(&path);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "video".into());
        self.output_stem = format!("{stem}_compressed");
        self.input = Some(path);
        self.phase = Phase::Ready;
        self.reset_run_state();
        self.crop = CropTemplate::Original;
        self.custom_crop_w.clear();
        self.custom_crop_h.clear();
        self.trim_start.clear();
        self.trim_end.clear();
        self.format = OutputFormat::Mp4;
        self.audio_only = false;
    }

    fn reset_run_state(&mut self) {
        self.progress = 0.0;
        self.status.clear();
        self.eta_text.clear();
        self.speed_text.clear();
        self.encode_fps = 0;
        self.elapsed_text.clear();
        self.error = None;
        self.output = None;
        self.output_size = 0;
        self.started = None;
        self.receiver = None;
        self.cancel = None;
        self.pending_replace = false;
    }

    fn clear_file(&mut self) {
        self.cancel_run();
        self.input = None;
        self.input_size = 0;
        self.probe = ProbeInfo::default();
        self.output_stem.clear();
        self.phase = Phase::Idle;
        self.reset_run_state();
    }

    fn output_path(&self) -> Option<PathBuf> {
        let input = self.input.as_ref()?;
        let ext = if self.audio_only {
            "m4a"
        } else {
            self.format.ext()
        };
        let mut stem = self.output_stem.trim().to_string();
        if stem.is_empty() {
            stem = "compressed".into();
        }
        stem = stem.replace(['/', '\\'], "-");
        // Avoid "clip.mp4.mp4" when the user keeps the extension in the field.
        let suffix = format!(".{ext}");
        let stem = stem.strip_suffix(&suffix).unwrap_or(&stem).to_string();
        Some(input.with_file_name(format!("{stem}.{ext}")))
    }

    fn same_as_input(&self) -> bool {
        match (self.input.as_deref(), self.output_path()) {
            (Some(input), Some(output)) => engine::is_same_file(&output, input),
            _ => false,
        }
    }

    // ------------------------------------------------------------ estimates

    fn estimate_for(&self, preset: Preset) -> u64 {
        let duration = engine::effective_duration(&self.probe, &self.trim_start, &self.trim_end);
        if duration <= 0.0 {
            return 0;
        }
        if self.audio_only {
            if self.probe.audio_codec.as_deref() == Some("aac")
                && self.input_size > 0
                && self.probe.duration > 0.0
            {
                return (self.input_size as f64 * (duration / self.probe.duration) * 0.08) as u64;
            }
            return (16_000.0 * duration) as u64;
        }

        let mut pixels = 1.0;
        if self.probe.width > 0 && self.probe.height > 0 {
            let (cw, ch) = engine::crop_dimensions(
                &self.probe,
                self.crop,
                parse_u32(&self.custom_crop_w),
                parse_u32(&self.custom_crop_h),
            );
            let (fw, fh) = engine::final_dimensions(cw, ch, self.resolution);
            if fw > 0 && fh > 0 {
                pixels = (fw as f64 * fh as f64
                    / (self.probe.width as f64 * self.probe.height as f64))
                    .clamp(0.15, 1.0);
            }
        }
        (engine::estimated_bytes(preset, duration) as f64 * pixels) as u64
    }

    // ------------------------------------------------------------ compress

    fn start_compression(&mut self) {
        let (Some(input), Some(output)) = (self.input.clone(), self.output_path()) else {
            return;
        };
        if engine::is_same_file(&output, &input) {
            self.phase = Phase::Failed;
            self.error = Some(format!(
                "{} is the original video. Choose a different filename.",
                output
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default()
            ));
            return;
        }
        if self.settings.ask_before_replace && output.exists() {
            self.pending_replace = true;
            return;
        }
        self.run(input, output);
    }

    fn run(&mut self, input: PathBuf, output: PathBuf) {
        let config = EncodeConfig {
            preset: self.preset,
            encoder: self.encoder,
            resolution: self.resolution,
            crop: self.crop,
            custom_crop_w: parse_u32(&self.custom_crop_w),
            custom_crop_h: parse_u32(&self.custom_crop_h),
            trim: engine::trim_range(&self.trim_start, &self.trim_end, self.probe.duration),
            format: self.format,
            audio_only: self.audio_only,
        };

        let (tx, rx) = mpsc::channel();
        let cancel = CancelToken::new();
        engine::spawn_compression(
            input,
            output.clone(),
            config,
            self.hw.clone(),
            cancel.clone(),
            tx,
        );

        self.receiver = Some(rx);
        self.cancel = Some(cancel);
        self.phase = Phase::Running;
        self.started = Some(Instant::now());
        self.progress = 0.0;
        self.status = "Starting…".into();
        self.eta_text.clear();
        self.speed_text.clear();
        self.encode_fps = 0;
        self.elapsed_text.clear();
        self.error = None;
        self.output = Some(output);
        self.output_size = 0;
        self.pending_replace = false;
    }

    fn cancel_run(&mut self) {
        if let Some(cancel) = &self.cancel {
            cancel.cancel();
        }
    }

    fn poll_worker(&mut self) {
        let Some(receiver) = &self.receiver else {
            return;
        };
        let mut events = Vec::new();
        while let Ok(event) = receiver.try_recv() {
            events.push(event);
        }
        for event in events {
            self.handle_event(event);
        }
    }

    fn handle_event(&mut self, event: WorkerEvent) {
        match event {
            WorkerEvent::Probed(info) => {
                // Keep the fresh probe for dimensions/stats during the run.
                self.probe = info;
            }
            WorkerEvent::Status(text) => self.status = text,
            WorkerEvent::Progress {
                fraction,
                eta_secs,
                speed_x,
                fps,
            } => {
                if self.phase == Phase::Running {
                    self.progress = self.progress.max(fraction);
                    if let Some(eta) = eta_secs {
                        self.eta_text = format::eta(eta);
                    }
                    if let Some(speed) = speed_x {
                        self.speed_text = format!("{speed:.1}× realtime");
                    }
                    if let Some(fps) = fps {
                        self.encode_fps = fps;
                    }
                }
            }
            WorkerEvent::Finished {
                output,
                size,
                elapsed,
            } => {
                self.phase = Phase::Done;
                self.progress = 1.0;
                self.output = Some(output);
                self.output_size = size;
                self.elapsed_text = format::elapsed(elapsed);
                self.status.clear();
                self.eta_text.clear();
                self.speed_text.clear();
                self.receiver = None;
                self.cancel = None;
            }
            WorkerEvent::Failed { message, elapsed } => {
                self.phase = Phase::Failed;
                self.error = Some(message);
                self.elapsed_text = format::elapsed(elapsed);
                self.receiver = None;
                self.cancel = None;
            }
            WorkerEvent::Cancelled { elapsed } => {
                self.phase = Phase::Failed;
                self.error = Some("Compression cancelled.".into());
                self.elapsed_text = format::elapsed(elapsed);
                self.receiver = None;
                self.cancel = None;
            }
        }
    }

    fn reveal_output(&self) {
        if let Some(output) = &self.output {
            engine::reveal(output);
        }
    }

    // --------------------------------------------------------------- theme

    fn accent(&self) -> Color32 {
        let (r, g, b) = self.settings.accent.rgb();
        Color32::from_rgb(r, g, b)
    }

    fn apply_theme(&self, ctx: &egui::Context) {
        let preference = match self.settings.appearance {
            Appearance::System => egui::ThemePreference::System,
            Appearance::Light => egui::ThemePreference::Light,
            Appearance::Dark => egui::ThemePreference::Dark,
        };
        ctx.set_theme(preference);

        let accent = self.accent();
        ctx.all_styles_mut(|style| {
            style.visuals.selection.bg_fill = accent.gamma_multiply(0.45);
            style.visuals.selection.stroke = Stroke::new(1.0, accent);
            style.visuals.hyperlink_color = accent;
            style.visuals.widgets.active.bg_fill = accent;
            style.visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, accent);
        });
    }

    fn persist(&mut self) {
        if !self.dirty {
            return;
        }
        self.settings.last_preset = self.preset.title().to_string();
        self.settings.last_encoder = self.encoder.title().to_string();
        self.settings.last_resolution = self.resolution.title().to_string();
        self.settings.save();
        self.dirty = false;
    }

    // ------------------------------------------------------------------ UI

    fn header(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label(RichText::new("Squeeze").size(19.0).strong());
            ui.label(
                RichText::new("Local video compression")
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button("⚙ Settings").clicked() {
                    self.show_settings = true;
                }
                if ui.button("＋ Choose file").clicked() {
                    self.pick_file();
                }
            });
        });
    }

    fn drop_zone(&mut self, ui: &mut egui::Ui, hovering: bool) {
        let accent = self.accent();
        ui.add_space(40.0);
        egui::Frame::group(ui.style())
            .fill(ui.visuals().faint_bg_color)
            .stroke(Stroke::new(if hovering { 2.5 } else { 1.5 }, accent))
            .inner_margin(36.0)
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add_space(30.0);
                    ui.label(RichText::new("⬇").size(44.0).color(accent));
                    ui.add_space(8.0);
                    ui.label(RichText::new("Drag & drop a video here").size(20.0));
                    ui.label(
                        RichText::new("or")
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    );
                    ui.add_space(6.0);
                    let button =
                        egui::Button::new(RichText::new("Choose File").size(15.0).strong())
                            .fill(accent)
                            .min_size(egui::vec2(160.0, 38.0));
                    if ui.add(button).clicked() {
                        self.pick_file();
                    }
                    ui.add_space(10.0);
                    ui.label(
                        RichText::new("MP4, MOV, AVI, MKV, WebM and anything else ffmpeg can read")
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    );
                    ui.add_space(30.0);
                });
            });

        if self.ffmpeg_missing {
            ui.add_space(16.0);
            self.ffmpeg_banner(ui);
        }
    }

    fn ffmpeg_banner(&mut self, ui: &mut egui::Ui) {
        egui::Frame::group(ui.style())
            .fill(Color32::from_rgb(0x8B, 0x2E, 0x2E).gamma_multiply(0.25))
            .stroke(Stroke::new(1.0, Color32::from_rgb(0xC6, 0x28, 0x28)))
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("ffmpeg not found.").strong());
                    ui.label(
                        "Install it with `brew install ffmpeg` (macOS), `sudo apt install ffmpeg` \
                         (Debian/Ubuntu) or `winget install ffmpeg` (Windows).",
                    );
                    if ui.button("Recheck").clicked() {
                        let ffmpeg = engine::find_tool("ffmpeg");
                        self.ffmpeg_missing = ffmpeg.is_none();
                        if let Some(path) = ffmpeg {
                            self.hw = engine::detect_hardware(&path);
                        }
                    }
                });
            });
    }

    fn file_card(&mut self, ui: &mut egui::Ui) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let accent = self.accent();
        let name = input
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();

        egui::Frame::group(ui.style())
            .inner_margin(14.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("🎞").size(26.0).color(accent));
                    ui.vertical(|ui| {
                        ui.label(RichText::new(name).strong().size(15.0));
                        let mut facts: Vec<String> = vec![format::file_size(self.input_size)];
                        if self.probe.duration > 0.0 {
                            facts.push(format::duration(self.probe.duration));
                        }
                        if self.probe.width > 0 && self.probe.height > 0 {
                            facts.push(format!("{}×{}", self.probe.width, self.probe.height));
                        }
                        if let Some(codec) = &self.probe.video_codec {
                            facts.push(codec.to_uppercase());
                        }
                        if self.probe.fps > 0.0 {
                            facts.push(format!("{:.0} fps", self.probe.fps));
                        }
                        if self.probe.is_hdr {
                            facts.push("HDR".into());
                        }
                        ui.label(
                            RichText::new(facts.join("  ·  "))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui.button("Change…").clicked() {
                            self.pick_file();
                        }
                        if ui
                            .small_button("✕")
                            .on_hover_text("Close this file")
                            .clicked()
                        {
                            self.clear_file();
                        }
                    });
                });
            });
    }

    fn preset_grid(&mut self, ui: &mut egui::Ui) {
        let accent = self.accent();
        let show_estimates = self.settings.show_estimates && self.probe.duration > 0.0;
        let mut chosen = None;
        ui.columns(2, |columns| {
            for (index, preset) in Preset::ALL.iter().enumerate() {
                let column = &mut columns[index % 2];
                let estimate = if show_estimates {
                    let bytes = self.estimate_for(*preset);
                    if bytes > 0 {
                        Some(format::estimate(bytes))
                    } else {
                        None
                    }
                } else {
                    None
                };
                if preset_card(column, *preset, self.preset == *preset, estimate, accent) {
                    chosen = Some(*preset);
                }
                column.add_space(8.0);
            }
        });
        if let Some(preset) = chosen {
            self.preset = preset;
            self.dirty = true;
        }
    }

    fn output_row(&mut self, ui: &mut egui::Ui) {
        let ext = if self.audio_only {
            "m4a"
        } else {
            self.format.ext()
        };
        egui::Frame::group(ui.style())
            .inner_margin(14.0)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Save as").strong());
                    ui.add(
                        egui::TextEdit::singleline(&mut self.output_stem)
                            .desired_width(260.0)
                            .hint_text("filename"),
                    );
                    ui.label(RichText::new(format!(".{ext}")).monospace());
                });
                let location = self
                    .input
                    .as_ref()
                    .and_then(|input| input.parent().map(|p| p.to_string_lossy().to_string()))
                    .unwrap_or_default();
                ui.label(
                    RichText::new(format!("Beside the original in {location}"))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
                if self.same_as_input() {
                    ui.label(
                        RichText::new(
                            "This is the original file. Pick a different name to avoid destroying it.",
                        )
                        .small()
                        .color(Color32::from_rgb(0xD3, 0x2F, 0x2F)),
                    );
                }
                if let Some(output) = self.output_path() {
                    if output.exists() && self.settings.ask_before_replace {
                        ui.label(
                            RichText::new("A file with this name exists — you'll be asked before replacing it.")
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                }
            });
    }

    fn advanced(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new(RichText::new("Advanced").strong())
            .default_open(!self.settings.simple_mode)
            .show(ui, |ui| {
                ui.add_space(4.0);
                ui.label(RichText::new("Encoder").strong());
                for encoder in Encoder::ALL {
                    ui.radio_value(
                        &mut self.encoder,
                        encoder,
                        format!("{} — {}", encoder.title(), encoder.subtitle()),
                    );
                }
                if self.encoder.is_hardware() && self.hw.codec_for(self.encoder).is_none() {
                    ui.label(
                        RichText::new(
                            "No matching hardware encoder in this ffmpeg build — this will fall back to Software x264.",
                        )
                        .small()
                        .color(Color32::from_rgb(0xB2, 0x6A, 0x00)),
                    );
                }
                if self.encoder.is_hardware() {
                    if let Some(codec) = self.hw.codec_for(self.encoder) {
                        ui.label(
                            RichText::new(format!("Using {codec}"))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                }

                ui.add_space(10.0);
                ui.label(RichText::new("Resolution").strong());
                ui.horizontal_wrapped(|ui| {
                    for resolution in Resolution::ALL {
                        ui.radio_value(&mut self.resolution, resolution, resolution.title());
                    }
                });

                ui.add_space(10.0);
                ui.label(RichText::new("Crop").strong());
                egui::ComboBox::from_id_salt("crop")
                    .selected_text(self.crop.title())
                    .show_ui(ui, |ui| {
                        for crop in CropTemplate::ALL {
                            ui.selectable_value(&mut self.crop, crop, crop.title());
                        }
                    });
                if self.crop == CropTemplate::Custom {
                    ui.horizontal(|ui| {
                        ui.label("Width");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_crop_w)
                                .desired_width(70.0)
                                .hint_text("1080"),
                        );
                        ui.label("Height");
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_crop_h)
                                .desired_width(70.0)
                                .hint_text("1920"),
                        );
                        ui.label(
                            RichText::new("centered")
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    });
                }

                ui.add_space(10.0);
                ui.label(RichText::new("Trim").strong());
                ui.horizontal(|ui| {
                    ui.label("From");
                    ui.add(
                        egui::TextEdit::singleline(&mut self.trim_start)
                            .desired_width(70.0)
                            .hint_text("0"),
                    );
                    ui.label("to");
                    let end_hint = if self.probe.duration > 0.0 {
                        format::duration(self.probe.duration)
                    } else {
                        "end".to_string()
                    };
                    ui.add(
                        egui::TextEdit::singleline(&mut self.trim_end)
                            .desired_width(70.0)
                            .hint_text(end_hint),
                    );
                    ui.label(
                        RichText::new("seconds")
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    );
                });

                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Format").strong());
                    egui::ComboBox::from_id_salt("format")
                        .selected_text(self.format.title())
                        .show_ui(ui, |ui| {
                            for format in OutputFormat::ALL {
                                ui.selectable_value(&mut self.format, format, format.title());
                            }
                        });
                    ui.checkbox(&mut self.audio_only, "Audio only (.m4a)");
                });
            });
    }

    fn controls(&mut self, ui: &mut egui::Ui) {
        ui.label(RichText::new("Compression level").strong().size(15.0));
        ui.add_space(6.0);
        self.preset_grid(ui);
        ui.add_space(10.0);
        self.advanced(ui);
        ui.add_space(10.0);
        self.output_row(ui);
    }

    fn error_box(&self, ui: &mut egui::Ui) {
        let Some(error) = &self.error else { return };
        ui.add_space(8.0);
        egui::Frame::group(ui.style())
            .fill(Color32::from_rgb(0x8B, 0x2E, 0x2E).gamma_multiply(0.22))
            .stroke(Stroke::new(1.0, Color32::from_rgb(0xC6, 0x28, 0x28)))
            .inner_margin(12.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new(error)
                        .monospace()
                        .small()
                        .color(ui.visuals().strong_text_color()),
                );
            });
    }

    fn action_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            let accent = self.accent();
            let label = if self.phase == Phase::Failed {
                "Try again"
            } else {
                "Compress & Save"
            };
            let button = egui::Button::new(RichText::new(label).size(16.0).strong())
                .fill(accent)
                .min_size(egui::vec2(190.0, 40.0));
            if ui.add(button).clicked() {
                self.start_compression();
            }
            if ui.button("Choose another…").clicked() {
                self.pick_file();
            }
        });
    }

    fn running_view(&mut self, ui: &mut egui::Ui) {
        let accent = self.accent();
        ui.add_space(6.0);
        egui::Frame::group(ui.style())
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.label(RichText::new(&self.status).strong());
                ui.add_space(8.0);
                ui.add(
                    egui::ProgressBar::new(self.progress as f32)
                        .show_percentage()
                        .fill(accent)
                        .desired_height(16.0),
                );
                ui.add_space(8.0);
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!("Elapsed {}", self.elapsed_text))
                            .small()
                            .color(ui.visuals().weak_text_color()),
                    );
                    if !self.eta_text.is_empty() {
                        ui.label("·");
                        ui.label(
                            RichText::new(&self.eta_text)
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                    if !self.speed_text.is_empty() {
                        ui.label("·");
                        ui.label(
                            RichText::new(&self.speed_text)
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                    if self.encode_fps > 0 {
                        ui.label("·");
                        ui.label(
                            RichText::new(format!("{} fps", self.encode_fps))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                    }
                });
                ui.add_space(10.0);
                if ui.button("Cancel").clicked() {
                    self.cancel_run();
                }
            });
    }

    fn done_view(&mut self, ui: &mut egui::Ui) {
        let accent = self.accent();
        let saved = format::savings_percent(self.input_size, self.output_size);
        ui.add_space(6.0);
        egui::Frame::group(ui.style())
            .inner_margin(16.0)
            .show(ui, |ui| {
                ui.label(
                    RichText::new("✓ Compression complete")
                        .size(18.0)
                        .strong()
                        .color(accent),
                );
                ui.add_space(6.0);
                let file_name = self
                    .output
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                ui.label(RichText::new(file_name).strong());
                let mut facts = vec![
                    format::file_size(self.input_size),
                    format::file_size(self.output_size),
                ];
                if saved >= 0.0 {
                    facts.push(format!("{saved:.0}% smaller"));
                }
                if !self.elapsed_text.is_empty() {
                    facts.push(format!("{} elapsed", self.elapsed_text));
                }
                ui.label(
                    RichText::new(facts.join("  ·  "))
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let button = egui::Button::new(RichText::new("Show in file manager").strong())
                        .fill(accent)
                        .min_size(egui::vec2(180.0, 34.0));
                    if ui.add(button).clicked() {
                        self.reveal_output();
                    }
                    if ui.button("Open folder").clicked() {
                        if let Some(output) = &self.output {
                            engine::open_folder(output);
                        }
                    }
                    if ui.button("Compress another video").clicked() {
                        self.clear_file();
                    }
                    if ui.button("Adjust and re-compress").clicked() {
                        self.reset_run_state();
                        self.phase = Phase::Ready;
                    }
                });
            });
    }

    fn body(&mut self, ui: &mut egui::Ui, hovering: bool) {
        if self.input.is_none() {
            self.drop_zone(ui, hovering);
            return;
        }

        self.file_card(ui);
        ui.add_space(10.0);

        match self.phase {
            Phase::Running => self.running_view(ui),
            Phase::Done => self.done_view(ui),
            _ => {
                self.controls(ui);
                self.error_box(ui);
                self.action_bar(ui);
            }
        }

        if self.ffmpeg_missing {
            ui.add_space(14.0);
            self.ffmpeg_banner(ui);
        }
    }

    fn replace_dialog(&mut self, ctx: &egui::Context) {
        if !self.pending_replace {
            return;
        }
        let name = self
            .output_path()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_default();
        let mut decision: Option<bool> = None;
        egui::Window::new("Replace existing file?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ctx, |ui| {
                ui.label(format!("{name} already exists. Replace it?"));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.button("Replace").clicked() {
                        decision = Some(true);
                    }
                    if ui.button("Cancel").clicked() {
                        decision = Some(false);
                    }
                });
            });
        match decision {
            Some(true) => {
                if let (Some(input), Some(output)) = (self.input.clone(), self.output_path()) {
                    self.pending_replace = false;
                    self.run(input, output);
                }
            }
            Some(false) => self.pending_replace = false,
            None => {}
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let mut open = true;
        let mut changed = false;
        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_width(380.0)
            .show(ctx, |ui| {
                ui.label(RichText::new("General").strong());
                changed |= ui
                    .checkbox(
                        &mut self.settings.simple_mode,
                        "Simple mode (hide advanced options)",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.settings.show_estimates,
                        "Show estimated output size",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.settings.ask_before_replace,
                        "Ask before replacing an existing file",
                    )
                    .changed();
                changed |= ui
                    .checkbox(
                        &mut self.settings.check_ffmpeg_on_launch,
                        "Check for ffmpeg on launch",
                    )
                    .changed();

                ui.separator();
                ui.label(RichText::new("Appearance").strong());
                ui.horizontal(|ui| {
                    for appearance in Appearance::ALL {
                        changed |= ui
                            .radio_value(
                                &mut self.settings.appearance,
                                appearance,
                                appearance.title(),
                            )
                            .changed();
                    }
                });
                ui.label(
                    RichText::new("Accent colour")
                        .small()
                        .color(ui.visuals().weak_text_color()),
                );
                ui.horizontal(|ui| {
                    for accent in Accent::ALL {
                        let (r, g, b) = accent.rgb();
                        let color = Color32::from_rgb(r, g, b);
                        ui.horizontal(|ui| {
                            ui.label(RichText::new("●").color(color));
                            changed |= ui
                                .radio_value(&mut self.settings.accent, accent, accent.title())
                                .changed();
                        });
                    }
                });

                ui.separator();
                let ffmpeg = engine::find_tool("ffmpeg");
                match &ffmpeg {
                    Some(path) => {
                        ui.label(
                            RichText::new(format!("ffmpeg: {}", path.display()))
                                .small()
                                .color(ui.visuals().weak_text_color()),
                        );
                        let mut codecs = Vec::new();
                        if let Some(codec) = &self.hw.h264 {
                            codecs.push(codec.clone());
                        }
                        if let Some(codec) = &self.hw.hevc {
                            codecs.push(codec.clone());
                        }
                        ui.label(
                            RichText::new(if codecs.is_empty() {
                                "Hardware encoders: none — using software x264".to_string()
                            } else {
                                format!("Hardware encoders: {}", codecs.join(", "))
                            })
                            .small()
                            .color(ui.visuals().weak_text_color()),
                        );
                    }
                    None => {
                        ui.label(
                            RichText::new("ffmpeg: not found")
                                .small()
                                .color(Color32::from_rgb(0xD3, 0x2F, 0x2F)),
                        );
                    }
                }
            });
        if changed {
            self.settings.save();
            self.ffmpeg_missing =
                self.settings.check_ffmpeg_on_launch && engine::find_tool("ffmpeg").is_none();
        }
        self.show_settings = open;
    }
}

impl eframe::App for SqueezeApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_theme(&ctx);
        self.poll_worker();

        let dropped = ctx.input(|i| {
            i.raw
                .dropped_files
                .first()
                .map(|file| file.path().to_path_buf())
        });
        if let Some(path) = dropped {
            // Dropping a file while encoding cancels the run first.
            self.select_file(path);
        }

        if self.phase == Phase::Running {
            if let Some(started) = self.started {
                self.elapsed_text = format::elapsed(started.elapsed().as_secs_f64());
            }
            ctx.request_repaint_after(Duration::from_millis(100));
        }

        let hovering = ctx.input(|i| !i.raw.hovered_files.is_empty());

        egui::Panel::top("header").show(ui, |ui| self.header(ui));

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| self.body(ui, hovering));
        });

        self.replace_dialog(&ctx);
        self.settings_window(&ctx);
        self.persist();
    }

    fn on_exit(&mut self) {
        self.cancel_run();
        self.settings.save();
    }
}

fn preset_card(
    ui: &mut egui::Ui,
    preset: Preset,
    selected: bool,
    estimate: Option<String>,
    accent: Color32,
) -> bool {
    let fill = if selected {
        accent.gamma_multiply(0.14)
    } else {
        ui.visuals().faint_bg_color
    };
    let stroke = if selected {
        Stroke::new(1.5, accent)
    } else {
        ui.visuals().widgets.noninteractive.bg_stroke
    };
    let response = egui::Frame::group(ui.style())
        .fill(fill)
        .stroke(stroke)
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width() - 4.0);
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if selected { "●" } else { "○" }).color(if selected {
                        accent
                    } else {
                        ui.visuals().weak_text_color()
                    }),
                );
                ui.label(RichText::new(preset.title()).strong());
            });
            ui.label(
                RichText::new(preset.blurb())
                    .small()
                    .color(ui.visuals().weak_text_color()),
            );
            ui.add_space(4.0);
            if let Some(estimate) = estimate {
                ui.label(RichText::new(estimate).small().color(accent));
            }
        })
        .response;
    response.interact(egui::Sense::click()).clicked()
}

fn parse_u32(text: &str) -> u32 {
    text.trim().parse().unwrap_or(0)
}

fn parse_preset(text: &str) -> Preset {
    Preset::ALL
        .iter()
        .copied()
        .find(|preset| preset.title() == text)
        .unwrap_or(Preset::Balanced)
}

fn parse_encoder(text: &str) -> Encoder {
    Encoder::ALL
        .iter()
        .copied()
        .find(|encoder| encoder.title() == text)
        .unwrap_or(Encoder::HardwareH264)
}

fn parse_resolution(text: &str) -> Resolution {
    Resolution::ALL
        .iter()
        .copied()
        .find(|resolution| resolution.title() == text)
        .unwrap_or(Resolution::Original)
}

fn main() -> eframe::Result {
    let settings = Settings::load();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Squeeze")
            .with_inner_size([1020.0, 780.0])
            .with_min_inner_size([760.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Squeeze",
        options,
        Box::new(move |cc| {
            cc.egui_ctx.set_zoom_factor(1.0);
            Ok(Box::new(SqueezeApp::new(settings)))
        }),
    )
}
