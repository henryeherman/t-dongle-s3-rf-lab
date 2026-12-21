//! High-resolution 2.4 GHz Hardware RF Spectrum Analyzer & Waterfall view for SDR Mode.

use std::collections::VecDeque;

use eframe::egui::{
    self, Align2, Color32, ColorImage, CornerRadius, FontId, Pos2, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Vec2,
};

use crate::tutor_overlay::UiRegions;
use crate::worker::UiCommand;

pub const SDR_NUM_BINS: usize = 80;
pub const MAX_SDR_WF_ROWS: usize = 160;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SdrPalette {
    #[default]
    Inferno,
    Turbo,
    Viridis,
}

impl SdrPalette {
    pub fn label(self) -> &'static str {
        match self {
            SdrPalette::Inferno => "Inferno",
            SdrPalette::Turbo => "Turbo",
            SdrPalette::Viridis => "Viridis",
        }
    }

    pub fn color_rgb(self, dbm: i8, floor_dbm: i8) -> [u8; 3] {
        // High-contrast 34 dB window anchored to the live noise floor
        // (floor - 2 dBm -> floor + 32 dBm) so +10..+25 dB Wi-Fi/BLE bursts pop vividly.
        let lo = (floor_dbm as f32 - 2.0).clamp(-98.0, -70.0);
        let t = ((dbm as f32 - lo) / 34.0).clamp(0.0, 1.0);
        match self {
            SdrPalette::Inferno => {
                // Dark indigo -> purple -> crimson -> orange -> bright yellow
                let stops: [(f32, [f32; 3]); 5] = [
                    (0.00, [8.0, 10.0, 26.0]),
                    (0.28, [74.0, 18.0, 118.0]),
                    (0.55, [196.0, 52.0, 74.0]),
                    (0.80, [248.0, 148.0, 24.0]),
                    (1.00, [252.0, 250.0, 168.0]),
                ];
                lerp_stops(&stops, t)
            }
            SdrPalette::Turbo => {
                let stops: [(f32, [f32; 3]); 5] = [
                    (0.00, [20.0, 28.0, 72.0]),
                    (0.25, [32.0, 150.0, 232.0]),
                    (0.50, [68.0, 224.0, 128.0]),
                    (0.75, [248.0, 188.0, 36.0]),
                    (1.00, [235.0, 48.0, 36.0]),
                ];
                lerp_stops(&stops, t)
            }
            SdrPalette::Viridis => {
                let stops: [(f32, [f32; 3]); 5] = [
                    (0.00, [14.0, 12.0, 38.0]),
                    (0.28, [59.0, 82.0, 139.0]),
                    (0.55, [33.0, 145.0, 140.0]),
                    (0.80, [94.0, 201.0, 98.0]),
                    (1.00, [253.0, 231.0, 37.0]),
                ];
                lerp_stops(&stops, t)
            }
        }
    }

    pub fn color32(self, dbm: i8, floor_dbm: i8) -> Color32 {
        let [r, g, b] = self.color_rgb(dbm, floor_dbm);
        Color32::from_rgb(r, g, b)
    }
}

fn lerp_stops(stops: &[(f32, [f32; 3])], t: f32) -> [u8; 3] {
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let f = if (t1 - t0).abs() < 1e-6 {
                0.0
            } else {
                ((t - t0) / (t1 - t0)).clamp(0.0, 1.0)
            };
            return [
                (c0[0] + (c1[0] - c0[0]) * f) as u8,
                (c0[1] + (c1[1] - c0[1]) * f) as u8,
                (c0[2] + (c1[2] - c0[2]) * f) as u8,
            ];
        }
    }
    let last = stops.last().unwrap().1;
    [last[0] as u8, last[1] as u8, last[2] as u8]
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum SdrAvgWindow {
    Raw,
    W8,
    #[default]
    W25,
    W60,
    W120,
}

impl SdrAvgWindow {
    pub const ALL: [SdrAvgWindow; 5] = [
        SdrAvgWindow::Raw,
        SdrAvgWindow::W8,
        SdrAvgWindow::W25,
        SdrAvgWindow::W60,
        SdrAvgWindow::W120,
    ];

    pub fn sweeps(self) -> usize {
        match self {
            SdrAvgWindow::Raw => 1,
            SdrAvgWindow::W8 => 8,
            SdrAvgWindow::W25 => 25,
            SdrAvgWindow::W60 => 60,
            SdrAvgWindow::W120 => 120,
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SdrAvgWindow::Raw => "1 (Raw)",
            SdrAvgWindow::W8 => "8 (~0.8s)",
            SdrAvgWindow::W25 => "25 (~2.5s)",
            SdrAvgWindow::W60 => "60 (~6s)",
            SdrAvgWindow::W120 => "120 (~12s)",
        }
    }
}

/// Computes true RF linear-power (RMS) average in dBm over the newest `n` sweeps
/// for a given frequency bin: `10 * log10(mean(10^(dBm/10)))`.
/// Unlike arithmetic dBm averaging, linear-power integration preserves real burst
/// energy so active Wi-Fi/BLE bands rise tall and cleanly above the noise floor.
fn rms_power_dbm(waterfall: &VecDeque<[i8; SDR_NUM_BINS]>, bin: usize, max_sweeps: usize) -> f32 {
    let count = waterfall.len().min(max_sweeps);
    if count == 0 {
        return -100.0;
    }
    if count == 1 {
        return waterfall[0][bin] as f32;
    }
    let mut sum_mw: f64 = 0.0;
    for row in waterfall.iter().take(count) {
        let dbm = row[bin] as f64;
        sum_mw += 10.0_f64.powf(dbm / 10.0);
    }
    let mean_mw = (sum_mw / count as f64).max(1e-12);
    (10.0 * mean_mw.log10()).clamp(-100.0, -20.0) as f32
}

fn band_rms_dbm(bins: &[f32; SDR_NUM_BINS], start_idx: usize, end_idx: usize) -> f32 {
    let end = end_idx.min(SDR_NUM_BINS);
    if start_idx >= end {
        return -100.0;
    }
    let mut sum_mw: f64 = 0.0;
    let n = (end - start_idx) as f64;
    for &v in &bins[start_idx..end] {
        sum_mw += 10.0_f64.powf(v as f64 / 10.0);
    }
    (10.0 * (sum_mw / n).max(1e-12).log10()).clamp(-100.0, -20.0) as f32
}

#[derive(Clone)]
pub struct SdrState {
    pub start_mhz: u16,
    pub rx_gain: u8,
    pub lcd_mode: u8,
    pub seq: u32,
    pub fps: f32,
    pub paused: bool,
    pub bins: [i8; SDR_NUM_BINS],
    pub avg_bins: [f32; SDR_NUM_BINS],
    pub peak_bins: [f32; SDR_NUM_BINS],
    pub peak_freq_mhz: u16,
    pub peak_dbm: i8,
    pub floor_dbm: i8,
    pub waterfall: VecDeque<[i8; SDR_NUM_BINS]>,
    pub wf_seq: u64,
}

impl Default for SdrState {
    fn default() -> Self {
        Self {
            start_mhz: 2402,
            rx_gain: 60,
            lcd_mode: 0,
            seq: 0,
            fps: 0.0,
            paused: false,
            bins: [-100; SDR_NUM_BINS],
            avg_bins: [-90.0; SDR_NUM_BINS],
            peak_bins: [-100.0; SDR_NUM_BINS],
            peak_freq_mhz: 2437,
            peak_dbm: -100,
            floor_dbm: -94,
            waterfall: VecDeque::with_capacity(MAX_SDR_WF_ROWS),
            wf_seq: 0,
        }
    }
}

pub struct SdrUiState {
    pub palette: SdrPalette,
    pub avg_window: SdrAvgWindow,
    pub peak_decay: bool,
    pub show_wifi_bands: bool,
    pub show_ble_markers: bool,
    pub show_peak_hold: bool,
    pub wf_texture: Option<TextureHandle>,
    pub wf_tex_seq: u64,
    pub wf_tex_palette: SdrPalette,
    pub last_seq_smoothed: u32,
    pub disp_avg: [f32; SDR_NUM_BINS],
    pub disp_peak: [f32; SDR_NUM_BINS],
    pub disp_initialized: bool,
}

impl Default for SdrUiState {
    fn default() -> Self {
        Self {
            palette: SdrPalette::Inferno,
            avg_window: SdrAvgWindow::W25,
            peak_decay: true,
            show_wifi_bands: true,
            show_ble_markers: true,
            show_peak_hold: true,
            wf_texture: None,
            wf_tex_seq: 0,
            wf_tex_palette: SdrPalette::Inferno,
            last_seq_smoothed: 0,
            disp_avg: [-90.0; SDR_NUM_BINS],
            disp_peak: [-90.0; SDR_NUM_BINS],
            disp_initialized: false,
        }
    }
}

fn describe_freq(freq_mhz: u16) -> String {
    let mut tags = Vec::new();
    if freq_mhz == 2402 {
        tags.push("BLE Adv Ch 37");
    } else if freq_mhz == 2426 {
        tags.push("BLE Adv Ch 38");
    } else if freq_mhz == 2480 {
        tags.push("BLE Adv Ch 39");
    }
    if (2402..=2422).contains(&freq_mhz) {
        tags.push("Wi-Fi Ch 1");
    }
    if (2427..=2447).contains(&freq_mhz) {
        tags.push("Wi-Fi Ch 6");
    }
    if (2452..=2472).contains(&freq_mhz) {
        tags.push("Wi-Fi Ch 11");
    }
    if tags.is_empty() {
        "2.4 GHz ISM".to_string()
    } else {
        tags.join(" • ")
    }
}

pub fn draw_sdr_view(
    ui: &mut egui::Ui,
    sdr: &SdrState,
    sdr_ui: &mut SdrUiState,
    regions: &mut UiRegions,
    send_cmd: &impl Fn(UiCommand),
) {
    // 1. Top Control & Telemetry Strip
    let ctl_resp = egui::Frame::NONE
        .fill(Color32::from_rgb(18, 25, 38))
        .corner_radius(CornerRadius::same(8))
        .stroke(Stroke::new(1.0_f32, Color32::from_rgb(38, 52, 74)))
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    RichText::new("📡 2.4 GHz HARDWARE SDR")
                        .strong()
                        .size(14.0)
                        .color(Color32::from_rgb(56, 189, 248)),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!("{:.1} FPS", sdr.fps))
                        .monospace()
                        .strong()
                        .color(Color32::from_rgb(74, 222, 128)),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!(
                        "Peak: {} MHz ({} dBm)",
                        sdr.peak_freq_mhz, sdr.peak_dbm
                    ))
                    .monospace()
                    .color(Color32::from_rgb(251, 191, 36)),
                );
                ui.separator();
                ui.label(
                    RichText::new(format!("Floor: {} dBm", sdr.floor_dbm))
                        .monospace()
                        .color(Color32::from_rgb(148, 163, 184)),
                );
                ui.separator();

                ui.label(RichText::new("RX Gain:").small().weak());
                if ui.small_button("−").clicked() {
                    send_cmd(UiCommand::SdrAdjustGain(-4));
                }
                ui.label(
                    RichText::new(format!("{} dB", sdr.rx_gain))
                        .monospace()
                        .strong(),
                );
                if ui.small_button("+").clicked() {
                    send_cmd(UiCommand::SdrAdjustGain(4));
                }

                ui.separator();
                let pause_lbl = if sdr.paused { "▶ Resume" } else { "⏸ Pause" };
                if ui.button(pause_lbl).clicked() {
                    send_cmd(UiCommand::SdrSetPaused(!sdr.paused));
                }
                if ui.button("Reset Peaks").clicked() {
                    sdr_ui.disp_peak = sdr_ui.disp_avg;
                    send_cmd(UiCommand::SdrResetPeaks);
                }
                if ui
                    .button(format!(
                        "LCD: {}",
                        match sdr.lcd_mode {
                            0 => "Split",
                            1 => "Waterfall",
                            _ => "Spectrum",
                        }
                    ))
                    .clicked()
                {
                    send_cmd(UiCommand::SdrCycleLcdMode);
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .button(
                            RichText::new("↩ Return to RF Lab Mode")
                                .strong()
                                .color(Color32::from_rgb(251, 191, 36)),
                        )
                        .on_hover_text(
                            "Swaps MCUboot back to /SD:/apps/rflab.bin and reconnects in RF Lab Mode",
                        )
                        .clicked()
                    {
                        send_cmd(UiCommand::ExitSdrMode);
                    }
                });
            });

            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Palette:").small().weak());
                for pal in [SdrPalette::Inferno, SdrPalette::Turbo, SdrPalette::Viridis] {
                    if ui
                        .selectable_label(sdr_ui.palette == pal, pal.label())
                        .clicked()
                    {
                        sdr_ui.palette = pal;
                    }
                }
                ui.separator();
                ui.label(RichText::new("Power Avg Window:").small().weak());
                for win in SdrAvgWindow::ALL {
                    if ui
                        .selectable_label(sdr_ui.avg_window == win, win.label())
                        .on_hover_text(
                            "True RF linear-power (RMS) integration over N sweeps — longer windows give taller, cleaner band energy domes",
                        )
                        .clicked()
                    {
                        sdr_ui.avg_window = win;
                    }
                }
                ui.separator();
                ui.checkbox(&mut sdr_ui.show_peak_hold, "Peak Hold");
                if sdr_ui.show_peak_hold {
                    ui.checkbox(&mut sdr_ui.peak_decay, "Decay")
                        .on_hover_text("Slowly decay peak hold (~1.5 dB/s) instead of infinite max-hold");
                }
                ui.separator();
                ui.checkbox(&mut sdr_ui.show_wifi_bands, "Wi-Fi Ch 1/6/11");
                ui.checkbox(&mut sdr_ui.show_ble_markers, "BLE Adv 37/38/39");
            });
        });
    regions.register("sdr_controls", ctl_resp.response.rect);
    regions.sdr_start_mhz = sdr.start_mhz;

    // Recompute true linear-power (RMS) bucket average across the selected sweep window
    // (instantaneous when changing window size!) and update peak-hold envelope.
    let win_sweeps = sdr_ui.avg_window.sweeps();
    if !sdr.waterfall.is_empty() {
        for i in 0..SDR_NUM_BINS {
            sdr_ui.disp_avg[i] = rms_power_dbm(&sdr.waterfall, i, win_sweeps);
        }
        if !sdr_ui.disp_initialized {
            sdr_ui.disp_peak = sdr_ui.disp_avg;
            sdr_ui.disp_initialized = true;
        }
    }
    if sdr.seq > 0 && sdr.seq != sdr_ui.last_seq_smoothed && !sdr.paused {
        // ~1.5 dB/sec gentle decay normalized by frame rate.
        let decay_step = if sdr_ui.peak_decay {
            (1.5 / sdr.fps.max(4.0)).clamp(0.04, 0.45)
        } else {
            0.0
        };
        for i in 0..SDR_NUM_BINS {
            let v = (sdr.bins[i] as f32).max(sdr_ui.disp_avg[i]);
            if v >= sdr_ui.disp_peak[i] {
                sdr_ui.disp_peak[i] = v;
            } else if decay_step > 0.0 {
                sdr_ui.disp_peak[i] = (sdr_ui.disp_peak[i] - decay_step).max(sdr_ui.disp_avg[i]);
            }
        }
        sdr_ui.last_seq_smoothed = sdr.seq;
    }

    // Per-band integrated energy readout (Ch 1, Ch 6, Ch 11, BLE 39)
    let ch1_dbm = band_rms_dbm(&sdr_ui.disp_avg, 0, 21);
    let ch6_dbm = band_rms_dbm(&sdr_ui.disp_avg, 25, 46);
    let ch11_dbm = band_rms_dbm(&sdr_ui.disp_avg, 50, 71);
    let ble39_dbm = band_rms_dbm(&sdr_ui.disp_avg, 77, 80);

    ui.add_space(8.0);

    // Reserve remaining height: 46% Spectrum Analyzer, 54% Scrolling Waterfall.
    let avail = ui.available_size();
    let spec_h = (avail.y * 0.46).max(170.0);
    let wf_h = (avail.y - spec_h - 14.0).max(160.0);

    let pad_left = 48.0;
    let pad_right = 14.0;

    // -----------------------------------------------------------------------
    // 2. Live 2402–2481 MHz Spectrum Analyzer
    // -----------------------------------------------------------------------
    let (spec_rect, spec_resp) =
        ui.allocate_exact_size(Vec2::new(avail.x, spec_h), Sense::hover());
    let painter = ui.painter_at(spec_rect);
    painter.rect_filled(spec_rect, CornerRadius::same(8), Color32::from_rgb(10, 14, 22));
    painter.rect_stroke(
        spec_rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, Color32::from_rgb(35, 48, 68)),
        egui::StrokeKind::Inside,
    );

    let plot = Rect::from_min_max(
        Pos2::new(spec_rect.min.x + pad_left, spec_rect.min.y + 18.0),
        Pos2::new(spec_rect.max.x - pad_right, spec_rect.max.y - 24.0),
    );
    regions.register("spectrum", spec_rect);
    regions.sdr_spec_plot = Some(plot);

    let freq_to_x = |f_mhz: f32| -> f32 {
        let t = (f_mhz - sdr.start_mhz as f32) / (SDR_NUM_BINS as f32 - 1.0);
        plot.min.x + t.clamp(0.0, 1.0) * plot.width()
    };
    let dbm_to_y = |dbm: f32| -> f32 {
        // Zoomed -45 dBm top .. -96 dBm bottom (51 dB span) so 2.4 GHz signals
        // fill the plot vertically instead of leaving the top half empty.
        let t = ((dbm + 96.0) / 51.0).clamp(0.0, 1.0);
        plot.max.y - t * plot.height()
    };

    // Wi-Fi 20 MHz channel band shading (Ch 1, 6, 11) with live integrated RMS band energy!
    if sdr_ui.show_wifi_bands {
        for (ch, center, band_dbm, col) in [
            ("Ch 1", 2412.0f32, ch1_dbm, Color32::from_rgba_unmultiplied(56, 189, 248, 20)),
            ("Ch 6", 2437.0f32, ch6_dbm, Color32::from_rgba_unmultiplied(74, 222, 128, 20)),
            ("Ch 11", 2462.0f32, ch11_dbm, Color32::from_rgba_unmultiplied(251, 191, 36, 20)),
        ] {
            let x0 = freq_to_x(center - 10.0);
            let x1 = freq_to_x(center + 10.0);
            let band_rect = Rect::from_min_max(Pos2::new(x0, plot.min.y), Pos2::new(x1, plot.max.y));
            painter.rect_filled(band_rect, 0.0, col);
            let cx = freq_to_x(center);
            painter.line_segment(
                [Pos2::new(cx, plot.min.y), Pos2::new(cx, plot.max.y)],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(148, 163, 184, 55)),
            );
            painter.text(
                Pos2::new(cx, plot.min.y - 3.0),
                Align2::CENTER_BOTTOM,
                format!("{ch}  ({band_dbm:.0} dBm)"),
                FontId::monospace(10.5),
                Color32::from_rgb(203, 213, 225),
            );
        }
    }

    // BLE Advertising Channels 37, 38, 39
    if sdr_ui.show_ble_markers {
        for (lbl, freq) in [("BLE37", 2402.0f32), ("BLE38", 2426.0f32), ("BLE39", 2480.0f32)] {
            let x = freq_to_x(freq);
            painter.line_segment(
                [Pos2::new(x, plot.min.y), Pos2::new(x, plot.max.y)],
                Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(192, 132, 252, 110)),
            );
            painter.text(
                Pos2::new(x, plot.min.y + 2.0),
                Align2::CENTER_TOP,
                lbl,
                FontId::monospace(9.5),
                Color32::from_rgb(216, 180, 254),
            );
        }
    }

    // Horizontal dBm grid lines (-50, -60, -70, -80, -90 dBm)
    for dbm in [-50, -60, -70, -80, -90] {
        let y = dbm_to_y(dbm as f32);
        painter.line_segment(
            [Pos2::new(plot.min.x, y), Pos2::new(plot.max.x, y)],
            Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(51, 65, 85, 110)),
        );
        painter.text(
            Pos2::new(plot.min.x - 6.0, y),
            Align2::RIGHT_CENTER,
            format!("{dbm}"),
            FontId::monospace(10.0),
            Color32::from_rgb(120, 138, 162),
        );
    }
    painter.text(
        Pos2::new(spec_rect.min.x + 6.0, plot.min.y - 4.0),
        Align2::LEFT_BOTTOM,
        "dBm",
        FontId::monospace(9.5),
        Color32::from_rgb(100, 116, 139),
    );

    // Smooth 3-tap spatial visual filter for silky curve rendering (preserves peak heights).
    let mut avg_smooth = [0.0_f32; SDR_NUM_BINS];
    let mut peak_smooth = [0.0_f32; SDR_NUM_BINS];
    for i in 0..SDR_NUM_BINS {
        let prev = i.saturating_sub(1);
        let next = (i + 1).min(SDR_NUM_BINS - 1);
        if sdr_ui.avg_window == SdrAvgWindow::Raw {
            avg_smooth[i] = sdr.bins[i] as f32;
        } else {
            avg_smooth[i] =
                0.2 * sdr_ui.disp_avg[prev] + 0.6 * sdr_ui.disp_avg[i] + 0.2 * sdr_ui.disp_avg[next];
        }
        peak_smooth[i] =
            0.15 * sdr_ui.disp_peak[prev] + 0.70 * sdr_ui.disp_peak[i] + 0.15 * sdr_ui.disp_peak[next];
    }

    let mut avg_pts = Vec::with_capacity(SDR_NUM_BINS);
    let mut peak_pts = Vec::with_capacity(SDR_NUM_BINS);
    for i in 0..SDR_NUM_BINS {
        let f = sdr.start_mhz as f32 + i as f32;
        let x = freq_to_x(f);
        avg_pts.push(Pos2::new(x, dbm_to_y(avg_smooth[i])));
        peak_pts.push(Pos2::new(x, dbm_to_y(peak_smooth[i])));
    }

    // Layer 1: Soft translucent gradient-like quads between Average and Peak Hold (burstiness ribbon).
    if sdr_ui.show_peak_hold && avg_pts.len() >= 2 {
        let ribbon_col = Color32::from_rgba_unmultiplied(250, 204, 21, 26);
        for i in 0..(SDR_NUM_BINS - 1) {
            let quad = vec![avg_pts[i], avg_pts[i + 1], peak_pts[i + 1], peak_pts[i]];
            painter.add(egui::Shape::convex_polygon(quad, ribbon_col, Stroke::NONE));
        }
    }

    // Layer 2: Smooth filled spectrum area under the averaged curve (palette-tinted).
    if avg_pts.len() >= 2 {
        for i in 0..(SDR_NUM_BINS - 1) {
            let mid_dbm = ((avg_smooth[i] + avg_smooth[i + 1]) * 0.5).round() as i8;
            let c = sdr_ui.palette.color32(mid_dbm, sdr.floor_dbm);
            let fill = Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 125);
            let quad = vec![
                avg_pts[i],
                avg_pts[i + 1],
                Pos2::new(avg_pts[i + 1].x, plot.max.y),
                Pos2::new(avg_pts[i].x, plot.max.y),
            ];
            painter.add(egui::Shape::convex_polygon(quad, fill, Stroke::NONE));
        }
    }

    // Layer 3: Instantaneous live burst impulses (only when a live packet rises > 3 dB above avg).
    for i in 0..SDR_NUM_BINS {
        let live_v = sdr.bins[i] as f32;
        if live_v > avg_smooth[i] + 3.0 {
            let x = avg_pts[i].x;
            let y_live = dbm_to_y(live_v);
            let c = sdr_ui.palette.color32(sdr.bins[i], sdr.floor_dbm);
            painter.line_segment(
                [Pos2::new(x, avg_pts[i].y), Pos2::new(x, y_live)],
                Stroke::new(2.0_f32, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 170)),
            );
            painter.circle_filled(Pos2::new(x, y_live), 2.2, Color32::from_rgb(248, 250, 252));
        }
    }

    // Layer 4: Glowing Peak Hold envelope + crisp Averaged trace.
    if sdr_ui.show_peak_hold && peak_pts.len() >= 2 {
        painter.add(egui::Shape::line(
            peak_pts.clone(),
            Stroke::new(4.0_f32, Color32::from_rgba_unmultiplied(250, 204, 21, 45)),
        ));
        painter.add(egui::Shape::line(
            peak_pts,
            Stroke::new(1.8_f32, Color32::from_rgba_unmultiplied(253, 224, 71, 235)),
        ));
    }
    if avg_pts.len() >= 2 {
        painter.add(egui::Shape::line(
            avg_pts.clone(),
            Stroke::new(4.5_f32, Color32::from_rgba_unmultiplied(56, 189, 248, 55)),
        ));
        painter.add(egui::Shape::line(
            avg_pts,
            Stroke::new(2.2_f32, Color32::from_rgb(56, 189, 248)),
        ));
    }

    // Subtle trace legend positioned cleanly clear of BLE39 (2480 MHz).
    painter.text(
        Pos2::new(plot.max.x - 42.0, plot.min.y + 4.0),
        Align2::RIGHT_TOP,
        if sdr_ui.show_peak_hold {
            format!("━ RMS Avg ({} sweeps)   ━ Peak   • Burst   BLE39: {ble39_dbm:.0} dBm", win_sweeps)
        } else {
            format!("━ RMS Avg ({} sweeps)   • Burst   BLE39: {ble39_dbm:.0} dBm", win_sweeps)
        },
        FontId::monospace(9.5),
        Color32::from_rgba_unmultiplied(203, 213, 225, 195),
    );

    // Frequency axis ticks (every 10 MHz)
    for f in (2405..=2480).step_by(10) {
        let x = freq_to_x(f as f32);
        painter.line_segment(
            [Pos2::new(x, plot.max.y), Pos2::new(x, plot.max.y + 4.0)],
            Stroke::new(1.0_f32, Color32::from_rgb(100, 116, 139)),
        );
        painter.text(
            Pos2::new(x, plot.max.y + 6.0),
            Align2::CENTER_TOP,
            format!("{f}"),
            FontId::monospace(10.0),
            Color32::from_rgb(148, 163, 184),
        );
    }

    // Interactive hover cursor on spectrum plot
    let mut hover_bin: Option<usize> = None;
    if let Some(pos) = spec_resp.hover_pos() {
        if plot.contains(pos) {
            let frac = ((pos.x - plot.min.x) / plot.width()).clamp(0.0, 1.0);
            hover_bin = Some(((frac * (SDR_NUM_BINS - 1) as f32).round() as usize).min(SDR_NUM_BINS - 1));
        }
    }

    ui.add_space(6.0);

    // -----------------------------------------------------------------------
    // 3. Real-Time Scrolling Spectrogram / Waterfall (GPU Texture)
    // -----------------------------------------------------------------------
    let (wf_rect, wf_resp) =
        ui.allocate_exact_size(Vec2::new(avail.x, wf_h), Sense::hover());
    let wf_painter = ui.painter_at(wf_rect);
    wf_painter.rect_filled(wf_rect, CornerRadius::same(8), Color32::from_rgb(10, 14, 22));
    wf_painter.rect_stroke(
        wf_rect,
        CornerRadius::same(8),
        Stroke::new(1.0_f32, Color32::from_rgb(35, 48, 68)),
        egui::StrokeKind::Inside,
    );

    let wf_plot = Rect::from_min_max(
        Pos2::new(wf_rect.min.x + pad_left, wf_rect.min.y + 10.0),
        Pos2::new(wf_rect.max.x - pad_right, wf_rect.max.y - 20.0),
    );
    regions.register("waterfall", wf_rect);
    regions.sdr_wf_plot = Some(wf_plot);

    if let Some(pos) = wf_resp.hover_pos() {
        if wf_plot.contains(pos) {
            let frac = ((pos.x - wf_plot.min.x) / wf_plot.width()).clamp(0.0, 1.0);
            hover_bin = Some(((frac * (SDR_NUM_BINS - 1) as f32).round() as usize).min(SDR_NUM_BINS - 1));
        }
    }

    // Upload 80 x 160 RGBA waterfall texture when new sweeps arrive or palette changes.
    if sdr_ui.wf_texture.is_none()
        || sdr_ui.wf_tex_seq != sdr.wf_seq
        || sdr_ui.wf_tex_palette != sdr_ui.palette
    {
        let mut rgba = vec![0u8; SDR_NUM_BINS * MAX_SDR_WF_ROWS * 4];
        for row_idx in 0..MAX_SDR_WF_ROWS {
            let row = sdr.waterfall.get(row_idx);
            for x in 0..SDR_NUM_BINS {
                let dbm = row.map(|r| r[x]).unwrap_or(-100);
                let [r, g, b] = sdr_ui.palette.color_rgb(dbm, sdr.floor_dbm);
                let o = (row_idx * SDR_NUM_BINS + x) * 4;
                rgba[o] = r;
                rgba[o + 1] = g;
                rgba[o + 2] = b;
                rgba[o + 3] = 255;
            }
        }
        let img = ColorImage::from_rgba_unmultiplied([SDR_NUM_BINS, MAX_SDR_WF_ROWS], &rgba);
        match sdr_ui.wf_texture.as_mut() {
            Some(tex) => tex.set(img, TextureOptions::LINEAR),
            None => {
                sdr_ui.wf_texture = Some(ui.ctx().load_texture(
                    "sdr_waterfall",
                    img,
                    TextureOptions::LINEAR,
                ));
            }
        }
        sdr_ui.wf_tex_seq = sdr.wf_seq;
        sdr_ui.wf_tex_palette = sdr_ui.palette;
    }

    if let Some(ref tex) = sdr_ui.wf_texture {
        wf_painter.image(
            tex.id(),
            wf_plot,
            Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
    }

    wf_painter.text(
        Pos2::new(wf_rect.min.x + 6.0, wf_plot.min.y + 4.0),
        Align2::LEFT_TOP,
        "NOW",
        FontId::monospace(9.5),
        Color32::from_rgb(148, 163, 184),
    );
    wf_painter.text(
        Pos2::new(wf_rect.min.x + 6.0, wf_plot.max.y - 4.0),
        Align2::LEFT_BOTTOM,
        "PAST",
        FontId::monospace(9.5),
        Color32::from_rgb(100, 116, 139),
    );
    wf_painter.text(
        Pos2::new(wf_plot.center().x, wf_plot.max.y + 4.0),
        Align2::CENTER_TOP,
        format!(
            "2.4 GHz Hardware Spectrogram ({}–{} MHz • 1 MHz/bin • frame #{})",
            sdr.start_mhz,
            sdr.start_mhz + SDR_NUM_BINS as u16 - 1,
            sdr.seq
        ),
        FontId::monospace(10.0),
        Color32::from_rgb(148, 163, 184),
    );

    // Draw synced vertical hover crosshair across BOTH spectrum and waterfall!
    if let Some(bin) = hover_bin {
        let freq = sdr.start_mhz + bin as u16;
        let x = freq_to_x(freq as f32);
        let cross_stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 160));
        painter.line_segment([Pos2::new(x, plot.min.y), Pos2::new(x, plot.max.y)], cross_stroke);
        wf_painter.line_segment(
            [Pos2::new(x, wf_plot.min.y), Pos2::new(x, wf_plot.max.y)],
            cross_stroke,
        );

        let tip = format!(
            "{} MHz  |  Live: {}  Avg: {:.0}  Peak: {:.0} dBm  |  {}",
            freq,
            sdr.bins[bin],
            sdr_ui.disp_avg[bin],
            sdr_ui.disp_peak[bin],
            describe_freq(freq)
        );
        let tip_font = FontId::monospace(10.5);
        let galley = painter.layout_no_wrap(tip.clone(), tip_font.clone(), Color32::from_rgb(226, 232, 240));
        let tip_w = (galley.size().x + 18.0).min(plot.width() - 12.0);
        let tip_x = x.clamp(plot.min.x + tip_w * 0.5 + 4.0, plot.max.x - tip_w * 0.5 - 4.0);
        let tip_rect = Rect::from_center_size(Pos2::new(tip_x, plot.min.y + 24.0), Vec2::new(tip_w, 22.0));
        painter.rect_filled(tip_rect, CornerRadius::same(5), Color32::from_rgba_unmultiplied(15, 23, 42, 235));
        painter.rect_stroke(
            tip_rect,
            CornerRadius::same(5),
            Stroke::new(1.0_f32, Color32::from_rgb(56, 189, 248)),
            egui::StrokeKind::Inside,
        );
        painter.text(
            tip_rect.center(),
            Align2::CENTER_CENTER,
            tip,
            tip_font,
            Color32::from_rgb(226, 232, 240),
        );
    }
}
