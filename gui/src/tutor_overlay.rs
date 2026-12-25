//! Agent-led spotlight highlight box and interactive Tutor / Guided Lab overlay.

use std::collections::HashMap;

use eframe::egui::{
    self, Align2, Area, Color32, CornerRadius, FontId, Id, LayerId, Order, Pos2, Rect, RichText,
    Stroke, Vec2,
};


#[derive(Clone, Debug)]
pub enum HighlightTarget {
    /// Named Studio UI region (e.g. "canvas", "spectrum", "waterfall", "lcd_mirror",
    /// "sidebar", "mode_buttons", "view_tabs", "top_bar", "drawer", "sd_panel", "ota_panel").
    Named(String),
    /// Normalized rectangle in window coordinates (0.0..=1.0).
    NormalizedRect { x: f32, y: f32, w: f32, h: f32 },
    /// Frequency band in MHz across the SDR Spectrum + Waterfall plots.
    SdrFreqBand { start_mhz: f32, end_mhz: f32 },
}

#[derive(Clone, Debug)]
pub struct HighlightOverlay {
    pub target: HighlightTarget,
    pub label: String,
    pub color: [u8; 3],
}

#[derive(Clone, Debug)]
pub struct TutorCard {
    pub step_badge: String,
    pub title: String,
    pub body: String,
    pub seq: u64,
    pub acked: bool,
}

#[derive(Clone, Default)]
pub struct TutorOverlayState {
    pub highlight: Option<HighlightOverlay>,
    pub card: Option<TutorCard>,
    pub next_seq: u64,
}

impl TutorOverlayState {
    pub fn show_card(&mut self, step_badge: String, title: String, body: String) {
        self.next_seq = self.next_seq.wrapping_add(1);
        self.card = Some(TutorCard {
            step_badge,
            title,
            body,
            seq: self.next_seq,
            acked: false,
        });
    }
}

/// Live UI region geometry captured each frame so named highlights track window resizing.
pub struct UiRegions {
    pub window_rect: Rect,
    pub named: HashMap<&'static str, Rect>,
    pub sdr_spec_plot: Option<Rect>,
    pub sdr_wf_plot: Option<Rect>,
    pub sdr_start_mhz: f32,
    pub sdr_span_mhz: f32,
}

impl Default for UiRegions {
    fn default() -> Self {
        Self {
            window_rect: Rect::NOTHING,
            named: HashMap::new(),
            sdr_spec_plot: None,
            sdr_wf_plot: None,
            sdr_start_mhz: 2402.0,
            sdr_span_mhz: 79.5,
        }
    }
}

impl UiRegions {
    pub fn begin_frame(&mut self, window_rect: Rect) {
        self.window_rect = window_rect;
        self.named.clear();
        self.sdr_spec_plot = None;
        self.sdr_wf_plot = None;
    }

    pub fn register(&mut self, name: &'static str, rect: Rect) {
        self.named.insert(name, rect);
    }

    pub fn resolve_highlight(&self, target: &HighlightTarget) -> Vec<Rect> {
        match target {
            HighlightTarget::Named(key) => {
                let k = key.to_ascii_lowercase();
                if let Some(&r) = self.named.get(k.as_str()) {
                    vec![r]
                } else {
                    Vec::new()
                }
            }
            HighlightTarget::NormalizedRect { x, y, w, h } => {
                let wr = self.window_rect;
                let min = Pos2::new(wr.min.x + x.clamp(0.0, 1.0) * wr.width(), wr.min.y + y.clamp(0.0, 1.0) * wr.height());
                let max = Pos2::new(
                    (min.x + w.clamp(0.01, 1.0) * wr.width()).min(wr.max.x),
                    (min.y + h.clamp(0.01, 1.0) * wr.height()).min(wr.max.y),
                );
                vec![Rect::from_min_max(min, max)]
            }
            HighlightTarget::SdrFreqBand { start_mhz, end_mhz } => {
                let base = if self.sdr_start_mhz <= 0.0 {
                    2402.0_f32
                } else {
                    self.sdr_start_mhz
                };
                let span = if self.sdr_span_mhz > 0.0 {
                    self.sdr_span_mhz
                } else {
                    79.5_f32
                };
                let f0 = ((*start_mhz - base) / span).clamp(0.0, 1.0);
                let f1 = ((*end_mhz - base) / span).clamp(0.0, 1.0);
                let (lo, hi) = if f0 <= f1 { (f0, f1) } else { (f1, f0) };
                let mut out = Vec::new();
                for plot in [self.sdr_spec_plot, self.sdr_wf_plot].into_iter().flatten() {
                    let x0 = plot.min.x + lo * plot.width();
                    let x1 = (plot.min.x + hi * plot.width()).max(x0 + 8.0);
                    out.push(Rect::from_min_max(
                        Pos2::new(x0, plot.min.y),
                        Pos2::new(x1.min(plot.max.x), plot.max.y),
                    ));
                }
                out
            }
        }
    }
}

/// Draws the animated spotlight box and floating Tutor narration card on top of the UI.
/// Returns `(acked_clicked, dismiss_clicked)`.
pub fn draw_tutor_overlay(
    ctx: &egui::Context,
    regions: &UiRegions,
    overlay: &TutorOverlayState,
    time_s: f64,
) -> (bool, bool) {
    let mut acked_clicked = false;
    let mut dismiss_clicked = false;

    // 1. Animated spotlight highlight box(es) in the foreground layer.
    if let Some(ref hl) = overlay.highlight {
        let rects = regions.resolve_highlight(&hl.target);
        if !rects.is_empty() {
            let painter = ctx.layer_painter(LayerId::new(Order::Foreground, Id::new("tutor_hl")));
            let pulse = ((time_s * 5.0).sin() * 0.5 + 0.5) as f32;
            let [r, g, b] = hl.color;
            let outer_col = Color32::from_rgba_unmultiplied(r, g, b, (90.0 + pulse * 120.0) as u8);
            let main_col = Color32::from_rgb(r, g, b);
            let tint = Color32::from_rgba_unmultiplied(r, g, b, (14.0 + pulse * 16.0) as u8);

            for (idx, rect) in rects.iter().enumerate() {
                let padded = rect.expand(3.0);
                painter.rect_filled(padded, CornerRadius::same(8), tint);
                painter.rect_stroke(
                    padded.expand(2.5 + pulse * 2.0),
                    CornerRadius::same(10),
                    Stroke::new(3.5_f32, outer_col),
                    egui::StrokeKind::Outside,
                );
                painter.rect_stroke(
                    padded,
                    CornerRadius::same(8),
                    Stroke::new(2.5_f32, main_col),
                    egui::StrokeKind::Outside,
                );

                // Draw crisp L-shaped corner brackets for high visibility.
                let corner = 12.0_f32.min(padded.width() * 0.25).min(padded.height() * 0.25);
                let cs = Stroke::new(3.5_f32, Color32::WHITE);
                let (l, t, ri, bo) = (padded.min.x, padded.min.y, padded.max.x, padded.max.y);
                painter.line_segment([Pos2::new(l, t), Pos2::new(l + corner, t)], cs);
                painter.line_segment([Pos2::new(l, t), Pos2::new(l, t + corner)], cs);
                painter.line_segment([Pos2::new(ri, t), Pos2::new(ri - corner, t)], cs);
                painter.line_segment([Pos2::new(ri, t), Pos2::new(ri, t + corner)], cs);
                painter.line_segment([Pos2::new(l, bo), Pos2::new(l + corner, bo)], cs);
                painter.line_segment([Pos2::new(l, bo), Pos2::new(l, bo - corner)], cs);
                painter.line_segment([Pos2::new(ri, bo), Pos2::new(ri - corner, bo)], cs);
                painter.line_segment([Pos2::new(ri, bo), Pos2::new(ri, bo - corner)], cs);

                // Floating callout pill on the first highlighted rect.
                if idx == 0 && !hl.label.is_empty() {
                    let font = FontId::proportional(13.0);
                    let galley = painter.layout_no_wrap(hl.label.clone(), font, Color32::from_rgb(15, 23, 42));
                    let pill_w = galley.size().x + 18.0;
                    let pill_h = galley.size().y + 10.0;
                    let mut pill_y = padded.min.y - pill_h - 6.0;
                    if pill_y < regions.window_rect.min.y + 6.0 {
                        pill_y = padded.max.y + 6.0;
                    }
                    let pill_x = padded
                        .center()
                        .x
                        .clamp(regions.window_rect.min.x + pill_w * 0.5 + 8.0, regions.window_rect.max.x - pill_w * 0.5 - 8.0);
                    let pill_rect = Rect::from_min_size(
                        Pos2::new(pill_x - pill_w * 0.5, pill_y),
                        Vec2::new(pill_w, pill_h),
                    );
                    painter.rect_filled(pill_rect, CornerRadius::same(6), main_col);
                    painter.text(
                        pill_rect.center(),
                        Align2::CENTER_CENTER,
                        &hl.label,
                        FontId::proportional(13.0),
                        Color32::from_rgb(15, 23, 42),
                    );
                }
            }
        }
    }

    // 2. Floating Tutor / Guided Lab narration card.
    if let Some(ref card) = overlay.card {
        Area::new(Id::new("tutor_card_area"))
            .order(Order::Foreground)
            .anchor(Align2::LEFT_BOTTOM, Vec2::new(18.0, -24.0))
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(Color32::from_rgba_unmultiplied(15, 23, 42, 244))
                    .corner_radius(CornerRadius::same(10))
                    .stroke(Stroke::new(2.0_f32, Color32::from_rgb(250, 204, 21)))
                    .inner_margin(egui::Margin::symmetric(14, 12))
                    .show(ui, |ui| {
                        ui.set_max_width(440.0);
                        ui.horizontal(|ui| {
                            if !card.step_badge.is_empty() {
                                egui::Frame::NONE
                                    .fill(Color32::from_rgb(250, 204, 21))
                                    .corner_radius(CornerRadius::same(4))
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(&card.step_badge)
                                                .strong()
                                                .size(11.0)
                                                .color(Color32::from_rgb(15, 23, 42)),
                                        );
                                    });
                            }
                            ui.label(
                                RichText::new(&card.title)
                                    .strong()
                                    .size(14.5)
                                    .color(Color32::from_rgb(248, 250, 252)),
                            );
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if ui.small_button("✕").on_hover_text("Dismiss guide").clicked() {
                                    dismiss_clicked = true;
                                }
                            });
                        });
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new(&card.body)
                                .size(13.0)
                                .color(Color32::from_rgb(203, 213, 225)),
                        );
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if card.acked {
                                ui.label(
                                    RichText::new("✓ Ready — waiting for next step...")
                                        .small()
                                        .color(Color32::from_rgb(74, 222, 128)),
                                );
                            } else if ui
                                .button(
                                    RichText::new("Got it / Next ✓")
                                        .strong()
                                        .color(Color32::from_rgb(74, 222, 128)),
                                )
                                .clicked()
                            {
                                acked_clicked = true;
                            }
                        });
                    });
            });
    }

    (acked_clicked, dismiss_clicked)
}
