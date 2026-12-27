//! Design tokens and custom widgets matching the approved Squeeze mockups.
//!
//! Values mirror `ContentView.swift` / `SettingsView.swift`: 12pt cards,
//! 8pt chips and pills, accent-driven selection, amber warnings and a
//! hairline-separated trust footer.

use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, CursorIcon, FontId, Frame, InnerResponse, Margin,
    Response, RichText, Sense, Stroke, Ui, Vec2,
};

/// Corner radius tokens (SwiftUI points → egui pixels).
pub const CARD_RADIUS: u8 = 12;
pub const CHIP_RADIUS: u8 = 8;
pub const SMALL_RADIUS: u8 = 6;

pub struct Theme {
    pub dark: bool,
    pub accent: Color32,
    pub bg: Color32,
    pub card: Color32,
    pub card_2: Color32,
    pub border: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warn: Color32,
}

impl Theme {
    /// Palette for the current dark/light mode plus the accent colour.
    pub fn for_mode(dark: bool, accent: Color32) -> Theme {
        if dark {
            Theme {
                dark,
                accent,
                bg: Color32::from_rgb(0x13, 0x13, 0x15),
                card: Color32::from_rgb(0x1E, 0x1E, 0x22),
                card_2: Color32::from_rgb(0x27, 0x27, 0x2C),
                border: Color32::from_rgb(0x2D, 0x2D, 0x33),
                text: Color32::from_rgb(0xEC, 0xEC, 0xEE),
                muted: Color32::from_rgb(0x96, 0x96, 0x9E),
                danger: Color32::from_rgb(0xFF, 0x6B, 0x5E),
                success: Color32::from_rgb(0x4A, 0xDE, 0x80),
                warn: Color32::from_rgb(0xF5, 0xA6, 0x23),
            }
        } else {
            Theme {
                dark,
                accent,
                bg: Color32::from_rgb(0xF2, 0xF2, 0xF4),
                card: Color32::from_rgb(0xFF, 0xFF, 0xFF),
                card_2: Color32::from_rgb(0xF6, 0xF6, 0xF8),
                border: Color32::from_rgb(0xE4, 0xE4, 0xE9),
                text: Color32::from_rgb(0x1D, 0x1D, 0x1F),
                muted: Color32::from_rgb(0x74, 0x74, 0x7D),
                danger: Color32::from_rgb(0xD0, 0x34, 0x2C),
                success: Color32::from_rgb(0x1D, 0x9A, 0x50),
                warn: Color32::from_rgb(0xC7, 0x77, 0x00),
            }
        }
    }

    pub fn muted(&self, text: impl Into<String>, size: f32) -> RichText {
        RichText::new(text).size(size).color(self.muted)
    }

    /// Selected-card tint: accent fill at ~8% (SwiftUI `accent.opacity(0.08)`).
    pub fn tint(&self, amount: f32) -> Color32 {
        self.accent.gamma_multiply(amount)
    }

    /// Palette for the theme currently active in this `Ui`.
    pub fn current(ui: &Ui, accent: Color32) -> Theme {
        Self::for_mode(ui.visuals().dark_mode, accent)
    }
}

/// Rounded card with a hairline border.
pub fn card<R>(t: &Theme, ui: &mut Ui, add: impl FnOnce(&mut Ui) -> R) -> InnerResponse<R> {
    card_styled(t, ui, t.card, Stroke::new(1.0, t.border), add)
}

/// Card with an explicit fill and border (selected/hover/success states).
pub fn card_styled<R>(
    _t: &Theme,
    ui: &mut Ui,
    fill: Color32,
    stroke: Stroke,
    add: impl FnOnce(&mut Ui) -> R,
) -> InnerResponse<R> {
    Frame::NONE
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(CARD_RADIUS))
        .inner_margin(Margin::same(14))
        .show(ui, add)
}

pub fn section_title(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).size(17.0).strong());
}

/// Full-width (or fixed-width) accent button, drawn to match every theme.
pub fn accent_button(
    t: &Theme,
    ui: &mut Ui,
    label: &str,
    width: Option<f32>,
    height: f32,
    enabled: bool,
) -> Response {
    let width = width.unwrap_or_else(|| ui.available_width());
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, height), Sense::click());
    let painter = ui.painter();
    let fill = if enabled { t.accent } else { t.card_2 };
    painter.rect_filled(rect, CARD_RADIUS, fill);
    if enabled && resp.hovered() {
        painter.rect_filled(rect, CARD_RADIUS, Color32::WHITE.gamma_multiply(0.09));
    }
    let color = if enabled { Color32::WHITE } else { t.muted };
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(15.0),
        color,
    );
    resp.on_hover_cursor(if enabled {
        CursorIcon::PointingHand
    } else {
        CursorIcon::Default
    })
}

/// Neutral secondary button (8pt corners, like the Swift bordered style).
pub fn secondary_button(t: &Theme, ui: &mut Ui, label: &str) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(label.to_string(), FontId::proportional(13.5), t.text);
    let width = galley.size().x + 28.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, CHIP_RADIUS, t.card_2);
    painter.rect_stroke(
        rect,
        CHIP_RADIUS,
        Stroke::new(1.0, t.border),
        egui::StrokeKind::Inside,
    );
    if resp.hovered() {
        painter.rect_filled(
            rect,
            CHIP_RADIUS,
            Color32::WHITE.gamma_multiply(if t.dark { 0.05 } else { 0.4 }),
        );
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.5),
        t.text,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Danger variant of [`secondary_button`].
pub fn danger_button(t: &Theme, ui: &mut Ui, label: &str) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(110.0, 34.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, CHIP_RADIUS, t.danger.gamma_multiply(0.18));
    painter.rect_stroke(
        rect,
        CHIP_RADIUS,
        Stroke::new(1.0, t.danger),
        egui::StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.5),
        t.danger,
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Borderless accent-coloured text action ("Compress Another", "Advanced ›").
pub fn plain_button(t: &Theme, ui: &mut Ui, label: &str, size: f32) -> Response {
    let galley =
        ui.painter()
            .layout_no_wrap(label.to_string(), FontId::proportional(size), t.accent);
    let (rect, resp) = ui.allocate_exact_size(galley.size(), Sense::click());
    ui.painter().text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(size),
        if resp.hovered() {
            t.accent.gamma_multiply(0.75)
        } else {
            t.accent
        },
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Radio circle, used by settings rows.
pub fn radio(t: &Theme, ui: &mut Ui, selected: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(24.0), Sense::hover());
    let center = rect.center();
    let painter = ui.painter();
    painter.circle(
        center,
        10.0,
        Color32::TRANSPARENT,
        Stroke::new(1.6, if selected { t.accent } else { t.muted }),
    );
    if selected {
        painter.circle(center, 5.0, t.accent, Stroke::NONE);
    }
}

/// Filled checkmark indicator on the right of a selected card.
pub fn checkmark(t: &Theme, ui: &mut Ui, selected: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
    let painter = ui.painter();
    if selected {
        painter.circle(rect.center(), 10.0, t.accent, Stroke::NONE);
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "✓",
            FontId::proportional(13.0),
            Color32::WHITE,
        );
    } else {
        painter.circle(
            rect.center(),
            9.0,
            Color32::TRANSPARENT,
            Stroke::new(1.5, t.muted),
        );
    }
}

/// Rounded-square icon chip (preset icon, file glyph, setting icon).
pub fn chip(t: &Theme, ui: &mut Ui, glyph: &str, size: f32, selected: bool) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let fill = if selected { t.tint(0.12) } else { t.card_2 };
    painter.rect_filled(rect, CHIP_RADIUS as f32, fill);
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        glyph,
        FontId::proportional(size * 0.5),
        if selected { t.accent } else { t.text },
    );
}

/// Dashed border like the drop zone in the mockups (`strokeBorder(dash: [8])`).
pub fn dashed_rect(painter: &egui::Painter, rect: egui::Rect, stroke: Stroke, dash: f32, gap: f32) {
    let tl = rect.min;
    let tr = rect.right_top();
    let br = rect.max;
    let bl = rect.left_bottom();
    for edge in [vec![tl, tr], vec![tr, br], vec![br, bl], vec![bl, tl]] {
        painter.extend(egui::Shape::dashed_line(&edge, stroke, dash, gap));
    }
}

/// Vertical hairline divider (0.35 separator opacity in SwiftUI).
pub fn vseparator(t: &Theme, ui: &mut Ui, height: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(1.0, height), Sense::hover());
    ui.painter()
        .rect_filled(rect, 0.0, t.border.gamma_multiply(0.6));
}

/// One choice in a segmented control row. Returns true when clicked.
fn segment(t: &Theme, ui: &mut Ui, width: f32, label: &str, selected: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CHIP_RADIUS,
        if selected { t.accent } else { t.card_2 },
    );
    if !selected {
        painter.rect_stroke(
            rect,
            CHIP_RADIUS,
            Stroke::new(1.0, t.border),
            egui::StrokeKind::Inside,
        );
    }
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        FontId::proportional(13.0),
        if selected { Color32::WHITE } else { t.text },
    );
    let clicked = resp.clicked() && !selected;
    resp.on_hover_cursor(CursorIcon::PointingHand);
    clicked
}

/// Segmented pill control across the available width.
pub fn segmented<T: PartialEq + Copy>(
    t: &Theme,
    ui: &mut Ui,
    options: &[(T, &str)],
    current: &mut T,
) -> bool {
    let gap = 6.0;
    let width = ui.available_width() - gap * (options.len() - 1) as f32;
    let item_width = width / options.len() as f32;
    let mut changed = false;
    ui.horizontal(|ui| {
        for (index, (value, label)) in options.iter().enumerate() {
            if index > 0 {
                ui.add_space(gap);
            }
            if segment(t, ui, item_width, label, *current == *value) {
                *current = *value;
                changed = true;
            }
        }
    });
    changed
}

/// Compact pill button used for encoder, resolution, crop and format choices.
pub fn pill(t: &Theme, ui: &mut Ui, label: &str, selected: bool) -> Response {
    let font = FontId::proportional(13.0);
    let galley = ui.painter().layout_no_wrap(
        label.to_string(),
        font.clone(),
        if selected { Color32::WHITE } else { t.text },
    );
    let (rect, resp) =
        ui.allocate_exact_size(galley.size() + Vec2::new(28.0, 14.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(
        rect,
        CHIP_RADIUS,
        if selected {
            t.accent
        } else {
            t.border.gamma_multiply(0.6)
        },
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        label,
        font,
        if selected { Color32::WHITE } else { t.text },
    );
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// iOS-style toggle switch.
pub fn toggle(t: &Theme, ui: &mut Ui, on: &mut bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(42.0, 24.0), Sense::click());
    let painter = ui.painter();
    painter.rect_filled(rect, 12, if *on { t.accent } else { t.border });
    let knob_x = if *on {
        rect.right() - 12.0
    } else {
        rect.left() + 12.0
    };
    painter.circle(
        egui::pos2(knob_x, rect.center().y),
        10.0,
        Color32::WHITE,
        Stroke::NONE,
    );
    if resp.clicked() {
        *on = !*on;
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Thin rounded progress bar, 3pt fill radius per the design system.
pub fn progress(t: &Theme, ui: &mut Ui, fraction: f32) {
    progress_bar(t, ui, fraction, ui.available_width());
}

pub fn progress_bar(t: &Theme, ui: &mut Ui, fraction: f32, width: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 7.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, SMALL_RADIUS as f32, t.card_2);
    if fraction > 0.0 {
        let filled = (width * fraction.clamp(0.0, 1.0)).max(7.0);
        let fill_rect = egui::Rect::from_min_size(rect.min, Vec2::new(filled, 7.0));
        painter.rect_filled(fill_rect, SMALL_RADIUS as f32, t.accent);
    }
}

/// Amber warning banner: icon left, copy in the middle, action on the right.
/// Returns true when the action button was clicked.
pub fn warning_banner(
    t: &Theme,
    ui: &mut Ui,
    title: &str,
    detail: Option<&str>,
    action: &str,
) -> bool {
    let mut clicked = false;
    card_styled(
        t,
        ui,
        t.warn.gamma_multiply(if t.dark { 0.12 } else { 0.16 }),
        Stroke::new(1.0, t.warn.gamma_multiply(0.5)),
        |ui| {
            ui.horizontal(|ui| {
                ui.label(RichText::new("⚠").size(18.0).color(t.warn));
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(title).size(14.0).strong());
                    if let Some(detail) = detail {
                        ui.label(t.muted(detail, 12.5));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if plain_button(t, ui, action, 13.0).clicked() {
                        clicked = true;
                    }
                });
            });
        },
    );
    clicked
}

/// Small secondary icon + text items with hairlines: the trust strip.
pub fn trust_footer(t: &Theme, ui: &mut Ui) {
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 0.0;
        let items = [
            ("🔒", "Saved locally"),
            ("⊘", "No accounts"),
            ("◎", "Apple Silicon optimized"),
        ];
        for (index, (glyph, label)) in items.iter().enumerate() {
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                ui.label(t.muted(*glyph, 12.0));
                ui.label(t.muted(*label, 12.0));
            });
            ui.add_space(8.0);
            if index + 1 < items.len() {
                vseparator(t, ui, 16.0);
            }
        }
    });
}

/// Clickable theme-colour swatch with a white checkmark when selected.
pub fn swatch(_t: &Theme, ui: &mut Ui, color: Color32, selected: bool) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(30.0), Sense::click());
    let center = rect.center();
    let painter = ui.painter();
    if selected {
        painter.circle(center, 14.5, Color32::TRANSPARENT, Stroke::new(2.0, color));
    }
    painter.circle(center, 11.0, color, Stroke::NONE);
    if selected {
        painter.text(
            center,
            Align2::CENTER_CENTER,
            "✓",
            FontId::proportional(12.0),
            Color32::WHITE,
        );
    }
    resp.on_hover_cursor(CursorIcon::PointingHand)
}

/// Settings row: icon chip, title + description, control on the right.
pub fn setting_row<R>(
    t: &Theme,
    ui: &mut Ui,
    glyph: &str,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut Ui) -> R,
) {
    ui.horizontal(|ui| {
        chip(t, ui, glyph, 34.0, false);
        ui.add_space(4.0);
        ui.vertical(|ui| {
            ui.label(RichText::new(title).size(14.0).strong());
            ui.label(t.muted(desc, 12.0));
        });
        ui.with_layout(egui::Layout::right_to_left(Align::Center), control);
    });
}
