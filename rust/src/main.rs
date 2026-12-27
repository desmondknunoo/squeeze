#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Squeeze — fast, local video compression with ffmpeg.
//!
//! Cross-platform port of the SwiftUI app: same presets, same ffmpeg argument
//! list, same cancel guarantees. Nothing leaves the machine.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{self, Receiver};
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui;
use egui::{Color32, RichText, Stroke};

use squeeze::engine::{self, CancelToken, EncodeConfig, HardwareSupport, ProbeInfo, WorkerEvent};
use squeeze::format;
use squeeze::presets::{CropTemplate, Encoder, OutputFormat, Preset, Resolution};
use squeeze::settings::{Accent, Appearance, Settings};
use squeeze::theme::{self, Theme};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    Idle,
    Ready,
    Running,
    Done,
    Failed,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum AdvancedTab {
    Compress,
    Edit,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsPage {
    General,
    Appearance,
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

    // Mockup layout state: Advanced has Compress/Edit tabs; the video
    // thumbnail is decoded off the UI thread when a file is chosen.
    advanced_tab: AdvancedTab,
    settings_page: SettingsPage,
    show_more_options: bool,
    thumbnail: Option<egui::TextureHandle>,
    thumbnail_rx: Option<Receiver<(PathBuf, egui::ColorImage)>>,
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
            advanced_tab: AdvancedTab::Compress,
            settings_page: SettingsPage::General,
            show_more_options: false,
            thumbnail: None,
            thumbnail_rx: None,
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
        self.input_size = engine::file_size(&path);
        self.probe = engine::probe_input(&path);
        let stem = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "video".into());
        self.output_stem = format!("{stem}_compressed");
        self.thumbnail = None;
        self.start_thumbnail_load(&path);
        self.input = Some(path);
        self.reset_run_state();
        self.phase = Phase::Ready;
        self.advanced_tab = AdvancedTab::Compress;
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
        self.thumbnail = None;
        self.thumbnail_rx = None;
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

    /// Decode the first frame of a video off the UI thread so the file card
    /// can show a real thumbnail like the SwiftUI mockup.
    fn start_thumbnail_load(&mut self, path: &Path) {
        let (tx, rx) = mpsc::channel();
        self.thumbnail_rx = Some(rx);
        let path = path.to_path_buf();
        std::thread::spawn(move || {
            if let Some(image) = extract_frame(&path) {
                let _ = tx.send((path, image));
            }
        });
    }

    fn poll_thumbnail(&mut self, ctx: &egui::Context) {
        let mut received = Vec::new();
        if let Some(rx) = &self.thumbnail_rx {
            while let Ok(item) = rx.try_recv() {
                received.push(item);
            }
        }
        for (path, image) in received {
            // A newer file may have been chosen while ffmpeg was working.
            if self.input.as_deref() == Some(path.as_path()) {
                self.thumbnail =
                    Some(ctx.load_texture("video-thumbnail", image, egui::TextureOptions::LINEAR));
                ctx.request_repaint();
            }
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
            let t = &Theme::for_mode(style.visuals.dark_mode, accent);
            style.visuals.panel_fill = t.bg;
            style.visuals.window_fill = t.bg;
            // Text fields: lighter than the card in dark mode, darker in light
            // mode — matching the mockups rather than egui's default grays.
            style.visuals.extreme_bg_color = if t.dark { t.card_2 } else { t.bg };
            style.visuals.faint_bg_color = t.card_2;
            style.visuals.window_stroke = egui::Stroke::new(1.0, t.border);
            style.visuals.selection.bg_fill = t.accent.gamma_multiply(0.35);
            style.visuals.selection.stroke = egui::Stroke::new(1.0, t.accent);
            style.visuals.hyperlink_color = t.accent;
            style.visuals.override_text_color = Some(t.text);

            // Every widget state on the palette, so stock egui buttons,
            // fields, separators and headers read as part of the design
            // instead of the default egui grays.
            let radius = egui::CornerRadius::same(8);
            let widgets = &mut style.visuals.widgets;

            widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, t.border);
            widgets.noninteractive.corner_radius = radius;
            widgets.noninteractive.fg_stroke = egui::Stroke::new(1.0, t.muted);

            widgets.inactive.bg_fill = t.card_2;
            widgets.inactive.weak_bg_fill = t.card_2;
            widgets.inactive.bg_stroke = egui::Stroke::new(1.0, t.border);
            widgets.inactive.corner_radius = radius;
            widgets.inactive.fg_stroke = egui::Stroke::new(1.0, t.text);

            widgets.hovered.bg_fill = t.card_2.blend(if t.dark {
                Color32::WHITE.gamma_multiply(0.10)
            } else {
                Color32::BLACK.gamma_multiply(0.07)
            });
            widgets.hovered.weak_bg_fill = widgets.hovered.bg_fill;
            widgets.hovered.bg_stroke = egui::Stroke::new(1.0, t.accent);
            widgets.hovered.corner_radius = radius;
            widgets.hovered.fg_stroke = egui::Stroke::new(1.0, t.text);

            widgets.active.bg_fill = t.accent;
            widgets.active.weak_bg_fill = t.accent;
            widgets.active.bg_stroke = egui::Stroke::new(1.0, t.accent);
            widgets.active.corner_radius = radius;
            widgets.active.fg_stroke = egui::Stroke::new(1.0, Color32::WHITE);

            style.spacing.item_spacing = egui::vec2(10.0, 10.0);
            style.spacing.button_padding = egui::vec2(12.0, 7.0);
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
        let t = &Theme::current(ui, self.accent());
        ui.horizontal(|ui| {
            // App-icon chip + name, like the SwiftUI toolbar.
            let (rect, _) = ui.allocate_exact_size(egui::Vec2::splat(26.0), egui::Sense::hover());
            ui.painter().rect_filled(rect, 8, t.accent);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "▶",
                egui::FontId::proportional(12.0),
                Color32::WHITE,
            );
            ui.label(RichText::new("Squeeze").size(17.0).strong());

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::secondary_button(t, ui, "⚙ Settings").clicked() {
                    self.show_settings = true;
                }
                if theme::secondary_button(t, ui, "Open…").clicked() {
                    self.pick_file();
                }
            });
        });
    }

    /// Drop zone: dashed accent stroke, big arrow chip and prominent CTA.
    fn drop_zone(&mut self, ui: &mut egui::Ui, hovering: bool) {
        let t = &Theme::current(ui, self.accent());
        let fill = if hovering { t.tint(0.08) } else { t.card };
        let stroke = egui::Stroke::new(
            if hovering { 2.5 } else { 1.5 },
            if hovering {
                t.accent
            } else {
                t.accent.gamma_multiply(if t.dark { 0.55 } else { 0.65 })
            },
        );
        let mut picked = false;
        let inner = egui::Frame::NONE
            .fill(fill)
            .corner_radius(theme::CARD_RADIUS)
            .inner_margin(egui::Margin::symmetric(24, 34))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    theme::chip(t, ui, "⬆", 64.0, true);
                    ui.add_space(14.0);
                    ui.label(
                        RichText::new("Drag & drop a video here")
                            .size(20.0)
                            .strong(),
                    );
                    ui.add_space(2.0);
                    ui.label(t.muted("or", 13.0));
                    ui.add_space(10.0);
                    if theme::accent_button(t, ui, "Choose File", Some(190.0), 42.0, true).clicked()
                    {
                        picked = true;
                    }
                    ui.add_space(12.0);
                    ui.label(t.muted(
                        "Supports MP4, MOV, AVI, and other ffmpeg-supported formats",
                        12.5,
                    ));
                });
            });
        theme::dashed_rect(
            ui.painter(),
            inner.response.rect.shrink(1.0),
            stroke,
            8.0,
            6.0,
        );
        if picked {
            self.pick_file();
        }
    }

    fn ffmpeg_banner(&mut self, ui: &mut egui::Ui) {
        if theme::warning_banner(
            &Theme::current(ui, self.accent()),
            ui,
            "ffmpeg not found",
            Some(
                "Install it with `brew install ffmpeg` (macOS), `sudo apt install ffmpeg` \
                 (Debian/Ubuntu) or `winget install ffmpeg` (Windows).",
            ),
            "Recheck",
        ) {
            let ffmpeg = engine::find_tool("ffmpeg");
            self.ffmpeg_missing = ffmpeg.is_none();
            if let Some(path) = ffmpeg {
                self.hw = engine::detect_hardware(&path);
            }
        }
    }

    /// Video thumbnail with a play overlay and duration badge; clicking opens
    /// the source video in the platform's default player.
    fn thumbnail(&mut self, ui: &mut egui::Ui, t: &Theme, input: &std::path::Path, width: f32) {
        let height = width * 124.0 / 220.0;
        let (rect, resp) = ui.allocate_exact_size(egui::vec2(width, height), egui::Sense::click());
        let painter = ui.painter();
        match &self.thumbnail {
            Some(texture) => {
                painter.rect_filled(rect, 10, t.card_2);
                egui::Image::new(texture)
                    .fit_to_exact_size(egui::vec2(width, height))
                    .corner_radius(10)
                    .paint_at(ui, rect);
            }
            None => {
                painter.rect_filled(rect, 10, t.border.gamma_multiply(0.55));
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "🎞",
                    egui::FontId::proportional(32.0),
                    t.muted,
                );
            }
        }
        // Play badge, as in the SwiftUI mockup.
        painter.circle(
            rect.center(),
            17.0,
            Color32::from_black_alpha(90),
            Stroke::NONE,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "▶",
            egui::FontId::proportional(18.0),
            Color32::WHITE.gamma_multiply(0.92),
        );
        // Duration badge in the lower-right corner.
        if self.probe.duration > 0.0 {
            let label = format::duration(self.probe.duration);
            let galley = painter.layout_no_wrap(
                label.clone(),
                egui::FontId::proportional(11.5),
                Color32::WHITE,
            );
            let badge = egui::Rect::from_min_size(
                rect.right_bottom() - galley.size() - egui::vec2(20.0, 18.0),
                galley.size() + egui::vec2(14.0, 8.0),
            );
            painter.rect_filled(badge, 6, Color32::from_black_alpha(180));
            painter.text(
                badge.center(),
                egui::Align2::CENTER_CENTER,
                label,
                egui::FontId::proportional(11.5),
                Color32::WHITE,
            );
        }
        if resp.clicked() {
            engine::open_file(input);
        }
        resp.on_hover_cursor(egui::CursorIcon::PointingHand);
    }

    fn file_card(&mut self, ui: &mut egui::Ui) {
        let Some(input) = self.input.clone() else {
            return;
        };
        let t = &Theme::current(ui, self.accent());
        let name = input
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut removed = false;

        theme::card(t, ui, |ui| {
            ui.horizontal(|ui| {
                let thumb_w = 220.0f32.min(ui.available_width() * 0.42);
                self.thumbnail(ui, t, &input, thumb_w);
                ui.add_space(14.0);
                ui.vertical(|ui| {
                    ui.add_space(4.0);
                    ui.label(RichText::new(name).size(15.0).strong());
                    ui.add_space(6.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing.x = 14.0;
                        ui.label(t.muted("▣  ", 12.5));
                        ui.label(t.muted(format::file_size(self.input_size), 12.5));
                        ui.label(t.muted("◷  ", 12.5));
                        if self.probe.duration > 0.0 {
                            ui.label(t.muted(format::duration(self.probe.duration), 12.5));
                        }
                        if self.probe.width > 0
                            && self.probe.height > 0
                            && !self.settings.simple_mode
                        {
                            let long = self.probe.width.max(self.probe.height);
                            let tag = if long >= 3840 {
                                "4K"
                            } else if long >= 1920 {
                                "1080p"
                            } else if long >= 1280 {
                                "720p"
                            } else {
                                "SD"
                            };
                            ui.label(t.muted(
                                format!("▤  {tag} {}", input.extension().map(|e| {
                                    e.to_string_lossy().to_uppercase()
                                }).unwrap_or_default()),
                                12.5,
                            ));
                        }
                    });
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), |ui| {
                    if theme::secondary_button(t, ui, "✕")
                        .on_hover_text("Choose another video")
                        .clicked()
                    {
                        removed = true;
                    }
                });
            });
        });
        if removed {
            self.clear_file();
        }
    }

    /// Four wide preset cards, matching `presetCard` in ContentView.swift.
    fn preset_cards(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        let show_estimates = self.settings.show_estimates && self.probe.duration > 0.0;
        let mut chosen = None;

        ui.columns(Preset::ALL.len(), |columns| {
            for (column, preset) in columns.iter_mut().zip(Preset::ALL) {
                let selected = self.preset == preset;
                let fill = if selected { t.tint(0.08) } else { t.card };
                let stroke = egui::Stroke::new(
                    if selected { 1.5 } else { 1.0 },
                    if selected { t.accent } else { t.border },
                );
                let estimate = if show_estimates {
                    let bytes = self.estimate_for(preset);
                    if bytes > 0 {
                        format::estimate(bytes)
                    } else {
                        "—".into()
                    }
                } else {
                    "—".into()
                };

                let response = theme::card_styled(t, column, fill, stroke, |ui| {
                    ui.set_min_height(158.0);
                    let (header, _) = ui.allocate_exact_size(
                        egui::vec2(ui.available_width(), 42.0),
                        egui::Sense::hover(),
                    );
                    let icon_color = if selected { t.accent } else { t.text };
                    ui.painter().text(
                        header.center(),
                        egui::Align2::CENTER_CENTER,
                        preset.icon(),
                        egui::FontId::proportional(28.0),
                        icon_color,
                    );
                    let mark = header.right_top() + egui::vec2(-11.0, 11.0);
                    let painter = ui.painter();
                    if selected {
                        painter.circle(mark, 10.0, t.accent, Stroke::NONE);
                        painter.text(
                            mark,
                            egui::Align2::CENTER_CENTER,
                            "✓",
                            egui::FontId::proportional(12.0),
                            Color32::WHITE,
                        );
                    } else {
                        painter.circle(mark, 9.0, Color32::TRANSPARENT, Stroke::new(1.4, t.muted));
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(preset.short_name())
                            .size(14.0)
                            .strong()
                            .color(if selected { t.accent } else { t.text }),
                    );
                    ui.add_space(4.0);
                    egui::Frame::NONE
                        .fill(t.border.gamma_multiply(0.6))
                        .corner_radius(egui::CornerRadius::same(theme::CHIP_RADIUS))
                        .inner_margin(egui::Margin::symmetric(10, 5))
                        .show(ui, |ui| {
                            ui.label(t.muted(&estimate, 12.0));
                        });
                })
                .response
                .interact(egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
                if response.clicked() {
                    chosen = Some(preset);
                }
            }
        });
        if let Some(preset) = chosen {
            self.preset = preset;
            self.dirty = true;
        }
    }

    /// Compact 2×2 preset card used in the Edit tab.
    fn preset_mini(&mut self, ui: &mut egui::Ui, preset: Preset) {
        let t = &Theme::current(ui, self.accent());
        let selected = self.preset == preset;
        let bytes = self.estimate_for(preset);
        let estimate = if bytes > 0 {
            format::estimate(bytes)
        } else {
            "—".into()
        };
        let mut chosen = false;
        let fill = if selected { t.tint(0.08) } else { t.card };
        let stroke = egui::Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected { t.accent } else { t.border },
        );
        theme::card_styled(t, ui, fill, stroke, |ui| {
            ui.set_min_height(108.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new(preset.icon()).size(20.0).color(if selected {
                    t.accent
                } else {
                    t.text
                }));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    theme::checkmark(t, ui, selected);
                });
            });
            ui.label(
                RichText::new(preset.short_name())
                    .size(12.5)
                    .strong()
                    .color(if selected { t.accent } else { t.text }),
            );
            ui.add_space(4.0);
            egui::Frame::NONE
                .fill(t.border.gamma_multiply(0.6))
                .corner_radius(egui::CornerRadius::same(theme::SMALL_RADIUS))
                .inner_margin(egui::Margin::symmetric(8, 3))
                .show(ui, |ui| {
                    ui.label(t.muted(&estimate, 11.0));
                });
        })
        .response
        .interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
        .then(|| {
            chosen = true;
        });
        if chosen {
            self.preset = preset;
            self.dirty = true;
        }
    }

    /// Encoder / resolution pills under "More options".
    fn more_options_card(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        theme::card(t, ui, |ui| {
            let open = self.show_more_options;
            let header = ui
                .horizontal(|ui| {
                    ui.label(RichText::new("☰").size(14.0).color(t.muted));
                    ui.label(RichText::new("More options").size(14.0).strong());
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.label(t.muted(if open { "⌃" } else { "⌄" }, 15.0));
                    });
                })
                .response
                .interact(egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            if header.clicked() {
                self.show_more_options = !open;
            }

            if self.show_more_options {
                ui.add_space(12.0);
                ui.columns(2, |columns| {
                    columns[0].label(RichText::new("Encoder").size(12.5).color(t.muted));
                    columns[0].add_space(6.0);
                    columns[0].horizontal(|ui| {
                        for (encoder, label) in [
                            (Encoder::HardwareH264, Encoder::HardwareH264.short_name()),
                            (Encoder::HardwareHEVC, Encoder::HardwareHEVC.short_name()),
                            (Encoder::SoftwareX264, Encoder::SoftwareX264.short_name()),
                        ] {
                            if theme::pill(t, ui, label, self.encoder == encoder).clicked() {
                                self.encoder = encoder;
                                self.dirty = true;
                            }
                        }
                    });
                    if self.encoder.is_hardware() {
                        match self.hw.codec_for(self.encoder) {
                            Some(codec) => {
                                columns[0].label(t.muted(format!("Using {codec}"), 11.0))
                            }
                            None => columns[0].label(
                                RichText::new("No hardware encoder — falls back to x264.")
                                    .size(11.0)
                                    .color(t.warn),
                            ),
                        };
                    }
                    columns[1].label(RichText::new("Resolution").size(12.5).color(t.muted));
                    columns[1].add_space(6.0);
                    columns[1].horizontal(|ui| {
                        for (resolution, label) in Resolution::ALL.iter().map(|r| (*r, r.title())) {
                            if theme::pill(t, ui, label, self.resolution == resolution).clicked() {
                                self.resolution = resolution;
                                self.dirty = true;
                            }
                        }
                    });
                });
            }
        });
    }

    /// Save-to / output-filename row with an "Advanced ›" link in Simple mode.
    fn save_row(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        let ext = if self.audio_only {
            "m4a"
        } else {
            self.format.ext()
        };
        let location = self
            .input
            .as_ref()
            .and_then(|input| input.parent().map(|p| p.to_string_lossy().to_string()))
            .unwrap_or_default();
        let same_file = self.same_as_input();

        theme::card(t, ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("Save to").size(13.0).strong());
                ui.add_space(4.0);
                theme::chip(t, ui, "▣", 30.0, false);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new("Save beside original").size(13.0));
                    ui.label(t.muted(&location, 11.0));
                });
                ui.add_space(8.0);
                theme::vseparator(t, ui, 36.0);
                ui.add_space(8.0);
                let field_w = (ui.available_width()
                    - if self.settings.simple_mode {
                        110.0
                    } else {
                        20.0
                    })
                .max(110.0);
                ui.vertical(|ui| {
                    ui.label(t.muted("Output filename", 11.5));
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.output_stem)
                                .desired_width(field_w - 34.0)
                                .font(egui::TextStyle::Body),
                        );
                        ui.label(
                            RichText::new(format!(".{ext}"))
                                .monospace()
                                .size(12.5)
                                .color(t.muted),
                        );
                    });
                    if same_file {
                        ui.label(
                            RichText::new("This is the original file. Choose a different name.")
                                .size(11.5)
                                .color(t.danger),
                        );
                    }
                });
                if self.settings.simple_mode {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if theme::plain_button(t, ui, "Advanced ›", 12.5).clicked() {
                            self.settings.simple_mode = false;
                            self.settings.save();
                            self.advanced_tab = AdvancedTab::Compress;
                        }
                    });
                }
            });
        });
    }

    fn advanced_tabs(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        if theme::segmented(
            t,
            ui,
            &[
                (AdvancedTab::Compress, "Compress"),
                (AdvancedTab::Edit, "Edit"),
            ],
            &mut self.advanced_tab,
        ) {
            ui.ctx().request_repaint();
        }
    }

    /// Trim card shown in the Edit tab.
    fn trim_card(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        let end_hint = if self.probe.duration > 0.0 {
            format::duration(self.probe.duration)
        } else {
            "end".to_string()
        };
        theme::card(t, ui, |ui| {
            ui.label(RichText::new("Trim").size(14.0).strong());
            if self.probe.duration > 0.0 {
                ui.label(t.muted(
                    format!("Duration {}", format::duration(self.probe.duration)),
                    11.5,
                ));
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.label(t.muted("Start", 12.0));
                ui.add(
                    egui::TextEdit::singleline(&mut self.trim_start)
                        .desired_width(64.0)
                        .hint_text("0"),
                );
                ui.label(t.muted("End", 12.0));
                ui.add(
                    egui::TextEdit::singleline(&mut self.trim_end)
                        .desired_width(64.0)
                        .hint_text(end_hint),
                );
                ui.label(t.muted("seconds", 11.5));
            });
        });
    }

    fn edit_tab(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        ui.columns(2, |columns| {
            // Left: preview + trim.
            columns[0].vertical(|ui| {
                theme::card(t, ui, |ui| {
                    ui.label(RichText::new("Preview").size(14.0).strong());
                    ui.add_space(8.0);
                    if let Some(input) = self.input.clone() {
                        let width = ui.available_width().max(180.0);
                        self.thumbnail(ui, t, &input, width);
                    }
                    ui.add_space(6.0);
                    ui.label(t.muted("Tap the frame to play in your default app.", 11.5));
                });
                ui.add_space(12.0);
                self.trim_card(ui);
            });

            // Right: presets + all advanced choices.
            columns[1].vertical(|ui| {
                ui.label(RichText::new("Compression Preset").size(14.0).strong());
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let half = (ui.available_width() - 10.0) / 2.0;
                    ui.allocate_ui_with_layout(
                        egui::vec2(half, ui.available_height()),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            self.preset_mini(ui, Preset::HighQuality);
                            ui.add_space(8.0);
                            self.preset_mini(ui, Preset::Balanced);
                        },
                    );
                    ui.add_space(10.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(half, ui.available_height()),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            self.preset_mini(ui, Preset::Maximum);
                            ui.add_space(8.0);
                            self.preset_mini(ui, Preset::Web);
                        },
                    );
                });
                ui.add_space(12.0);
                ui.label(RichText::new("Encoder").size(12.5).color(t.muted));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for (encoder, label) in [
                        (Encoder::HardwareH264, Encoder::HardwareH264.short_name()),
                        (Encoder::HardwareHEVC, Encoder::HardwareHEVC.short_name()),
                        (Encoder::SoftwareX264, Encoder::SoftwareX264.short_name()),
                    ] {
                        if theme::pill(t, ui, label, self.encoder == encoder).clicked() {
                            self.encoder = encoder;
                            self.dirty = true;
                        }
                    }
                });
                ui.add_space(12.0);
                ui.label(RichText::new("Resolution").size(12.5).color(t.muted));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for (resolution, label) in Resolution::ALL.iter().map(|r| (*r, r.title())) {
                        if theme::pill(t, ui, label, self.resolution == resolution).clicked() {
                            self.resolution = resolution;
                            self.dirty = true;
                        }
                    }
                });
                ui.add_space(12.0);
                ui.label(RichText::new("Crop").size(12.5).color(t.muted));
                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    for (crop, label) in CropTemplate::ALL.iter().map(|c| (*c, c.title())) {
                        if theme::pill(t, ui, label, self.crop == crop).clicked() {
                            self.crop = crop;
                            self.dirty = true;
                        }
                    }
                });
                if self.crop == CropTemplate::Custom {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_crop_w)
                                .desired_width(70.0)
                                .hint_text("Width"),
                        );
                        ui.label(t.muted("×", 12.0));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.custom_crop_h)
                                .desired_width(70.0)
                                .hint_text("Height"),
                        );
                    });
                }
                ui.add_space(12.0);
                ui.label(RichText::new("Format").size(12.5).color(t.muted));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    for (format, label) in OutputFormat::ALL.iter().map(|f| (*f, f.title())) {
                        if theme::pill(t, ui, label, self.format == format && !self.audio_only)
                            .clicked()
                        {
                            self.format = format;
                            self.audio_only = false;
                            self.dirty = true;
                        }
                    }
                    ui.add_space(6.0);
                    ui.label(t.muted("Audio only", 11.5));
                    let mut audio_only = self.audio_only;
                    if theme::toggle(t, ui, &mut audio_only).clicked() {
                        self.audio_only = audio_only;
                        self.dirty = true;
                    }
                });
                ui.add_space(12.0);
                self.save_row(ui);
            });
        });

        if self.encoder.is_hardware() && self.hw.codec_for(self.encoder).is_none() {
            ui.add_space(10.0);
            ui.label(
                RichText::new("No matching hardware encoder in this ffmpeg build — this will fall back to Software x264.")
                    .size(11.5)
                    .color(t.warn),
            );
        }
    }

    fn error_card(&mut self, ui: &mut egui::Ui) {
        let Some(error) = self.error.clone() else {
            return;
        };
        let t = &Theme::current(ui, self.accent());
        let mut dismissed = false;
        theme::card_styled(
            t,
            ui,
            t.warn.gamma_multiply(if t.dark { 0.12 } else { 0.16 }),
            egui::Stroke::new(1.0, t.warn.gamma_multiply(0.5)),
            |ui| {
                ui.label(RichText::new("⚠  Compression failed").size(14.0).strong());
                ui.add_space(4.0);
                ui.label(t.muted(friendly_error(&error), 12.5));
                ui.add_space(8.0);
                if theme::plain_button(t, ui, "Dismiss", 12.5).clicked() {
                    dismissed = true;
                }
            },
        );
        if dismissed {
            self.error = None;
            self.phase = Phase::Ready;
        }
    }

    fn running_card(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        let mut cancelled = false;
        let percent = format!("{:.0}%", self.progress * 100.0);
        let eta = if self.eta_text.is_empty() {
            self.elapsed_text.clone()
        } else {
            self.eta_text.clone()
        };
        let speed = if self.settings.simple_mode || self.speed_text.is_empty() {
            String::new()
        } else if self.encode_fps > 0 {
            format!("•  {} ({} fps)", self.speed_text, self.encode_fps)
        } else {
            format!("•  {}", self.speed_text)
        };

        theme::card(t, ui, |ui| {
            ui.horizontal(|ui| {
                let cancel_w = 78.0;
                let percent_w = 46.0;
                let eta_w = 96.0;
                let speed_w = if speed.is_empty() { 0.0 } else { 160.0 };
                let bar_w = (ui.available_width() - cancel_w - percent_w - eta_w - speed_w - 34.0)
                    .max(50.0);
                theme::progress_bar(t, ui, self.progress as f32, bar_w);
                ui.add_sized(
                    [percent_w, 20.0],
                    egui::Label::new(RichText::new(percent).size(13.0).strong()),
                );
                theme::vseparator(t, ui, 22.0);
                ui.add_sized([eta_w, 20.0], egui::Label::new(t.muted(&eta, 12.0)));
                if !speed.is_empty() {
                    ui.add_sized([speed_w, 20.0], egui::Label::new(t.muted(&speed, 12.0)));
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::secondary_button(t, ui, "Cancel").clicked() {
                        cancelled = true;
                    }
                });
            });
            if !self.settings.simple_mode && !self.status.is_empty() {
                ui.add_space(6.0);
                ui.label(t.muted(&self.status, 11.5));
            }
        });
        if cancelled {
            self.cancel_run();
        }
    }

    fn done_card(&mut self, ui: &mut egui::Ui) {
        let saved = format::savings_percent(self.input_size, self.output_size);
        let t = &Theme::current(ui, self.accent());
        let mut revealed = false;
        let mut opened = false;
        let mut again = false;

        theme::card_styled(
            t,
            ui,
            t.success.gamma_multiply(0.08),
            Stroke::new(1.0, t.success.gamma_multiply(0.4)),
            |ui| {
                ui.label(
                    RichText::new("✓  Saved!")
                        .size(15.0)
                        .strong()
                        .color(t.success),
                );
                ui.add_space(6.0);
                let file_name = self
                    .output
                    .as_ref()
                    .and_then(|p| p.file_name())
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let summary = format!(
                    "{} → {}{}",
                    format::file_size(self.input_size),
                    format::file_size(self.output_size),
                    if saved >= 0.0 {
                        format!(" ({saved:.0}% smaller)")
                    } else {
                        String::new()
                    },
                );
                ui.label(RichText::new(summary).size(13.0).color(t.text));
                ui.label(t.muted(file_name, 12.0));
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if theme::secondary_button(t, ui, "Show in file manager").clicked() {
                        revealed = true;
                    }
                    ui.add_space(4.0);
                    if theme::secondary_button(t, ui, "Open folder").clicked() {
                        opened = true;
                    }
                    ui.add_space(4.0);
                    if theme::plain_button(t, ui, "Compress another", 12.5).clicked() {
                        again = true;
                    }
                });
            },
        );

        if revealed {
            self.reveal_output();
        }
        if opened {
            if let Some(output) = &self.output {
                engine::open_folder(output);
            }
        }
        if again {
            self.clear_file();
        }
    }

    /// Shared compress column used by Simple mode and the Advanced Compress tab.
    fn compress_column(&mut self, ui: &mut egui::Ui) {
        let t = &Theme::current(ui, self.accent());
        ui.vertical(|ui| {
            if self.ffmpeg_missing {
                self.ffmpeg_banner(ui);
                ui.add_space(12.0);
            }
            self.file_card(ui);
            ui.add_space(16.0);
            theme::section_title(ui, "Choose Compression");
            ui.add_space(10.0);
            self.preset_cards(ui);
            ui.add_space(12.0);
            self.more_options_card(ui);
            ui.add_space(12.0);
            self.save_row(ui);

            if self.settings.show_estimates
                && self.probe.duration > 0.0
                && self.input_size > 0
                && self.estimate_for(self.preset) >= self.input_size
            {
                ui.add_space(12.0);
                if theme::warning_banner(
                    t,
                    ui,
                    "Output may be larger than the original.",
                    None,
                    "Use Maximum",
                ) {
                    self.preset = Preset::Maximum;
                    self.dirty = true;
                }
            }

            ui.add_space(16.0);
            let label = if self.phase == Phase::Running {
                "◌  Compressing…"
            } else {
                "▶  Compress & Save"
            };
            if theme::accent_button(t, ui, label, None, 52.0, self.phase != Phase::Running)
                .clicked()
            {
                self.start_compression();
            }

            match self.phase {
                Phase::Running => {
                    ui.add_space(12.0);
                    self.running_card(ui);
                }
                Phase::Done => {
                    ui.add_space(12.0);
                    self.done_card(ui);
                }
                Phase::Failed => {
                    if self.error.is_some() {
                        ui.add_space(12.0);
                        self.error_card(ui);
                    }
                }
                _ => {}
            }
            ui.add_space(12.0);
            theme::trust_footer(t, ui);
        });
    }

    fn body(&mut self, ui: &mut egui::Ui, hovering: bool) {
        if self.input.is_none() {
            self.drop_zone(ui, hovering);
            if self.ffmpeg_missing {
                ui.add_space(12.0);
                self.ffmpeg_banner(ui);
            }
            return;
        }

        if !self.settings.simple_mode {
            self.advanced_tabs(ui);
            ui.add_space(12.0);
        }

        match (self.settings.simple_mode, self.advanced_tab) {
            (true, _) | (false, AdvancedTab::Compress) => self.compress_column(ui),
            (false, AdvancedTab::Edit) => {
                self.file_card(ui);
                ui.add_space(16.0);
                self.edit_tab(ui);
                ui.add_space(16.0);
                let t = &Theme::current(ui, self.accent());
                if theme::accent_button(
                    t,
                    ui,
                    "↓  Export",
                    None,
                    52.0,
                    self.phase != Phase::Running,
                )
                .clicked()
                {
                    self.start_compression();
                }
                match self.phase {
                    Phase::Running => {
                        ui.add_space(12.0);
                        self.running_card(ui);
                    }
                    Phase::Done => {
                        ui.add_space(12.0);
                        self.done_card(ui);
                    }
                    Phase::Failed => {
                        if self.error.is_some() {
                            ui.add_space(12.0);
                            self.error_card(ui);
                        }
                    }
                    _ => {}
                }
                ui.add_space(12.0);
                theme::trust_footer(t, ui);
            }
        }
    }

    fn replace_dialog(&mut self, ctx: &egui::Context) {
        if !self.pending_replace {
            return;
        }
        let t = &Theme::for_mode(
            matches!(self.settings.appearance, Appearance::Dark)
                || (self.settings.appearance == Appearance::System
                    && ctx.theme() == egui::Theme::Dark),
            self.accent(),
        );
        let name = self
            .output_path()
            .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))
            .unwrap_or_default();
        let mut decision: Option<bool> = None;
        egui::Window::new("Replace existing file?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(
                egui::Frame::NONE
                    .fill(t.card)
                    .stroke(egui::Stroke::new(1.0, t.border))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::same(18)),
            )
            .show(ctx, |ui| {
                ui.label(RichText::new("Replace existing file?").size(15.0).strong());
                ui.add_space(4.0);
                ui.label(t.muted(format!("{name} already exists. Replace it?"), 13.0));
                ui.add_space(12.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if theme::danger_button(t, ui, "Replace").clicked() {
                        decision = Some(true);
                    }
                    if theme::secondary_button(t, ui, "Cancel").clicked() {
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
        let dark = match self.settings.appearance {
            Appearance::System => ctx.theme() == egui::Theme::Dark,
            Appearance::Light => false,
            Appearance::Dark => true,
        };
        let t = &Theme::for_mode(dark, self.accent());
        let mut open = true;
        let mut changed = false;

        egui::Window::new("Settings")
            .open(&mut open)
            .collapsible(false)
            .resizable(false)
            .default_size([700.0, 560.0])
            .frame(
                egui::Frame::NONE
                    .fill(t.bg)
                    .stroke(egui::Stroke::new(1.0, t.border))
                    .corner_radius(egui::CornerRadius::same(14))
                    .inner_margin(egui::Margin::ZERO),
            )
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    // Sidebar: brand + General / Appearance, like SettingsView.swift.
                    ui.allocate_ui_with_layout(
                        egui::vec2(190.0, ui.available_height()),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            egui::Frame::NONE
                                .fill(t.card.gamma_multiply(if t.dark { 0.75 } else { 0.96 }))
                                .inner_margin(egui::Margin::symmetric(12, 14))
                                .show(ui, |ui| {
                                    ui.horizontal(|ui| {
                                        theme::chip(t, ui, "▶", 26.0, true);
                                        ui.label(RichText::new("Squeeze").size(15.0).strong());
                                    });
                                    ui.add_space(14.0);
                                    for (page, glyph, label) in [
                                        (SettingsPage::General, "⚙", "General"),
                                        (SettingsPage::Appearance, "◐", "Appearance"),
                                    ] {
                                        let selected = self.settings_page == page;
                                        let (rect, resp) =
                                            ui.allocate_exact_size(egui::vec2(164.0, 34.0), egui::Sense::click());
                                        if selected {
                                            ui.painter().rect_filled(rect, 8, t.tint(0.15));
                                        }
                                        ui.painter().text(
                                            egui::pos2(rect.left() + 14.0, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            glyph,
                                            egui::FontId::proportional(14.0),
                                            if selected { t.accent } else { t.muted },
                                        );
                                        ui.painter().text(
                                            egui::pos2(rect.left() + 38.0, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            label,
                                            egui::FontId::proportional(13.5),
                                            if selected { t.accent } else { t.text },
                                        );
                                        if resp.clicked() {
                                            self.settings_page = page;
                                        }
                                        ui.add_space(4.0);
                                    }
                                });
                        },
                    );

                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.add_space(24.0);
                        match self.settings_page {
                            SettingsPage::General => {
                                ui.label(RichText::new("Default Interface").size(20.0).strong());
                                ui.label(t.muted(
                                    "Choose which interface to open by default when launching Squeeze.",
                                    13.0,
                                ));
                                ui.add_space(14.0);
                                ui.horizontal(|ui| {
                                    let card_w = (ui.available_width() - 10.0) / 2.0;
                                    for (index, (simple, glyph, title, caption)) in [
                                        (true, "▢", "Simple", "Cleaner, easier workflow"),
                                        (false, "☰", "Advanced", "More options and control"),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    {
                                        if index > 0 {
                                            ui.add_space(10.0);
                                        }
                                        let active = self.settings.simple_mode == simple;
                                        let (rect, resp) = ui.allocate_exact_size(
                                            egui::vec2(card_w, 68.0),
                                            egui::Sense::click(),
                                        );
                                        ui.painter().rect_filled(
                                            rect,
                                            12,
                                            if active { t.accent } else { t.card },
                                        );
                                        if !active {
                                            ui.painter().rect_stroke(
                                                rect,
                                                12,
                                                egui::Stroke::new(1.0, t.border),
                                                egui::StrokeKind::Inside,
                                            );
                                        }
                                        let fg = if active { Color32::WHITE } else { t.text };
                                        let sub = if active {
                                            Color32::WHITE.gamma_multiply(0.85)
                                        } else {
                                            t.muted
                                        };
                                        ui.painter().text(
                                            egui::pos2(rect.left() + 14.0, rect.center().y),
                                            egui::Align2::LEFT_CENTER,
                                            glyph,
                                            egui::FontId::proportional(22.0),
                                            fg,
                                        );
                                        ui.painter().text(
                                            egui::pos2(rect.left() + 52.0, rect.top() + 24.0),
                                            egui::Align2::LEFT_CENTER,
                                            title,
                                            egui::FontId::proportional(14.0),
                                            fg,
                                        );
                                        ui.painter().text(
                                            egui::pos2(rect.left() + 52.0, rect.top() + 45.0),
                                            egui::Align2::LEFT_CENTER,
                                            caption,
                                            egui::FontId::proportional(11.5),
                                            sub,
                                        );
                                        if resp.clicked() && self.settings.simple_mode != simple {
                                            self.settings.simple_mode = simple;
                                            changed = true;
                                        }
                                    }
                                });
                                ui.add_space(24.0);
                                ui.label(RichText::new("Behavior").size(17.0).strong());
                                ui.label(t.muted("Other settings to improve your experience.", 13.0));
                                ui.add_space(10.0);
                                theme::card(t, ui, |ui| {
                                    theme::setting_row(
                                        t,
                                        ui,
                                        "⌨",
                                        "Check ffmpeg on launch",
                                        "Automatically verify that ffmpeg is installed and ready to use.",
                                        |ui| {
                                            let mut value = self.settings.check_ffmpeg_on_launch;
                                            if theme::toggle(t, ui, &mut value).clicked() {
                                                self.settings.check_ffmpeg_on_launch = value;
                                                changed = true;
                                            }
                                        },
                                    );
                                    ui.add_space(8.0);
                                    let (line, _) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 1.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(line, 0.0, t.border);
                                    ui.add_space(8.0);
                                    theme::setting_row(
                                        t,
                                        ui,
                                        "▤",
                                        "Show compression estimates",
                                        "Display the estimated file size before compressing.",
                                        |ui| {
                                            let mut value = self.settings.show_estimates;
                                            if theme::toggle(t, ui, &mut value).clicked() {
                                                self.settings.show_estimates = value;
                                                changed = true;
                                            }
                                        },
                                    );
                                    ui.add_space(8.0);
                                    let (line, _) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 1.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(line, 0.0, t.border);
                                    ui.add_space(8.0);
                                    theme::setting_row(
                                        t,
                                        ui,
                                        "⟳",
                                        "Ask before replacing an existing file",
                                        "You'll be prompted if a file with the same name exists.",
                                        |ui| {
                                            let mut value = self.settings.ask_before_replace;
                                            if theme::toggle(t, ui, &mut value).clicked() {
                                                self.settings.ask_before_replace = value;
                                                changed = true;
                                            }
                                        },
                                    );
                                });
                                ui.add_space(24.0);
                                ui.label(RichText::new("About").size(17.0).strong());
                                ui.add_space(10.0);
                                theme::card(t, ui, |ui| {
                                    ui.horizontal(|ui| {
                                        theme::chip(t, ui, "ⓘ", 34.0, false);
                                        ui.add_space(4.0);
                                        ui.vertical(|ui| {
                                            ui.label(RichText::new("Squeeze").size(13.5).strong());
                                            ui.label(t.muted("Version 1.0.0 (1)", 11.5));
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if theme::secondary_button(t, ui, "Check for Updates…")
                                                    .clicked()
                                                {
                                                    engine::open_file(Path::new(
                                                        "https://github.com/desmondknunoo/squeeze/releases",
                                                    ));
                                                }
                                            },
                                        );
                                    });
                                });
                            }
                            SettingsPage::Appearance => {
                                ui.label(RichText::new("Appearance").size(20.0).strong());
                                ui.label(t.muted("Choose how Squeeze looks on your Mac.", 13.0));
                                ui.add_space(14.0);
                                theme::card(t, ui, |ui| {
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(RichText::new("Appearance").size(13.5).strong());
                                            ui.label(t.muted(
                                                "Follow your system or choose a specific appearance.",
                                                11.5,
                                            ));
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                ui.allocate_ui_with_layout(
                                                    egui::vec2(220.0, 32.0),
                                                    egui::Layout::right_to_left(egui::Align::Center),
                                                    |ui| {
                                                        let appearance = &mut self.settings.appearance;
                                                        if theme::segmented(
                                                            t,
                                                            ui,
                                                            &[
                                                                (Appearance::System, "System"),
                                                                (Appearance::Light, "Light"),
                                                                (Appearance::Dark, "Dark"),
                                                            ],
                                                            appearance,
                                                        ) {
                                                            changed = true;
                                                        }
                                                    },
                                                );
                                            },
                                        );
                                    });
                                    ui.add_space(12.0);
                                    let (line, _) = ui.allocate_exact_size(
                                        egui::vec2(ui.available_width(), 1.0),
                                        egui::Sense::hover(),
                                    );
                                    ui.painter().rect_filled(line, 0.0, t.border);
                                    ui.add_space(12.0);
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.label(RichText::new("Theme Color").size(13.5).strong());
                                            ui.label(t.muted(
                                                "Choose the accent color used across Squeeze.",
                                                11.5,
                                            ));
                                        });
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                for accent in Accent::ALL {
                                                    let (r, g, b) = accent.rgb();
                                                    if theme::swatch(
                                                        t,
                                                        ui,
                                                        Color32::from_rgb(r, g, b),
                                                        self.settings.accent == accent,
                                                    )
                                                    .clicked()
                                                    {
                                                        self.settings.accent = accent;
                                                        changed = true;
                                                    }
                                                }
                                            },
                                        );
                                    });
                                });
                            }
                        }
                        ui.add_space(24.0);
                    });
                });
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
        self.poll_thumbnail(&ctx);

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

        egui::Panel::top("header")
            .frame(
                egui::Frame::NONE
                    .inner_margin(egui::Margin::symmetric(16, 10))
                    .fill(ctx.style_of(ctx.theme()).visuals.panel_fill),
            )
            .show(ui, |ui| self.header(ui));

        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let avail = ui.available_rect_before_wrap();
                    // Matches the SwiftUI compress column's 780pt max width.
                    let width = 780.0f32.min(avail.width() - 48.0).max(380.0);
                    let column_rect = egui::Rect::from_center_size(
                        avail.center(),
                        egui::vec2(width, avail.height()),
                    );
                    // `scope_builder` (unlike `new_child`) allocates the child's
                    // used space back to the scroll area, so the scroll extent
                    // grows with the body. Without this the content size stays
                    // at zero: no scrollbar ever appears and everything below
                    // the first screenful — including Compress & Save — is
                    // clipped away with no way to reach it.
                    ui.scope_builder(egui::UiBuilder::new().max_rect(column_rect), |ui| {
                        self.body(ui, hovering)
                    });
                });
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

/// Extract a 220×124 PNG frame with ffmpeg for the file-card thumbnail.
fn extract_frame(path: &Path) -> Option<egui::ColorImage> {
    let ffmpeg = engine::find_tool("ffmpeg")?;
    let output = Command::new(ffmpeg)
        .args(["-hide_banner", "-loglevel", "error", "-ss", "1", "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=220:124:force_original_aspect_ratio=decrease,pad=220:124:(ow-iw)/2:(oh-ih)/2",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let decoded = image::load_from_memory(&output.stdout).ok()?.to_rgba8();
    let (width, height) = decoded.dimensions();
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [width as usize, height as usize],
        decoded.as_raw(),
    ))
}

/// Plain-language errors, matching `ContentView.friendlyError`.
fn friendly_error(message: &str) -> String {
    let lower = message.to_lowercase();
    if lower.contains("no such file") || lower.contains("not found") {
        return "The input file could not be read. It may have been moved or deleted.".into();
    }
    if lower.contains("no such filter") {
        return "This build of ffmpeg is missing a required filter. Try installing ffmpeg via Homebrew: brew install ffmpeg.".into();
    }
    if lower.contains("invalid data") || lower.contains("moov atom not found") {
        return "This file appears to be corrupt or incomplete, so it can't be compressed.".into();
    }
    message.to_string()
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
            .with_inner_size([1000.0, 740.0])
            .with_min_inner_size([760.0, 620.0]),
        ..Default::default()
    };
    eframe::run_native(
        "Squeeze",
        options,
        Box::new(move |_cc| Ok(Box::new(SqueezeApp::new(settings)))),
    )
}
